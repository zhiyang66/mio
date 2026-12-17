use crate::models::{ProxiesOverview, ProxyNodeItem, SubscriptionTrafficInfo};
use chrono::{NaiveDate, TimeZone, Utc};
use regex::Regex;
use serde_yaml::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct RemoteSubscriptionMeta {
    pub name: Option<String>,
    pub body: Option<String>,
    pub traffic_info: Option<SubscriptionTrafficInfo>,
}

pub fn decode_base64_str(input: &str) -> Option<String> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for &b in &cleaned {
        if b == b'=' {
            break;
        }
        let v = val(b)?;
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    String::from_utf8(out).ok()
}

pub fn parse_filename_from_content_disposition(cd: &str) -> Option<String> {
    // Prefer RFC 5987 filename*=UTF-8''...
    for part in cd.split(';') {
        let p = part.trim();
        let lower = p.to_ascii_lowercase();
        if lower.starts_with("filename*=") {
            let raw = p[10..].trim().trim_matches('"');
            let encoded = raw.split("''").nth(1).unwrap_or(raw);
            if let Ok(decoded) = urlencoding::decode(encoded) {
                let clean = decoded
                    .trim()
                    .trim_end_matches(".yaml")
                    .trim_end_matches(".yml")
                    .trim_end_matches(".txt")
                    .trim();
                if !clean.is_empty() {
                    return Some(clean.to_string());
                }
            }
        }
    }
    for part in cd.split(';') {
        let p = part.trim();
        let lower = p.to_ascii_lowercase();
        if lower.starts_with("filename=") {
            let raw = p[9..].trim().trim_matches('"');
            let decoded = urlencoding::decode(raw)
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| raw.to_string());
            let clean = decoded
                .trim()
                .trim_end_matches(".yaml")
                .trim_end_matches(".yml")
                .trim_end_matches(".txt")
                .trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn parse_u64_flexible(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = trimmed.parse::<u64>() {
        return Some(v);
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        if f.is_finite() && f >= 0.0 {
            return Some(f.round() as u64);
        }
    }
    None
}

/// Parses standard Clash/Mihomo `Subscription-Userinfo` HTTP header:
/// e.g. `upload=12345; download=67890; total=107374182400; expire=1798502400`
pub fn parse_subscription_userinfo_header(raw: &str) -> Option<SubscriptionTrafficInfo> {
    let mut info = SubscriptionTrafficInfo {
        source: Some("header".to_string()),
        ..Default::default()
    };
    let mut matched = false;
    for part in raw.split([';', ',']) {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let Some(num) = parse_u64_flexible(v) else {
            continue;
        };
        match key.as_str() {
            "upload" => {
                info.upload = num;
                matched = true;
            }
            "download" => {
                info.download = num;
                matched = true;
            }
            "total" => {
                info.total = num;
                matched = true;
            }
            "expire" => {
                info.expire = num;
                matched = true;
            }
            _ => {}
        }
    }
    if matched && info.has_any_data() {
        Some(info)
    } else {
        None
    }
}

fn size_to_bytes(val: f64, unit: &str) -> Option<u64> {
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let mult: f64 = match unit.trim().to_ascii_uppercase().as_str() {
        "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0 * 1024.0,
        "G" | "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "T" | "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((val * mult).round() as u64)
}

fn parse_date_to_unix_secs(text: &str) -> Option<u64> {
    let re = Regex::new(r"(20\d{2})[-/.年](\d{1,2})[-/.月](\d{1,2})").ok()?;
    let cap = re.captures(text)?;
    let year: i32 = cap.get(1)?.as_str().parse().ok()?;
    let month: u32 = cap.get(2)?.as_str().parse().ok()?;
    let day: u32 = cap.get(3)?.as_str().parse().ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let dt = Utc.from_utc_datetime(&date.and_hms_opt(23, 59, 59)?);
    let ts = dt.timestamp();
    if ts > 0 {
        Some(ts as u64)
    } else {
        None
    }
}

/// Extracts subscription traffic quota & expiration from Clash YAML info-nodes when the
/// subscription server does not provide a `Subscription-Userinfo` HTTP header (or for local files).
/// Examples supported:
/// - `Traffic: 0 GB | 150 GB`
/// - `已用流量：12.5GB / 100GB`
/// - `剩余流量：456.78 GB`
/// - `剩余流量：80.5 GB / 100 GB`
/// - `Expire: 2026-12-29` / `套餐到期：2026-12-29`
pub fn extract_traffic_info_from_yaml(yaml_content: &str) -> Option<SubscriptionTrafficInfo> {
    if yaml_content.trim().is_empty() {
        return None;
    }
    let Value::Mapping(map) = serde_yaml::from_str::<Value>(yaml_content).ok()? else {
        return None;
    };
    let Value::Sequence(proxies) = map.get(&Value::String("proxies".into()))? else {
        return None;
    };

    // Require non-ASCII-letter trailing boundary so CJK text right after unit (e.g. "88.5GB每月")
    // matches cleanly while rejecting partial tokens like "20Mbps" or lowercase time units like "30m".
    let pair_re = Regex::new(
        r"(\d+(?:\.\d+)?)\s*((?i:TB|TiB|GB|GiB|MB|MiB|KB|KiB|T|G|K|B)|M)\s*[|/／]\s*(\d+(?:\.\d+)?)\s*((?i:TB|TiB|GB|GiB|MB|MiB|KB|KiB|T|G|K|B)|M)(?:$|[^A-Za-z])",
    )
    .ok()?;
    let single_re = Regex::new(
        r"(\d+(?:\.\d+)?)\s*((?i:TB|TiB|GB|GiB|MB|MiB|KB|KiB|T|G|K|B)|M)(?:$|[^A-Za-z])",
    )
    .ok()?;
    let multiplier_re = Regex::new(r"(?i)\d+(?:\.\d+)?\s*[x×倍]\s*流量").ok()?;

    let mut info = SubscriptionTrafficInfo {
        source: Some("yaml".to_string()),
        ..Default::default()
    };

    for item in proxies {
        let Some(name) = item
            .as_mapping()
            .and_then(|m| m.get(&Value::String("name".into())))
            .and_then(|v| v.as_str())
        else {
            continue;
        };
        // Never misinterpret real proxy nodes with rate tags like "3x流量"
        if multiplier_re.is_match(name) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let is_traffic_node = lower.contains("traffic")
            || lower.contains("remaining")
            || name.contains("剩余流量")
            || name.contains("已用流量")
            || name.contains("总流量")
            || name.contains("流量剩余")
            || name.contains("流量:")
            || name.contains("流量：")
            || (name.contains("剩余") && single_re.is_match(name));

        if is_traffic_node {
            if info.total == 0 {
                if let Some(cap) = pair_re.captures(name) {
                    let v1 = cap.get(1).and_then(|m| m.as_str().parse::<f64>().ok());
                    let u1 = cap.get(2).map(|m| m.as_str()).unwrap_or("");
                    let v2 = cap.get(3).and_then(|m| m.as_str().parse::<f64>().ok());
                    let u2 = cap.get(4).map(|m| m.as_str()).unwrap_or("");
                    if let (Some(b1), Some(b2)) = (
                        v1.and_then(|v| size_to_bytes(v, u1)),
                        v2.and_then(|v| size_to_bytes(v, u2)),
                    ) {
                        if b2 > 0 {
                            info.total = b2;
                            if name.contains("剩余") || lower.contains("remain") {
                                info.download = b2.saturating_sub(b1);
                            } else {
                                info.download = b1;
                            }
                        }
                    }
                    continue;
                }
            }
            if let Some(cap) = single_re.captures(name) {
                let v1 = cap.get(1).and_then(|m| m.as_str().parse::<f64>().ok());
                let u1 = cap.get(2).map(|m| m.as_str()).unwrap_or("");
                if let Some(bytes) = v1.and_then(|v| size_to_bytes(v, u1)) {
                    if name.contains("剩余") || lower.contains("remain") {
                        if info.remaining_bytes.is_none() {
                            info.remaining_bytes = Some(bytes);
                        }
                    } else if name.contains("已用") || lower.contains("used") {
                        if info.download == 0 {
                            info.download = bytes;
                        }
                    } else if name.contains("总") || lower.contains("total") {
                        if info.total == 0 {
                            info.total = bytes;
                        }
                    } else if info.remaining_bytes.is_none() && info.total == 0 {
                        info.remaining_bytes = Some(bytes);
                    }
                }
            }
        }

        let is_expire_node = lower.contains("expire")
            || name.contains("到期")
            || name.contains("过期")
            || name.contains("有效期");
        if is_expire_node && info.expire == 0 {
            if let Some(ts) = parse_date_to_unix_secs(name) {
                info.expire = ts;
            }
        }
    }

    // Reconcile split info nodes (e.g. separate "总流量" + "已用流量" or "已用流量" + "剩余流量")
    if info.total == 0 {
        if let Some(rem) = info.remaining_bytes {
            if info.download > 0 {
                info.total = info.download.saturating_add(rem);
                info.remaining_bytes = None;
            }
        }
    } else if info.download == 0 {
        if let Some(rem) = info.remaining_bytes {
            info.download = info.total.saturating_sub(rem);
            info.remaining_bytes = None;
        }
    }

    if info.has_any_data() {
        Some(info)
    } else {
        None
    }
}

/// A successful HTTP response can still be an expired subscription containing
/// only quota placeholders. Use the same exclusions as the generated groups.
pub(crate) async fn validate_provider(raw: &str, single: bool) -> Result<(), String> {
    let doc: Value = serde_yaml::from_str(raw)
        .map_err(|_| "订阅 YAML 无法解析，未替换节点".to_string())?;
    let excluded = Regex::new(crate::config_gen::EXCLUDE_INFO_REGEX).unwrap();
    if let Some(nodes) = doc["proxies"].as_sequence() {
        let usable = nodes.iter().any(|node| {
            let name = node["name"].as_str().unwrap_or("").trim();
            let kind = node["type"].as_str().unwrap_or("").trim();
            !kind.is_empty() && !is_meta_or_non_physical(name, kind) && !excluded.is_match(name)
        });
        if usable {
            return crate::override_yaml::check_provider_nodes(&doc["proxies"]).await;
        }
    }
    // A complete single profile may reference external providers exclusively.
    if single {
        if let (Some(providers), Some(groups)) = (
            doc["proxy-providers"].as_mapping(),
            doc["proxy-groups"].as_sequence(),
        ) {
            if !providers.is_empty() && groups.iter().any(|group| {
                group["include-all-providers"].as_bool() == Some(true)
                    || group["include-all"].as_bool() == Some(true)
                    || group["use"].as_sequence().is_some_and(|ids| {
                        ids.iter().any(|id| providers.contains_key(id))
                    })
            }) {
                return Ok(());
            }
        }
    }
    Err("订阅中没有可用代理节点，请检查订阅是否过期或返回了空列表".into())
}

// Compare unprefixed names within one stable subscription ID. Never return
// endpoints, credentials or even a fingerprint of the proxy definitions.
pub(crate) fn changes(old: &str, new: &str) -> crate::models::SubscriptionChange {
    let excluded = Regex::new(crate::config_gen::EXCLUDE_INFO_REGEX).unwrap();
    let read = |raw: &str| {
        let doc: Value = serde_yaml::from_str(raw).unwrap_or_default();
        let mut map = HashMap::new();
        if let Some(nodes) = doc["proxies"].as_sequence() {
            for node in nodes {
                let name = node["name"].as_str().unwrap_or("").trim();
                let kind = node["type"].as_str().unwrap_or("");
                if !is_meta_or_non_physical(name, kind) && !excluded.is_match(name) {
                    map.insert(name.to_string(), node.clone());
                }
            }
        }
        map
    };
    let (before, after) = (read(old), read(new));
    crate::models::SubscriptionChange {
        added: after.keys().filter(|k| !before.contains_key(*k)).count(),
        removed: before.keys().filter(|k| !after.contains_key(*k)).count(),
        changed: after.iter().filter(|(k, v)| before.get(*k).is_some_and(|prev| prev != *v)).count(),
        total: after.len(),
        revision: uuid::Uuid::new_v4().simple().to_string(),
    }
}

/// Counts non-info proxy nodes in a cached subscription YAML file.
pub fn count_yaml_proxies(yaml_content: &str) -> usize {
    if yaml_content.trim().is_empty() {
        return 0;
    }
    let Ok(Value::Mapping(map)) = serde_yaml::from_str::<Value>(yaml_content) else {
        return 0;
    };
    let Some(Value::Sequence(proxies)) = map.get(&Value::String("proxies".into())) else {
        return 0;
    };
    let info_re = Regex::new(
        "(?i)traffic|expire|到期|剩余|剩余流量|已用流量|总流量|流量剩余|流量重置|流量[:：]|官网|重置|过期|套餐|更新订阅|订阅地址|电报群|交流群|通知群|官方群|群组|通知|维护|失联|网址|邀请",
    )
    .ok();
    proxies
        .iter()
        .filter(|p| {
            let name = p
                .as_mapping()
                .and_then(|m| m.get(&Value::String("name".into())))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if name.is_empty() {
                return false;
            }
            !info_re.as_ref().map(|re| re.is_match(name)).unwrap_or(false)
        })
        .count()
}

fn is_meta_or_non_physical(name: &str, node_type: &str) -> bool {
    let upper_name = name.trim().to_ascii_uppercase();
    if matches!(
        upper_name.as_str(),
        "" | "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE" | "GLOBAL"
    ) {
        return true;
    }
    let lower_type = node_type.trim().to_ascii_lowercase();
    matches!(
        lower_type.as_str(),
        "selector"
            | "select"
            | "urltest"
            | "url-test"
            | "fallback"
            | "loadbalance"
            | "load-balance"
            | "relay"
            | "direct"
            | "reject"
            | "rejectdrop"
            | "pass"
            | "compatible"
    )
}

fn strip_bracket_prefix(name: &str) -> Option<&str> {
    let rest = name.strip_prefix('[')?;
    let end = rest.find(']')?;
    let tail = rest[end + 1..].trim_start();
    if tail.is_empty() {
        None
    } else {
        Some(tail)
    }
}

/// Resolves a user-selected `update_proxy` (either a proxy group name or a single physical node name)
/// into an ordered list of physical node names to try sequentially until subscription fetch succeeds.
///
/// - If `target` matches a proxy group: recursively expands any nested sub-groups (cycle-safe),
///   puts the group's currently active/resolved physical node first, followed by alive nodes sorted
///   by latency ascending, then untested nodes, then timed-out nodes.
/// - If `target` matches a single physical node (exact or bracket-prefix-resilient): returns that
///   single node.
pub fn resolve_subscription_proxy_candidates(
    overview: &ProxiesOverview,
    target: &str,
) -> Result<Vec<String>, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("未指定更新代理节点或分组".to_string());
    }

    let group_map: HashMap<&str, &crate::models::ProxyGroupItem> = overview
        .groups
        .iter()
        .map(|g| (g.name.as_str(), g))
        .collect();

    if let Some(root_group) = group_map.get(trimmed) {
        let info_re = Regex::new(
            "(?i)traffic|expire|到期|剩余|剩余流量|已用流量|总流量|流量剩余|流量重置|流量[:：]|官网|重置|过期|套餐|更新订阅|订阅地址|电报群|交流群|通知群|官方群|群组|通知|维护|失联|网址|邀请",
        )
        .ok();
        let is_info_node = |n: &str| info_re.as_ref().map(|re| re.is_match(n)).unwrap_or(false);

        let mut seen_nodes: HashSet<String> = HashSet::new();
        let mut collected: Vec<ProxyNodeItem> = Vec::new();

        // First pass: collect direct physical nodes in `root_group`.
        // This prevents region-filtered select groups (e.g. `AI 服务` which also lists sibling
        // `Auto 自动测速` / `自动容灾`) from leaking excluded-region nodes during group polling.
        for node in &root_group.nodes {
            let nname = node.name.trim();
            if nname.is_empty()
                || group_map.contains_key(nname)
                || is_meta_or_non_physical(nname, &node.node_type)
                || is_info_node(nname)
            {
                continue;
            }
            if seen_nodes.insert(nname.to_string()) {
                collected.push(node.clone());
            }
        }

        // Second pass: ONLY if the group contains no direct physical nodes (e.g. meta failover
        // groups like `自动容灾` wrapping `主力自动` / `备用自动`), recursively BFS-expand child groups.
        if collected.is_empty() {
            let mut visited_groups: HashSet<String> = HashSet::new();
            let mut queue: std::collections::VecDeque<&str> = std::collections::VecDeque::new();
            queue.push_back(root_group.name.as_str());

            while let Some(gname) = queue.pop_front() {
                if !visited_groups.insert(gname.to_string()) {
                    continue;
                }
                let Some(grp) = group_map.get(gname) else {
                    continue;
                };
                for node in &grp.nodes {
                    let nname = node.name.trim();
                    if nname.is_empty() {
                        continue;
                    }
                    if group_map.contains_key(nname) {
                        if !visited_groups.contains(nname) {
                            queue.push_back(nname);
                        }
                        continue;
                    }
                    if is_meta_or_non_physical(nname, &node.node_type) || is_info_node(nname) {
                        continue;
                    }
                    if seen_nodes.insert(nname.to_string()) {
                        collected.push(node.clone());
                    }
                }
            }
        }

        if collected.is_empty() {
            return Err(format!("策略分组「{}」中没有可用于拉取订阅的物理节点", trimmed));
        }

        let preferred_now = root_group
            .resolved_now
            .as_deref()
            .or(root_group.now.as_deref())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());

        // Sort: currently active node first -> alive by ascending delay -> untested -> unhealthy
        collected.sort_by(|a, b| {
            let a_pref = preferred_now == Some(a.name.trim());
            let b_pref = preferred_now == Some(b.name.trim());
            if a_pref != b_pref {
                return b_pref.cmp(&a_pref);
            }
            let rank = |n: &ProxyNodeItem| -> (u8, u64) {
                match n.delay {
                    Some(d) if d > 0 && n.alive => (0, d),
                    _ if n.alive => (1, u64::MAX),
                    _ => (2, u64::MAX),
                }
            };
            rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
        });

        return Ok(collected.into_iter().map(|n| n.name).collect());
    }

    // Single physical node lookup across `all_nodes` then group members
    let mut all_physical: Vec<&ProxyNodeItem> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for n in &overview.all_nodes {
        if !is_meta_or_non_physical(&n.name, &n.node_type) && seen.insert(n.name.as_str()) {
            all_physical.push(n);
        }
    }
    for g in &overview.groups {
        for n in &g.nodes {
            if !is_meta_or_non_physical(&n.name, &n.node_type) && seen.insert(n.name.as_str()) {
                all_physical.push(n);
            }
        }
    }

    // Exact match
    if let Some(found) = all_physical.iter().find(|n| n.name.trim() == trimmed) {
        return Ok(vec![found.name.clone()]);
    }

    // Prefix-shift resilient match (e.g. "[Sub] Node" <-> "Node")
    let target_bare = strip_bracket_prefix(trimmed).unwrap_or(trimmed);
    if let Some(found) = all_physical.iter().find(|n| {
        let nb = strip_bracket_prefix(n.name.trim()).unwrap_or(n.name.trim());
        nb == target_bare
    }) {
        return Ok(vec![found.name.clone()]);
    }

    Err(format!(
        "未在当前代理列表中找到指定的代理组或节点「{}」",
        trimmed
    ))
}

/// Performs a single HTTP fetch attempt for a remote subscription URL, optionally routed
/// through a local HTTP proxy port (such as Mihomo's mixed port or isolated `__mio_probe_in` port).
pub async fn fetch_remote_subscription_via_port(
    url: &str,
    proxy_port: Option<u16>,
    connect_timeout_secs: u64,
    total_timeout_secs: u64,
) -> Option<RemoteSubscriptionMeta> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(connect_timeout_secs))
        .timeout(std::time::Duration::from_secs(total_timeout_secs))
        .user_agent("clash.meta");
    if let Some(p) = proxy_port {
        if let Ok(px) = reqwest::Proxy::all(format!("http://127.0.0.1:{}", p)) {
            builder = builder.proxy(px);
        }
    } else {
        builder = builder.no_proxy();
    }
    let client = builder.build().ok()?;
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let mut detected_name: Option<String> = None;

    // 1. Clash/Mihomo standard profile-title header (plain or base64:...)
    if let Some(pt) = resp
        .headers()
        .get("profile-title")
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = pt.trim();
        let parsed = if trimmed.len() > 7 && trimmed[..7].eq_ignore_ascii_case("base64:") {
            decode_base64_str(&trimmed[7..])
        } else {
            Some(trimmed.to_string())
        };
        if let Some(n) = parsed.filter(|s| !s.trim().is_empty()) {
            detected_name = Some(n.trim().to_string());
        }
    }

    // 2. Content-Disposition filename*=UTF-8''... / filename="..."
    if detected_name.is_none() {
        if let Some(cd) = resp
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
        {
            detected_name = parse_filename_from_content_disposition(cd);
        }
    }

    // 3. Standard Subscription-Userinfo traffic quota & expiry header
    let header_traffic = resp
        .headers()
        .get("subscription-userinfo")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_subscription_userinfo_header);

    // Require a YAML mapping containing Clash/Mihomo keys so plain-text HTTP 200 error pages
    // (e.g. "Invalid token" or HTML pages) never overwrite a valid cached provider YAML.
    let body = resp.text().await.ok().filter(|t| {
        if t.trim().is_empty() {
            return false;
        }
        match serde_yaml::from_str::<serde_yaml::Value>(t) {
            Ok(serde_yaml::Value::Mapping(map)) => {
                map.contains_key(&serde_yaml::Value::String("proxies".into()))
                    || map.contains_key(&serde_yaml::Value::String("proxy-providers".into()))
                    || map.contains_key(&serde_yaml::Value::String("proxy-groups".into()))
            }
            _ => false,
        }
    });

    let traffic_info = header_traffic
        .or_else(|| body.as_deref().and_then(extract_traffic_info_from_yaml));

    Some(RemoteSubscriptionMeta {
        name: detected_name,
        body,
        traffic_info,
    })
}

pub async fn fetch_remote_subscription_meta(
    url: &str,
    local_proxy_port: Option<u16>,
) -> RemoteSubscriptionMeta {
    // Try direct first (most subscription endpoints work directly); fallback via local proxy if running
    let direct_res = fetch_remote_subscription_via_port(url, None, 5, 12).await;
    if let Some(ref res) = direct_res {
        if res.body.is_some() {
            return res.clone();
        }
    }
    if let Some(port) = local_proxy_port {
        if let Some(res) = fetch_remote_subscription_via_port(url, Some(port), 5, 12).await {
            if res.body.is_some() {
                return res;
            }
            return direct_res.unwrap_or(res);
        }
    }
    direct_res.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subscription_userinfo_header_variants() {
        let h = "upload=1073741824; download=2147483648; total=107374182400; expire=1798502400";
        let info = parse_subscription_userinfo_header(h).unwrap();
        assert_eq!(info.upload, 1073741824);
        assert_eq!(info.download, 2147483648);
        assert_eq!(info.total, 107374182400);
        assert_eq!(info.expire, 1798502400);
        assert_eq!(info.source.as_deref(), Some("header"));

        let no_expire = "Upload=0; Download=536870912; Total=53687091200";
        let info2 = parse_subscription_userinfo_header(no_expire).unwrap();
        assert_eq!(info2.total, 53687091200);
        assert_eq!(info2.expire, 0);
    }

    #[test]
    fn subscription_change_counts_do_not_store_node_details() {
        let old = "proxies: [{name: A, type: http, password: OLD},{name: B, type: ss},{name: C, type: http}]";
        let new = "proxies: [{type: http, name: C},{name: A, type: http, password: NEW},{name: D, type: ss},{name: COMPATIBLE, type: compatible}]";
        let delta = changes(old,new);
        assert_eq!((delta.added,delta.removed,delta.changed,delta.total),(1,1,1,3));
        assert!(!serde_json::to_string(&delta).unwrap().contains("password"));
    }

    #[test]
    fn extracts_traffic_and_expiry_from_yaml_info_nodes_and_ignores_rate_tags() {
        let yaml = r#"proxies:
  - name: "Traffic: 12.5 GB | 150 GB"
    type: ss
  - name: "Expire: 2026-12-29"
    type: ss
  - name: "🇭🇰 香港高倍01 3x流量 IEPL"
    type: ss
"#;
        let info = extract_traffic_info_from_yaml(yaml).unwrap();
        let gb = 1024u64 * 1024 * 1024;
        assert_eq!(info.total, 150 * gb);
        assert_eq!(info.download, (12.5 * gb as f64) as u64);
        assert!(info.expire > 1_790_000_000);
        assert_eq!(count_yaml_proxies(yaml), 1);

        let only_rate = r#"proxies:
  - name: "🇭🇰 香港高倍01 3x流量 IEPL"
    type: ss
"#;
        assert!(extract_traffic_info_from_yaml(only_rate).is_none());
        assert_eq!(count_yaml_proxies(only_rate), 1);

        let rem_only = r#"proxies:
  - name: "剩余流量：88.5GB每月重置"
    type: ss
  - name: "Remaining: 12d 5h 30m"
    type: ss
  - name: "套餐到期：2027-01-15"
    type: ss
"#;
        let info_rem = extract_traffic_info_from_yaml(rem_only).unwrap();
        assert_eq!(info_rem.total, 0);
        assert_eq!(info_rem.remaining_bytes, Some((88.5 * gb as f64) as u64));
        assert!(info_rem.expire > 1_798_000_000);

        // Split info nodes: total + used combined cleanly
        let split_nodes = r#"proxies:
  - name: "总流量：100 GB"
    type: ss
  - name: "已用流量：25.5 GB"
    type: ss
"#;
        let info_split = extract_traffic_info_from_yaml(split_nodes).unwrap();
        assert_eq!(info_split.total, 100 * gb);
        assert_eq!(info_split.download, (25.5 * gb as f64) as u64);

        // Reject time strings like "30m" as traffic
        let time_only = r#"proxies:
  - name: "Remaining: 12d 5h 30m"
    type: ss
"#;
        assert!(extract_traffic_info_from_yaml(time_only).is_none());
    }

    #[test]
    fn resolves_group_polling_candidates_with_priority_and_nested_expansion() {
        use crate::models::ProxyGroupItem;
        let mk = |name: &str, node_type: &str, delay: Option<u64>, alive: bool| ProxyNodeItem {
            cached_at: None,
            name: name.into(),
            node_type: node_type.into(),
            delay,
            alive,
            resolved_node: None,
            subscription_id: None,
            subscription_name: None,
        };
        let overview = ProxiesOverview {
            groups: vec![
                // Meta-only group (no direct physical nodes) -> BFS expands child group
                ProxyGroupItem {
                    name: "自动容灾".into(),
                    group_type: "Fallback".into(),
                    now: Some("Auto 自动测速".into()),
                    resolved_now: Some("[Sub] JP-01".into()),
                    nodes: vec![
                        mk("Auto 自动测速", "URLTest", None, true),
                        mk("DIRECT", "Direct", None, true),
                    ],
                },
                // Region-filtered select group with direct nodes + sibling Auto group -> must NOT leak HK from Auto!
                ProxyGroupItem {
                    name: "AI 服务".into(),
                    group_type: "Selector".into(),
                    now: Some("[Sub] US-02".into()),
                    resolved_now: Some("[Sub] US-02".into()),
                    nodes: vec![
                        mk("Auto 自动测速", "URLTest", None, true),
                        mk("DIRECT", "Direct", None, true),
                        mk("[Sub] US-02", "Vless", Some(180), true),
                        mk("[Sub] JP-01", "Vless", Some(90), true),
                        mk("剩余流量：120 GB", "Shadowsocks", None, true),
                    ],
                },
                ProxyGroupItem {
                    name: "Auto 自动测速".into(),
                    group_type: "URLTest".into(),
                    now: Some("[Sub] JP-01".into()),
                    resolved_now: Some("[Sub] JP-01".into()),
                    nodes: vec![
                        mk("[Sub] US-02", "Vless", Some(180), true),
                        mk("[Sub] SG-01", "Vless", Some(55), true),
                        mk("[Sub] JP-01", "Vless", Some(90), true),
                        mk("[Sub] Untested", "Vless", None, true),
                        mk("[Sub] Dead-01", "Shadowsocks", None, false),
                        mk("[Sub] HK-01", "Vless", Some(30), true),
                        mk("套餐到期：2027-01-01", "Shadowsocks", None, true),
                    ],
                },
            ],
            all_nodes: vec![mk("[Sub] SG-01", "Vless", Some(55), true)],
            total_nodes: 6,
            providers: HashMap::new(),
            subscription_infos: HashMap::new(),
        };

        // Meta-only group BFS-expands child group, skips info nodes, prioritizes resolved_now -> delay -> untested -> unhealthy
        let cands = resolve_subscription_proxy_candidates(&overview, "自动容灾").unwrap();
        assert_eq!(
            cands,
            vec![
                "[Sub] JP-01",    // resolved_now first
                "[Sub] HK-01",    // lowest delay alive
                "[Sub] SG-01",    // next lowest delay alive
                "[Sub] US-02",    // higher delay alive
                "[Sub] Untested", // untested
                "[Sub] Dead-01",  // unhealthy last
            ]
        );

        // Filtered group with direct physical nodes polls ONLY its own direct physical nodes (no HK leak, no info node)
        let ai_cands = resolve_subscription_proxy_candidates(&overview, "AI 服务").unwrap();
        assert_eq!(ai_cands, vec!["[Sub] US-02", "[Sub] JP-01"]);

        // Single node match works with both exact name and prefix-stripped name
        assert_eq!(
            resolve_subscription_proxy_candidates(&overview, "[Sub] SG-01").unwrap(),
            vec!["[Sub] SG-01"]
        );
        assert_eq!(
            resolve_subscription_proxy_candidates(&overview, "SG-01").unwrap(),
            vec!["[Sub] SG-01"]
        );
        assert!(resolve_subscription_proxy_candidates(&overview, "不存在的节点").is_err());
    }
}
