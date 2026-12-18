use crate::models::{AppConfig, ProxiesOverview};
use crate::store;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize)]
struct Sample {
    at: i64,
    ms: Option<u64>,
}

pub struct DelayCache {
    path: PathBuf,
    entries: HashMap<String, Sample>,
    dirty: bool,
    flushed: Instant,
}

fn key(cfg: &AppConfig, name: &str, provider: Option<&str>) -> String {
    let mut hash = Sha256::new();
    let id = cfg.active_single_subscription()
        .map(|s| s.id.as_str())
        .or(provider)
        .unwrap_or("");
    let revision = cfg
        .subscription_changes
        .get(id)
        .map(|c| c.revision.as_str())
        .unwrap_or("");
    for field in [&cfg.settings.test_url[..], name, id, revision] {
        hash.update(field.as_bytes());
        hash.update([0]);
    }
    if let Some(node) = cfg
        .custom_nodes
        .iter()
        .find(|n| n.enabled && n.name.trim() == name.trim())
    {
        hash.update(serde_json::to_vec(node).unwrap_or_default());
    }
    format!("{:x}", hash.finalize())
}

impl DelayCache {
    pub fn load() -> Self {
        let path = store::app_data_dir().join("delays.json");
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            path,
            entries,
            dirty: false,
            flushed: Instant::now(),
        }
    }

    pub fn record(&mut self, cfg: &AppConfig, name: &str, provider: Option<&str>, ms: Option<u64>) {
        self.entries.insert(
            key(cfg, name, provider),
            Sample {
                at: Utc::now().timestamp(),
                ms,
            },
        );
        self.dirty = true;
    }

    pub fn restore(
        &self,
        cfg: &AppConfig,
        out: &mut ProxiesOverview,
        providers: &HashMap<String, String>,
    ) {
        let now = Utc::now().timestamp();
        let clock_valid = now >= 1_700_000_000;
        let is_fresh = |at: i64| {
            if !clock_valid {
                return true;
            }
            let age = now - at;
            (-300..86400).contains(&age)
        };
        let mut valid = HashMap::new();
        for node in &mut out.all_nodes {
            if node.delay.is_some() || !node.alive {
                continue;
            }
            let id = providers.get(&node.name).map(String::as_str);
            if let Some(s) = self.entries.get(&key(cfg, &node.name, id)) {
                if is_fresh(s.at) {
                    node.delay = s.ms;
                    node.alive = s.ms.is_some();
                    node.cached_at = Some(s.at);
                    valid.insert(node.name.as_str(), s);
                }
            }
        }
        for node in out.groups.iter_mut().flat_map(|g| &mut g.nodes) {
            if node.delay.is_none() && node.alive {
                if let Some(s) = valid.get(node.name.as_str()) {
                    node.delay = s.ms;
                    node.cached_at = Some(s.at);
                    node.alive = s.ms.is_some();
                }
            }
        }
    }

    pub fn flush(&mut self, force: bool, router: bool) {
        if !self.dirty
            || (!force
                && self.flushed.elapsed() < Duration::from_secs(if router { 600 } else { 10 }))
        {
            return;
        }
        self.flushed = Instant::now();
        let now = Utc::now().timestamp();
        // Avoid wiping cached delays on OpenWrt routers before NTP sync (RTC 1970).
        if now < 1_700_000_000 {
            return;
        }
        self.entries
            .retain(|_, s| (-300..86400).contains(&(now - s.at)));
        let limit = if router { 1024 } else { 8192 };
        if self.entries.len() > limit {
            let mut sorted: Vec<_> = self.entries.drain().collect();
            sorted.sort_unstable_by_key(|(_, s)| std::cmp::Reverse(s.at));
            self.entries.extend(sorted.into_iter().take(limit));
        }
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(bytes) = serde_json::to_vec(&self.entries) {
            let wrote = std::fs::write(&tmp, bytes).and_then(|_| {
                if let Err(err) = std::fs::rename(&tmp, &self.path) {
                    #[cfg(windows)]
                    {
                        let _ = std::fs::remove_file(&self.path);
                        if std::fs::rename(&tmp, &self.path).is_ok() {
                            return Ok(());
                        }
                    }
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err);
                }
                Ok(())
            });
            if wrote.is_ok() {
                self.dirty = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_expire_and_never_override_current_results_or_other_pools() {
        let path = std::env::temp_dir().join(format!("delay-{}.json", uuid::Uuid::new_v4()));
        let mut cache = DelayCache {
            path,
            entries: HashMap::new(),
            dirty: false,
            flushed: Instant::now(),
        };
        let cfg = AppConfig::default();
        let raw = serde_json::json!({"groups":[],"totalNodes":1,"providers":{},
            "allNodes":[{"name":"Example","nodeType":"ss","alive":true}]});
        let mut pool: ProxiesOverview = serde_json::from_value(raw.clone()).unwrap();
        let map = HashMap::from([("Example".into(), "first".into())]);
        cache.record(&cfg, "Example", Some("first"), Some(22));
        cache.flush(true, false);
        let data = std::fs::read_to_string(&cache.path).unwrap();
        assert!(!data.contains("Example"));
        cache.entries = serde_json::from_str(&data).unwrap();
        cache.restore(&cfg, &mut pool, &HashMap::new());
        assert_eq!(pool.all_nodes[0].delay, None);
        cache.restore(&cfg, &mut pool, &map);
        assert!(pool.all_nodes[0].cached_at.is_some());
        assert_eq!(pool.all_nodes[0].delay, Some(22));
        pool.all_nodes[0].delay = Some(10);
        cache.restore(&cfg, &mut pool, &map);
        assert_eq!(pool.all_nodes[0].delay, Some(10));
        cache.entries.values_mut().next().unwrap().at -= 86400;
        let mut fresh = serde_json::from_value(raw).unwrap();
        cache.restore(&cfg, &mut fresh, &map);
        assert_eq!(fresh.all_nodes[0].delay, None);
        let _ = std::fs::remove_file(cache.path);
    }
}
