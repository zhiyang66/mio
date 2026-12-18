use crate::models::ConnectionItem;
use crate::store;
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const MAX_RETENTION_DAYS: usize = 90;
const MAX_DAILY_RANK_ENTRIES: usize = 64;
const OPENWRT_DAILY_RANK_ENTRIES: usize = 24;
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
    pub top_domains: Vec<TrafficRankItem>,
    pub hourly: Vec<DailyTrafficBucket>,
    pub direct_bytes: u64,
    pub proxy_bytes: u64,
    pub partial_history: bool,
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
    #[serde(default)]
    domains: HashMap<String, StoredCounter>,
    #[serde(default)]
    hours: BTreeMap<u8, StoredCounter>,
    #[serde(default)]
    direct: u64,
    #[serde(default)]
    proxy: u64,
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
            version: 2,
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
    /// Tracks last-seen Mihomo session-wide `(uploadTotal, downloadTotal)` so short-lived
    /// connections finishing between polls (especially 10s OpenWrt ticks) are never lost.
    last_session_totals: Option<(u64, u64)>,
    // Bytes charged from visible connections before the session counters became available.
    prepaid: (u64, u64),
    dirty: bool,
    last_is_openwrt: bool,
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
        let today = Local::now().date_naive();
        if today.year() >= 2020 {
            prune_old_days(&mut data.daily, today);
            data.version = 2;
        }
        Self {
            path,
            data,
            active_seen: HashMap::new(),
            last_session_totals: None,
            prepaid: (0, 0),
            dirty: false,
            last_is_openwrt: false,
            last_flush: Instant::now(),
        }
    }

    pub fn ingest(
        &mut self,
        conns: &[ConnectionItem],
        session_upload_total: u64,
        session_download_total: u64,
        is_openwrt: bool,
    ) {
        self.ingest_at(
            conns,
            session_upload_total,
            session_download_total,
            Local::now().naive_local(),
            is_openwrt,
        );
    }

    fn ingest_at(
        &mut self,
        conns: &[ConnectionItem],
        session_upload_total: u64,
        session_download_total: u64,
        at: chrono::NaiveDateTime,
        is_openwrt: bool,
    ) {
        let today = at.date();
        self.last_is_openwrt = is_openwrt;
        let limit = if is_openwrt {
            OPENWRT_DAILY_RANK_ENTRIES
        } else {
            MAX_DAILY_RANK_ENTRIES
        };
        if self
            .last_session_totals
            .is_some_and(|(u, d)| session_upload_total < u && session_download_total < d)
        {
            self.active_seen.clear();
        }
        // Ignore unsynced RTC dates (e.g. OpenWrt 1970-01-01 before NTP sync)
        if today.year() < 2020 {
            return;
        }
        let today_key = today.format("%Y-%m-%d").to_string();
        let mut live_ids: HashSet<&str> = HashSet::with_capacity(conns.len());
        let mut conn_sum_du: u64 = 0;
        let mut conn_sum_dd: u64 = 0;
        let mut new_conn_count: u64 = 0;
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

            conn_sum_du = conn_sum_du.saturating_add(du);
            conn_sum_dd = conn_sum_dd.saturating_add(dd);
            if is_new {
                new_conn_count = new_conn_count.saturating_add(1);
            }

            let day_rec = self.data.daily.entry(today_key.clone()).or_default();
            let app_label = extract_app_label(conn, is_openwrt);
            accumulate(
                day_rec.apps.entry(app_label).or_default(),
                du,
                dd,
                is_new as u64,
            );
            let node_label = extract_node_label(conn);
            let bytes = du.saturating_add(dd);
            match node_label.as_str() {
                "DIRECT" => day_rec.direct = day_rec.direct.saturating_add(bytes),
                "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE" | "未知" => {}
                _ => day_rec.proxy = day_rec.proxy.saturating_add(bytes),
            }
            accumulate(
                day_rec.nodes.entry(node_label).or_default(),
                du,
                dd,
                is_new as u64,
            );
            if let Some(domain) = domain_label(&conn.host) {
                accumulate(
                    day_rec.domains.entry(domain).or_default(),
                    du,
                    dd,
                    is_new as u64,
                );
            }
            for map in [&mut day_rec.apps, &mut day_rec.nodes, &mut day_rec.domains] {
                if map.len() > limit * 2 {
                    trim_rank_map(map, limit);
                }
            }
            changed = true;
        }

        // Reconcile against Mihomo's cumulative session totals so short-lived connections
        // that finish between polling ticks (e.g. 10s OpenWrt intervals) are never undercounted.
        // Session counters are authoritative. Mixing max(session, visible)
        // per poll can charge the same bytes twice when samples are staggered.
        // A single direction rolling over does not reset the other one.
        let (prev_u, prev_d) = self.last_session_totals.unwrap_or_default();
        let delta = |now: u64, prev: u64, visible: u64, prepaid: &mut u64| {
            if now == 0 && prev == 0 {
                *prepaid = prepaid.saturating_add(visible);
                visible
            } else {
                if now < prev {
                    *prepaid = 0;
                }
                let increase = now.checked_sub(prev).unwrap_or(now);
                let covered = increase.min(*prepaid);
                *prepaid -= covered;
                increase - covered
            }
        };
        let effective_du = delta(session_upload_total, prev_u, conn_sum_du, &mut self.prepaid.0);
        let effective_dd = delta(session_download_total, prev_d, conn_sum_dd, &mut self.prepaid.1);
        self.last_session_totals = Some((session_upload_total, session_download_total));
        if effective_du > 0 || effective_dd > 0 || new_conn_count > 0 {
            let day_rec = self.data.daily.entry(today_key).or_default();
            accumulate(
                day_rec.hours.entry(at.hour() as u8).or_default(),
                effective_du,
                effective_dd,
                new_conn_count,
            );
            day_rec.upload = day_rec.upload.saturating_add(effective_du);
            day_rec.download = day_rec.download.saturating_add(effective_dd);
            day_rec.connections = day_rec.connections.saturating_add(new_conn_count);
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
        self.last_session_totals = None;
        self.prepaid = (0, 0);
    }

    pub fn flush_if_due(&mut self, is_openwrt: bool) {
        self.last_is_openwrt = is_openwrt;
        if !self.dirty {
            return;
        }
        let interval = if is_openwrt {
            OPENWRT_FLUSH_INTERVAL
        } else {
            DESKTOP_FLUSH_INTERVAL
        };
        if self.last_flush.elapsed() >= interval {
            if self.flush_now().is_err() {
                // Back off even on write failure (full/RO flash) to avoid retry storms
                self.last_flush = Instant::now();
            }
        }
    }

    pub fn flush_now(&mut self) -> anyhow::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let today = Local::now().date_naive();
        if today.year() >= 2020 {
            prune_old_days(&mut self.data.daily, today);
        }
        let limit = if self.last_is_openwrt {
            OPENWRT_DAILY_RANK_ENTRIES
        } else {
            MAX_DAILY_RANK_ENTRIES
        };
        for rec in self.data.daily.values_mut() {
            trim_rank_map(&mut rec.apps, limit);
            trim_rank_map(&mut rec.nodes, limit);
            trim_rank_map(&mut rec.domains, limit);
        }
        write_json_atomic(&self.path, &self.data)?;
        self.dirty = false;
        self.last_flush = Instant::now();
        Ok(())
    }

    pub fn clear(&mut self) -> anyhow::Result<()> {
        self.data = PersistedTrafficStats::default();
        // Preserve `active_seen` and `last_session_totals` watermarks so already-open
        // connections do not immediately resurrect their pre-clear cumulative byte counts.
        self.dirty = false;
        self.last_flush = Instant::now();
        write_json_atomic(&self.path, &self.data)?;
        Ok(())
    }

    /// Look up the retained counters directly, even for nodes outside the top eight.
    pub fn node_bytes(&self, name: &str) -> Option<u64> {
        let today = Local::now().date_naive();
        let oldest = today - ChronoDuration::days(MAX_RETENTION_DAYS as i64 - 1);
        self.data.daily.range(oldest.to_string()..=today.to_string())
            .filter_map(|(_, day)| day.nodes.get(name))
            .map(|c| c.upload.saturating_add(c.download))
            .reduce(u64::saturating_add)
    }

    pub fn snapshot(&self, requested_days: usize, is_openwrt: bool) -> TrafficStatsSnapshot {
        let today = Local::now().date_naive();
        self.snapshot_at_with_today(requested_days, today, today, is_openwrt)
    }

    pub fn range(&self, days: usize, end: Option<&str>, is_openwrt: bool) -> TrafficStatsSnapshot {
        let today = Local::now().date_naive();
        let oldest = today - ChronoDuration::days(MAX_RETENTION_DAYS as i64 - 1);
        let end_date = end
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            .unwrap_or(today)
            .clamp(oldest, today);
        self.snapshot_at_with_today(
            days.min((end_date - oldest).num_days() as usize + 1),
            end_date,
            today,
            is_openwrt,
        )
    }

    #[cfg(test)]
    fn snapshot_at(
        &self,
        requested_days: usize,
        today: NaiveDate,
        is_openwrt: bool,
    ) -> TrafficStatsSnapshot {
        self.snapshot_at_with_today(requested_days, today, today, is_openwrt)
    }

    fn snapshot_at_with_today(
        &self,
        requested_days: usize,
        end_date: NaiveDate,
        actual_today: NaiveDate,
        is_openwrt: bool,
    ) -> TrafficStatsSnapshot {
        let days = requested_days.clamp(1, MAX_RETENTION_DAYS);
        let start_date = end_date - ChronoDuration::days((days - 1) as i64);
        let today_key = actual_today.format("%Y-%m-%d").to_string();

        let mut daily = Vec::with_capacity(days);
        let mut total_upload: u64 = 0;
        let mut total_download: u64 = 0;
        let mut total_connections: u64 = 0;
        let mut hourly = Vec::new();
        let mut domain_totals = HashMap::new();
        let (mut direct_bytes, mut proxy_bytes) = (0u64, 0u64);
        let mut partial_history = false;
        let mut app_totals: HashMap<String, StoredCounter> = HashMap::new();
        let mut node_totals: HashMap<String, StoredCounter> = HashMap::new();

        for offset in 0..days {
            let date = start_date + ChronoDuration::days(offset as i64);
            let key = date.format("%Y-%m-%d").to_string();
            if let Some(rec) = self.data.daily.get(&key) {
                total_upload = total_upload.saturating_add(rec.upload);
                total_download = total_download.saturating_add(rec.download);
                total_connections = total_connections.saturating_add(rec.connections);
                direct_bytes = direct_bytes.saturating_add(rec.direct);
                proxy_bytes = proxy_bytes.saturating_add(rec.proxy);
                let mut known = 0u64;
                for (hour, c) in &rec.hours {
                    known = known.saturating_add(c.upload).saturating_add(c.download);
                    if days == 1 {
                        hourly.push(DailyTrafficBucket {
                            date: format!("{hour:02}:00"),
                            upload: c.upload,
                            download: c.download,
                            connections: c.connections,
                        });
                    }
                }
                partial_history |= known < rec.upload.saturating_add(rec.download);
                for (name, c) in &rec.domains {
                    accumulate(
                        domain_totals.entry(name.clone()).or_default(),
                        c.upload,
                        c.download,
                        c.connections,
                    );
                }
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
            top_domains: rank_top_items(domain_totals, TOP_RESULT_LIMIT),
            hourly,
            direct_bytes,
            proxy_bytes,
            partial_history,
            is_openwrt,
            updated_at: self.data.updated_at.clone(),
        }
    }
}

fn accumulate(c: &mut StoredCounter, up: u64, down: u64, count: u64) {
    c.upload = c.upload.saturating_add(up);
    c.download = c.download.saturating_add(down);
    c.connections = c.connections.saturating_add(count);
}

fn domain_label(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.');
    if host.len() > 253
        || !host.contains('.')
        || host.parse::<std::net::IpAddr>().is_ok()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

fn extract_app_label(conn: &ConnectionItem, is_openwrt: bool) -> String {
    if is_openwrt {
        let ip = conn.source_ip.trim();
        if !ip.is_empty() {
            return ip.to_string();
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
    // `parse_connections_payload` reverses Mihomo's raw chains into [top_group, ..., leaf_node]
    if let Some(last) = conn.chains.last() {
        let trimmed = last.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "未知".to_string()
}

fn prune_old_days(daily: &mut BTreeMap<String, StoredDailyRecord>, today: NaiveDate) {
    let cutoff = today - ChronoDuration::days((MAX_RETENTION_DAYS as i64) - 1);
    let cutoff_key = cutoff.format("%Y-%m-%d").to_string();
    let today_key = today.format("%Y-%m-%d").to_string();
    daily.retain(|k, _| k.as_str() >= cutoff_key.as_str() && k.as_str() <= today_key.as_str());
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
    {
        let mut f = File::create(&tmp)?;
        f.write_all(serialized.as_bytes())?;
        let _ = f.sync_all();
    }
    if let Err(err) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            let _ = fs::remove_file(path);
            if fs::rename(&tmp, path).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_conn(
        id: &str,
        process: &str,
        ip: &str,
        node: &str,
        up: u64,
        down: u64,
    ) -> ConnectionItem {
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
            // Matches `parse_connections_payload` ordering: [top_group, ..., leaf_node]
            chains: vec!["Proxy".to_string(), node.to_string()],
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
        let day = Local::now().date_naive();
        let expected_date = day.format("%Y-%m-%d").to_string();

        let mut store = TrafficStatsStore::load_from_path(path.clone());
        store.ingest_at(
            &[
                sample_conn("c1", "chrome", "127.0.0.1", "HK-01", 100, 500),
                sample_conn("c2", "curl", "127.0.0.1", "DIRECT", 50, 200),
            ],
            150,
            700,
            day.and_hms_opt(12, 0, 0).unwrap(),
            false,
        );
        // Second poll: c1 grows, c2 closes, and an untracked short connection added +1000 down
        store.ingest_at(
            &[sample_conn("c1", "chrome", "127.0.0.1", "HK-01", 250, 1500)],
            300,
            2700,
            day.and_hms_opt(12, 0, 0).unwrap(),
            false,
        );
        store.flush_now().unwrap();

        let reloaded = TrafficStatsStore::load_from_path(path.clone());
        let snap = reloaded.snapshot_at(7, day, false);
        assert_eq!(snap.total_upload, 300);
        assert_eq!(snap.total_download, 2700);
        assert_eq!(snap.total_connections, 2);
        assert_eq!(snap.daily.len(), 7);
        assert_eq!(snap.daily.last().unwrap().date, expected_date);
        assert_eq!(snap.top_apps[0].name, "chrome");
        assert_eq!(snap.top_apps[0].download, 1500);
        assert_eq!(snap.top_nodes[0].name, "HK-01");

        // Clearing while c1 is still open must NOT resurrect c1's pre-clear bytes on next poll
        store.clear().unwrap();
        store.ingest_at(
            &[sample_conn("c1", "chrome", "127.0.0.1", "HK-01", 260, 1600)],
            310,
            2800,
            day.and_hms_opt(12, 0, 0).unwrap(),
            false,
        );
        let after_clear = store.snapshot_at(7, day, false);
        assert_eq!(after_clear.total_upload, 10);
        assert_eq!(after_clear.total_download, 100);

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn legacy_history_and_midnight_rollover_keep_only_observed_details() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stats.json");
        let today = Local::now().date_naive();
        let yesterday = today.pred_opt().unwrap();
        let legacy = serde_json::json!({"version":1,"daily":{(yesterday.to_string()):{"upload":7,"download":15}}});
        fs::write(&path, legacy.to_string()).unwrap();
        let mut store = TrafficStatsStore::load_from_path(path.clone());
        let old = store.range(1, Some(&yesterday.to_string()), false);
        assert!(old.partial_history && old.top_domains.is_empty() && old.hourly.is_empty());
        assert_eq!(old.total_upload, 7);
        let mut conn = sample_conn("one", "browser", "", "DIRECT", 10, 20);
        conn.host = "EXAMPLE.com.".into();
        store.ingest_at(
            &[conn.clone()],
            10,
            20,
            yesterday.and_hms_opt(23, 59, 59).unwrap(),
            false,
        );
        conn.upload += 5;
        store.ingest_at(
            &[conn.clone()],
            15,
            20,
            today.and_hms_opt(0, 0, 1).unwrap(),
            false,
        );
        store.ingest_at(
            &[conn.clone()],
            15,
            20,
            today.and_hms_opt(1, 0, 0).unwrap(),
            false,
        );
        store.reset_active_watermarks();
        let mut other = sample_conn("one", "browser", "", "Proxy", 4, 11);
        other.host = "https://example.org/key?secret=foo".into();
        store.ingest_at(&[other], 4, 11, today.and_hms_opt(2, 0, 0).unwrap(), false);
        store.flush_now().unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("secret"));
        let current = TrafficStatsStore::load_from_path(path).snapshot(1, false);
        assert_eq!((current.total_upload, current.total_download), (9, 11));
        assert_eq!((current.direct_bytes, current.proxy_bytes), (5, 15));
        assert_eq!(current.hourly.len(), 2);
        assert_eq!(current.hourly[1].date, "02:00");
        assert_eq!(current.top_domains[0].name, "example.com");
        assert_eq!(current.top_domains[0].upload, 5);
        assert!(!current.partial_history);
        assert_eq!(store.snapshot(2, false).total_upload, 26);
        assert!(domain_label("192.0.2.1").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn session_catching_up_to_visible_bytes_only_charges_the_difference() {
        let mut store = TrafficStatsStore::load_from_path(
            std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
        );
        let t = Local::now().naive_local();
        let c = sample_conn("early", "browser", "", "HK", 100, 200);
        store.ingest_at(&[c], 0, 0, t, false);
        store.ingest_at(&[], 40, 210, t, false);
        store.ingest_at(&[], 120, 220, t, false);
        let snap = store.snapshot(1, false);
        assert_eq!((snap.total_upload, snap.total_download), (120, 220));
        assert_eq!(store.node_bytes("HK"), Some(300));
        assert_eq!(store.node_bytes("missing"), None);
    }

    #[test]
    fn staggered_connection_and_one_sided_reset_do_not_recount_bytes() {
        let mut store = TrafficStatsStore::load_from_path(
            std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()),
        );
        let t = Local::now().naive_local();
        store.ingest_at(&[], 100, 200, t, false);
        let c = sample_conn("late", "browser", "", "DIRECT", 100, 200);
        store.ingest_at(&[c.clone()], 100, 200, t, false);
        store.ingest_at(&[c], 2, 220, t, false);
        let snap = store.snapshot(1, false);
        assert_eq!((snap.total_upload, snap.total_download), (102, 220));
    }

    #[test]
    fn openwrt_groups_by_source_ip_and_prunes_past_90_days() {
        let tmp_dir = std::env::temp_dir().join(format!("mio_stats_wrt_{}", uuid::Uuid::new_v4()));
        let path = tmp_dir.join("traffic_stats.json");
        let today = Local::now().date_naive();
        let old_day = today - ChronoDuration::days(95);

        let mut store = TrafficStatsStore::load_from_path(path.clone());
        store.ingest_at(
            &[sample_conn("old", "", "192.168.1.10", "US-01", 1000, 2000)],
            1000,
            2000,
            old_day.and_hms_opt(12, 0, 0).unwrap(),
            true,
        );
        store.ingest_at(
            &[sample_conn("new", "", "192.168.1.25", "JP-02", 400, 800)],
            1400,
            2800,
            today.and_hms_opt(12, 0, 0).unwrap(),
            true,
        );
        prune_old_days(&mut store.data.daily, today);

        assert_eq!(store.data.daily.len(), 1);
        let snap = store.snapshot_at(30, today, true);
        assert_eq!(snap.total_upload, 400);
        assert_eq!(snap.total_download, 800);
        assert_eq!(snap.top_apps[0].name, "192.168.1.25");
        assert_eq!(snap.top_nodes[0].name, "JP-02");

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
