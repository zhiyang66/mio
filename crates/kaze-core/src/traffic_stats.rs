use crate::models::ConnectionItem;
use crate::store;
use chrono::{Duration as ChronoDuration, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const MAX_RETENTION_DAYS: usize = 30;
const MAX_DAILY_RANK_ENTRIES: usize = 64;
const TOP_RESULT_LIMIT: usize = 8;
const DESKTOP_FLUSH_INTERVAL: Duration = Duration::from_secs(60);
const OPENWRT_FLUSH_INTERVAL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrafficRankItem {
    pub name: String,
    pub upload: u64,
    pub download: u64,
    pub connections: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DailyTrafficBucket {
    pub date: String,
    pub upload: u64,
    pub download: u64,
    pub connections: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrafficStatsSnapshot {
    pub days: usize,
    pub total_upload: u64,
    pub total_download: u64,
    pub total_connections: u64,
    pub today_upload: u64,
    pub today_download: u64,
    pub daily: Vec<DailyTrafficBucket>,
    pub top_apps: Vec<TrafficRankItem>,
    pub top_nodes: Vec<TrafficRankItem>,
    pub is_openwrt: bool,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredCounter {
    #[serde(default)]
    upload: u64,
    #[serde(default)]
    download: u64,
    #[serde(default)]
    connections: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredDailyRecord {
    #[serde(default)]
    upload: u64,
    #[serde(default)]
    download: u64,
    #[serde(default)]
    connections: u64,
    #[serde(default)]
    apps: HashMap<String, StoredCounter>,
    #[serde(default)]
    nodes: HashMap<String, StoredCounter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedTrafficStats {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    daily: BTreeMap<String, StoredDailyRecord>,
}

fn default_version() -> u32 {
    1
}

impl Default for PersistedTrafficStats {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at: None,
            daily: BTreeMap::new(),
        }
    }
}

pub struct TrafficStatsStore {
    path: PathBuf,
    data: PersistedTrafficStats,
    /// Tracks last-seen `(upload, download)` bytes per active connection ID to prevent double counting.
    active_seen: HashMap<String, (u64, u64)>,
    dirty: bool,
    last_flush: Instant,
}

impl Default for TrafficStatsStore {
    fn default() -> Self {
        Self::load_from_path(store::traffic_stats_path())
    }
}

impl TrafficStatsStore {
    pub fn load_default() -> Self {
        Self::load_from_path(store::traffic_stats_path())
    }

    pub fn load_from_path(path: PathBuf) -> Self {
        let mut data = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedTrafficStats>(&raw).ok())
            .unwrap_or_default();
        prune_old_days(&mut data.daily, Local::now().date_naive());
        Self {
            path,
            data,
            active_seen: HashMap::new(),
            dirty: false,
            last_flush: Instant::now(),
        }
    }

    pub fn ingest(&mut self, conns: &[ConnectionItem], is_openwrt: bool) {
        self.ingest_at(conns, Local::now().date_naive(), is_openwrt);
    }

    fn ingest_at(&mut self, conns: &[ConnectionItem], today: NaiveDate, is_openwrt: bool) {
        let today_key = today.format("%Y-%m-%d").to_string();
        let mut live_ids: HashSet<&str> = HashSet::with_capacity(conns.len());
        let mut changed = false;

        for conn in conns {
            if conn.id.is_empty() {
                continue;
            }
            live_ids.insert(conn.id.as_str());

            let (prev_u, prev_d, is_new) = match self.active_seen.get(&conn.id) {
                Some(&(u, d)) => (u, d, false),
                None => (0, 0, true),
            };
            let du = conn.upload.saturating_sub(prev_u);
            let dd = conn.download.saturating_sub(prev_d);

            // Always update watermark so closed/reused counters stay monotonic
            let next_u = prev_u.max(conn.upload);
            let next_d = prev_d.max(conn.download);
            self.active_seen.insert(conn.id.clone(), (next_u, next_d));

            if !is_new && du == 0 && dd == 0 {
                continue;
            }

            let day_rec = self.data.daily.entry(today_key.clone()).or_default();
            day_rec.upload = day_rec.upload.saturating_add(du);
            day_rec.download = day_rec.download.saturating_add(dd);
            if is_new {
                day_rec.connections = day_rec.connections.saturating_add(1);
            }

            let app_label = extract_app_label(conn, is_openwrt);
            let app_entry = day_rec.apps.entry(app_label).or_default();
            app_entry.upload = app_entry.upload.saturating_add(du);
            app_entry.download = app_entry.download.saturating_add(dd);
            if is_new {
                app_entry.connections = app_entry.connections.saturating_add(1);
            }

            let node_label = extract_node_label(conn);
            let node_entry = day_rec.nodes.entry(node_label).or_default();
            node_entry.upload = node_entry.upload.saturating_add(du);
            node_entry.download = node_entry.download.saturating_add(dd);
            if is_new {
                node_entry.connections = node_entry.connections.saturating_add(1);
            }

            changed = true;
        }

        // Evict closed connections from watermark map so memory stays bounded to active set
        self.active_seen
            .retain(|id, _| live_ids.contains(id.as_str()));

        if changed {
            self.data.updated_at = Some(Utc::now().to_rfc3339());
            self.dirty = true;
        }
    }

    pub fn reset_active_watermarks(&mut self) {
        self.active_seen.clear();
    }

    pub fn flush_if_due(&mut self, is_openwrt: bool) {
        if !self.dirty {
            return;
        }
        let interval = if is_openwrt {
            OPENWRT_FLUSH_INTERVAL
        } else {
            DESKTOP_FLUSH_INTERVAL
        };
        if self.last_flush.elapsed() >= interval {
            let _ = self.flush_now();
        }
    }

    pub fn flush_now(&mut self) -> anyhow::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        prune_old_days(&mut self.data.daily, Local::now().date_naive());
        for rec in self.data.daily.values_mut() {
            trim_rank_map(&mut rec.apps, MAX_DAILY_RANK_ENTRIES);
            trim_rank_map(&mut rec.nodes, MAX_DAILY_RANK_ENTRIES);
        }
        write_json_atomic(&self.path, &self.data)?;
        self.dirty = false;
        self.last_flush = Instant::now();
        Ok(())
    }

    pub fn clear(&mut self) -> anyhow::Result<()> {
        self.data = PersistedTrafficStats::default();
        self.active_seen.clear();
        self.dirty = false;
        self.last_flush = Instant::now();
        write_json_atomic(&self.path, &self.data)?;
        Ok(())
    }

    pub fn snapshot(&self, requested_days: usize, is_openwrt: bool) -> TrafficStatsSnapshot {
        self.snapshot_at(requested_days, Local::now().date_naive(), is_openwrt)
    }

    fn snapshot_at(
        &self,
        requested_days: usize,
        today: NaiveDate,
        is_openwrt: bool,
    ) -> TrafficStatsSnapshot {
        let days = requested_days.clamp(1, MAX_RETENTION_DAYS);
        let start_date = today - ChronoDuration::days((days - 1) as i64);
        let today_key = today.format("%Y-%m-%d").to_string();

        let mut daily = Vec::with_capacity(days);
        let mut total_upload: u64 = 0;
        let mut total_download: u64 = 0;
        let mut total_connections: u64 = 0;
        let mut app_totals: HashMap<String, StoredCounter> = HashMap::new();
        let mut node_totals: HashMap<String, StoredCounter> = HashMap::new();

        for offset in 0..days {
            let date = start_date + ChronoDuration::days(offset as i64);
            let key = date.format("%Y-%m-%d").to_string();
            if let Some(rec) = self.data.daily.get(&key) {
                total_upload = total_upload.saturating_add(rec.upload);
                total_download = total_download.saturating_add(rec.download);
                total_connections = total_connections.saturating_add(rec.connections);
                daily.push(DailyTrafficBucket {
                    date: key,
                    upload: rec.upload,
                    download: rec.download,
                    connections: rec.connections,
                });
                for (name, c) in &rec.apps {
                    let entry = app_totals.entry(name.clone()).or_default();
                    entry.upload = entry.upload.saturating_add(c.upload);
                    entry.download = entry.download.saturating_add(c.download);
                    entry.connections = entry.connections.saturating_add(c.connections);
                }
                for (name, c) in &rec.nodes {
                    let entry = node_totals.entry(name.clone()).or_default();
                    entry.upload = entry.upload.saturating_add(c.upload);
                    entry.download = entry.download.saturating_add(c.download);
                    entry.connections = entry.connections.saturating_add(c.connections);
                }
            } else {
                daily.push(DailyTrafficBucket {
                    date: key,
                    upload: 0,
                    download: 0,
                    connections: 0,
                });
            }
        }

        let (today_upload, today_download) = self
            .data
            .daily
            .get(&today_key)
            .map(|r| (r.upload, r.download))
            .unwrap_or((0, 0));

        TrafficStatsSnapshot {
            days,
            total_upload,
            total_download,
            total_connections,
            today_upload,
            today_download,
            daily,
            top_apps: rank_top_items(app_totals, TOP_RESULT_LIMIT),
            top_nodes: rank_top_items(node_totals, TOP_RESULT_LIMIT),
            is_openwrt,
            updated_at: self.data.updated_at.clone(),
        }
    }
}

fn extract_app_label(conn: &ConnectionItem, is_openwrt: bool) -> String {
    if is_openwrt {
        let ip = conn.source_ip.trim();
        if !ip.is_empty() {
            return ip.to_string();
        }
        let proc = conn.process.trim();
        if !proc.is_empty() {
            return proc.to_string();
        }
        return "未知设备".to_string();
    }
    let proc = conn.process.trim();
    if !proc.is_empty() {
        return proc.to_string();
    }
    let ip = conn.source_ip.trim();
    if !ip.is_empty() && ip != "127.0.0.1" && ip != "::1" {
        return ip.to_string();
    }
    "系统 / 未知".to_string()
}

fn extract_node_label(conn: &ConnectionItem) -> String {
    // Mihomo chains are ordered [leaf_node, ..., top_group]
    if let Some(first) = conn.chains.first() {
        let trimmed = first.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "DIRECT".to_string()
}

fn prune_old_days(daily: &mut BTreeMap<String, StoredDailyRecord>, today: NaiveDate) {
    let cutoff = today - ChronoDuration::days((MAX_RETENTION_DAYS as i64) - 1);
    let cutoff_key = cutoff.format("%Y-%m-%d").to_string();
    daily.retain(|k, _| k.as_str() >= cutoff_key.as_str());
}

fn trim_rank_map(map: &mut HashMap<String, StoredCounter>, max_entries: usize) {
    if map.len() <= max_entries {
        return;
    }
    let mut entries: Vec<(String, StoredCounter)> = map.drain().collect();
    entries.sort_by(|a, b| {
        let ta = a.1.upload.saturating_add(a.1.download);
        let tb = b.1.upload.saturating_add(b.1.download);
        tb.cmp(&ta)
            .then_with(|| b.1.connections.cmp(&a.1.connections))
            .then_with(|| a.0.cmp(&b.0))
    });
    entries.truncate(max_entries);
    for (k, v) in entries {
        map.insert(k, v);
    }
}

fn rank_top_items(map: HashMap<String, StoredCounter>, limit: usize) -> Vec<TrafficRankItem> {
    let mut items: Vec<TrafficRankItem> = map
        .into_iter()
        .filter(|(_, c)| c.upload > 0 || c.download > 0 || c.connections > 0)
        .map(|(name, c)| TrafficRankItem {
            name,
            upload: c.upload,
            download: c.download,
            connections: c.connections,
        })
        .collect();
    items.sort_by(|a, b| {
        let ta = a.upload.saturating_add(a.download);
        let tb = b.upload.saturating_add(b.download);
        tb.cmp(&ta)
            .then_with(|| b.connections.cmp(&a.connections))
            .then_with(|| a.name.cmp(&b.name))
    });
    items.truncate(limit);
    items
}

fn write_json_atomic(path: &Path, data: &PersistedTrafficStats) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let serialized = serde_json::to_string(data)?;
    fs::write(&tmp, serialized)?;
    if let Err(_) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_conn(id: &str, process: &str, ip: &str, node: &str, up: u64, down: u64) -> ConnectionItem {
        ConnectionItem {
            id: id.to_string(),
            host: "example.com".to_string(),
            dst_port: "443".to_string(),
            source_ip: ip.to_string(),
            network: "tcp".to_string(),
            conn_type: "HTTP".to_string(),
            process: process.to_string(),
            process_path: String::new(),
            rule: "MATCH".to_string(),
            rule_payload: String::new(),
            chains: vec![node.to_string(), "Proxy".to_string()],
            upload: up,
            download: down,
            start: String::new(),
            closed_at: None,
        }
    }

    #[test]
    fn incremental_deltas_avoid_double_counting_and_persist_roundtrip() {
        let tmp_dir = std::env::temp_dir().join(format!("mio_stats_test_{}", uuid::Uuid::new_v4()));
        let path = tmp_dir.join("traffic_stats.json");
        let day = NaiveDate::from_ymd_opt(2026, 6, 15).unwrap();

        let mut store = TrafficStatsStore::load_from_path(path.clone());
        store.ingest_at(
            &[
                sample_conn("c1", "chrome", "127.0.0.1", "HK-01", 100, 500),
                sample_conn("c2", "curl", "127.0.0.1", "DIRECT", 50, 200),
            ],
            day,
            false,
        );
        // Second poll: c1 grows, c2 closes
        store.ingest_at(
            &[sample_conn("c1", "chrome", "127.0.0.1", "HK-01", 250, 1500)],
            day,
            false,
        );
        store.flush_now().unwrap();

        let reloaded = TrafficStatsStore::load_from_path(path.clone());
        let snap = reloaded.snapshot_at(7, day, false);
        assert_eq!(snap.total_upload, 300);
        assert_eq!(snap.total_download, 1700);
        assert_eq!(snap.total_connections, 2);
        assert_eq!(snap.daily.len(), 7);
        assert_eq!(snap.daily.last().unwrap().date, "2026-06-15");
        assert_eq!(snap.top_apps[0].name, "chrome");
        assert_eq!(snap.top_apps[0].download, 1500);
        assert_eq!(snap.top_nodes[0].name, "HK-01");

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn openwrt_groups_by_source_ip_and_prunes_past_30_days() {
        let tmp_dir = std::env::temp_dir().join(format!("mio_stats_wrt_{}", uuid::Uuid::new_v4()));
        let path = tmp_dir.join("traffic_stats.json");
        let old_day = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 6, 15).unwrap();

        let mut store = TrafficStatsStore::load_from_path(path.clone());
        store.ingest_at(
            &[sample_conn("old", "", "192.168.1.10", "US-01", 1000, 2000)],
            old_day,
            true,
        );
        store.ingest_at(
            &[sample_conn("new", "", "192.168.1.25", "JP-02", 400, 800)],
            today,
            true,
        );
        prune_old_days(&mut store.data.daily, today);

        let snap = store.snapshot_at(30, today, true);
        assert_eq!(snap.total_upload, 400);
        assert_eq!(snap.total_download, 800);
        assert_eq!(snap.top_apps[0].name, "192.168.1.25");
        assert_eq!(snap.top_nodes[0].name, "JP-02");

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
