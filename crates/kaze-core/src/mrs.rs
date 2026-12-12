use crate::config_gen::{self, BuiltinRuleSetSpec};
use crate::models::{self, AppConfig, RuleSetEntriesPage, RuleSetGlobalMatch};
use crate::store;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Local};
use ruzstd::StreamingDecoder;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{Cursor, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

const MAX_DECOMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CACHED_RULESETS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    from_runtime: bool,
    mtime_secs: i64,
    mtime_nanos: u32,
    byte_len: u64,
}

#[derive(Debug)]
struct DecodedRuleSet {
    name: String,
    behavior: String, // "domain" | "ipcidr"
    entries: Vec<String>,
    source: String, // "runtime" | "embedded"
    updated_at: Option<String>,
    stamp: FileStamp,
}

struct LruCache {
    order: VecDeque<String>,
    items: HashMap<String, Arc<DecodedRuleSet>>,
}

impl LruCache {
    fn new() -> Self {
        Self {
            order: VecDeque::new(),
            items: HashMap::new(),
        }
    }

    fn get(&mut self, name: &str, stamp: &FileStamp) -> Option<Arc<DecodedRuleSet>> {
        let hit = self
            .items
            .get(name)
            .filter(|entry| &entry.stamp == stamp)
            .cloned()?;
        self.touch(name);
        Some(hit)
    }

    fn peek(&self, name: &str, stamp: &FileStamp) -> Option<Arc<DecodedRuleSet>> {
        self.items
            .get(name)
            .filter(|entry| &entry.stamp == stamp)
            .cloned()
    }

    fn insert(&mut self, name: String, value: Arc<DecodedRuleSet>) {
        self.items.insert(name.clone(), value);
        self.touch(&name);
        while self.order.len() > MAX_CACHED_RULESETS {
            if let Some(evicted) = self.order.pop_front() {
                self.items.remove(&evicted);
            }
        }
    }

    fn touch(&mut self, name: &str) {
        if let Some(pos) = self.order.iter().position(|n| n == name) {
            self.order.remove(pos);
        }
        self.order.push_back(name.to_string());
    }

    fn remove(&mut self, name: &str) {
        self.items.remove(name);
        if let Some(pos) = self.order.iter().position(|n| n == name) {
            self.order.remove(pos);
        }
    }

    fn clear(&mut self) {
        self.items.clear();
        self.order.clear();
    }
}

fn cache() -> &'static Mutex<LruCache> {
    static CACHE: OnceLock<Mutex<LruCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(LruCache::new()))
}

pub fn invalidate_cache(name: &str) {
    if let Ok(mut guard) = cache().lock() {
        guard.remove(name);
    }
}

pub fn invalidate_all_cache() {
    if let Ok(mut guard) = cache().lock() {
        guard.clear();
    }
}

fn runtime_ruleset_path(name: &str) -> PathBuf {
    store::runtime_dir()
        .join("ruleset")
        .join(format!("{}.mrs", name))
}

fn inspect_ruleset_source(spec: &BuiltinRuleSetSpec) -> (FileStamp, Option<PathBuf>, Option<String>) {
    let runtime_path = runtime_ruleset_path(spec.name);
    if let Ok(meta) = fs::metadata(&runtime_path) {
        if meta.is_file() && meta.len() > 0 {
            let (secs, nanos, updated_at) = match meta.modified() {
                Ok(mtime) => {
                    let dur = mtime.duration_since(UNIX_EPOCH).unwrap_or_default();
                    let dt: DateTime<Local> = DateTime::from(mtime);
                    (
                        dur.as_secs() as i64,
                        dur.subsec_nanos(),
                        Some(dt.format("%Y-%m-%d %H:%M").to_string()),
                    )
                }
                Err(_) => (0, 0, None),
            };
            return (
                FileStamp {
                    from_runtime: true,
                    mtime_secs: secs,
                    mtime_nanos: nanos,
                    byte_len: meta.len(),
                },
                Some(runtime_path),
                updated_at,
            );
        }
    }
    (
        FileStamp {
            from_runtime: false,
            mtime_secs: 0,
            mtime_nanos: 0,
            byte_len: spec.embedded.len() as u64,
        },
        None,
        None,
    )
}

/// Fast, near-zero-memory header peek that reads only the first 13 decompressed bytes
/// (`MRS\x01` + behavior + count) without decoding the full trie or IP range table.
pub fn peek_ruleset_header(spec: &BuiltinRuleSetSpec) -> (usize, Option<String>) {
    let (_stamp, runtime_path, updated_at) = inspect_ruleset_source(spec);
    let count = if let Some(path) = runtime_path {
        fs::File::open(path)
            .ok()
            .and_then(|f| read_header_count(f).ok())
            .or_else(|| read_header_count(Cursor::new(spec.embedded)).ok())
            .unwrap_or(0)
    } else {
        read_header_count(Cursor::new(spec.embedded)).unwrap_or(0)
    };
    (count, updated_at)
}

fn read_header_count<R: Read>(reader: R) -> Result<usize> {
    let mut decoder = StreamingDecoder::new(reader).context("invalid zstd stream")?;
    let mut hdr = [0u8; 13];
    decoder
        .read_exact(&mut hdr)
        .context("failed to read mrs header")?;
    if &hdr[0..4] != b"MRS\x01" {
        bail!("invalid MRS magic header");
    }
    let count = i64::from_be_bytes(hdr[5..13].try_into().unwrap());
    let count = usize::try_from(count).map_err(|_| anyhow!("invalid MRS entry count"))?;
    Ok(count)
}

fn decode_spec(spec: &BuiltinRuleSetSpec) -> Result<DecodedRuleSet> {
    let (stamp, runtime_path, updated_at) = inspect_ruleset_source(spec);
    if let Some(path) = runtime_path {
        if let Ok(data) = fs::read(&path) {
            if !data.is_empty() {
                if let Ok((behavior, entries)) = decode_mrs_bytes(&data) {
                    return Ok(DecodedRuleSet {
                        name: spec.name.to_string(),
                        behavior,
                        entries,
                        source: "runtime".to_string(),
                        updated_at,
                        stamp,
                    });
                }
            }
        }
    }

    let (behavior, entries) = decode_mrs_bytes(spec.embedded)
        .with_context(|| format!("failed to decode embedded ruleset '{}'", spec.name))?;

    Ok(DecodedRuleSet {
        name: spec.name.to_string(),
        behavior,
        entries,
        source: "embedded".to_string(),
        updated_at: None,
        stamp: FileStamp {
            from_runtime: false,
            mtime_secs: 0,
            mtime_nanos: 0,
            byte_len: spec.embedded.len() as u64,
        },
    })
}

fn load_ruleset_cached(name: &str) -> Result<Arc<DecodedRuleSet>> {
    let spec = config_gen::builtin_ruleset_spec(name)
        .ok_or_else(|| anyhow!("未知的内置规则集: {}", name))?;
    let (stamp, _, _) = inspect_ruleset_source(spec);

    if let Ok(mut guard) = cache().lock() {
        if let Some(hit) = guard.get(name, &stamp) {
            return Ok(hit);
        }
    }

    let decoded = Arc::new(decode_spec(spec)?);
    if let Ok(mut guard) = cache().lock() {
        guard.insert(name.to_string(), decoded.clone());
    }
    Ok(decoded)
}

fn read_u64_be(data: &[u8], pos: &mut usize) -> Result<u64> {
    if *pos + 8 > data.len() {
        bail!("unexpected EOF reading u64");
    }
    let val = u64::from_be_bytes(data[*pos..*pos + 8].try_into().unwrap());
    *pos += 8;
    Ok(val)
}

fn read_u128_be(data: &[u8], pos: &mut usize) -> Result<u128> {
    if *pos + 16 > data.len() {
        bail!("unexpected EOF reading u128");
    }
    let val = u128::from_be_bytes(data[*pos..*pos + 16].try_into().unwrap());
    *pos += 16;
    Ok(val)
}

pub fn decode_mrs_bytes(compressed: &[u8]) -> Result<(String, Vec<String>)> {
    let decoder = StreamingDecoder::new(Cursor::new(compressed))
        .context("failed to initialize zstd decoder")?;
    let mut data = Vec::new();
    decoder
        .take(MAX_DECOMPRESSED_BYTES + 1)
        .read_to_end(&mut data)
        .context("failed to decompress zstd MRS payload")?;

    if data.len() as u64 > MAX_DECOMPRESSED_BYTES {
        bail!(
            "MRS ruleset exceeds maximum decompressed size ({} MiB)",
            MAX_DECOMPRESSED_BYTES / (1024 * 1024)
        );
    }

    if data.len() < 22 || &data[0..4] != b"MRS\x01" {
        bail!("invalid MRS magic header");
    }

    let behavior_byte = data[4];
    let _declared_count = i64::from_be_bytes(data[5..13].try_into().unwrap());
    let extra_len = i64::from_be_bytes(data[13..21].try_into().unwrap());
    if extra_len < 0 {
        bail!("invalid negative extra header length");
    }
    let mut pos = 21usize
        .checked_add(extra_len as usize)
        .ok_or_else(|| anyhow!("header length overflow"))?;
    if pos >= data.len() {
        bail!("MRS header exceeds payload length");
    }

    let version = data[pos];
    pos += 1;
    if version != 1 {
        bail!("unsupported MRS payload version: {}", version);
    }

    match behavior_byte {
        0 => {
            let entries = decode_domain_trie(&data, &mut pos)?;
            Ok(("domain".to_string(), entries))
        }
        1 => {
            let entries = decode_ipcidr_ranges(&data, &mut pos)?;
            Ok(("ipcidr".to_string(), entries))
        }
        other => bail!("unsupported MRS behavior byte: {}", other),
    }
}

fn decode_domain_trie(data: &[u8], pos: &mut usize) -> Result<Vec<String>> {
    let leaves_len = usize::try_from(read_u64_be(data, pos)?)
        .map_err(|_| anyhow!("leaves_len exceeds platform usize"))?;
    let leaves_bytes = leaves_len
        .checked_mul(8)
        .ok_or_else(|| anyhow!("leaves_len overflow"))?;
    if leaves_bytes > data.len().saturating_sub(*pos) {
        bail!("truncated leaves bitmap");
    }
    let mut leaves = Vec::with_capacity(leaves_len);
    for _ in 0..leaves_len {
        leaves.push(read_u64_be(data, pos)?);
    }

    let lb_len = usize::try_from(read_u64_be(data, pos)?)
        .map_err(|_| anyhow!("label_bitmap len exceeds platform usize"))?;
    let lb_bytes = lb_len
        .checked_mul(8)
        .ok_or_else(|| anyhow!("label_bitmap len overflow"))?;
    if lb_bytes > data.len().saturating_sub(*pos) {
        bail!("truncated label_bitmap");
    }
    let mut label_bitmap = Vec::with_capacity(lb_len);
    for _ in 0..lb_len {
        label_bitmap.push(read_u64_be(data, pos)?);
    }

    let labels_len = usize::try_from(read_u64_be(data, pos)?)
        .map_err(|_| anyhow!("labels_len exceeds platform usize"))?;
    if labels_len > data.len().saturating_sub(*pos) {
        bail!("truncated labels array");
    }
    let labels = &data[*pos..*pos + labels_len];
    *pos += labels_len;

    let num_nodes = labels_len + 1;
    let mut node_edge_start = vec![0u32; num_nodes + 1];
    let total_bits = lb_len.saturating_mul(64);
    let mut bm_pos = 0usize;
    let mut edge_idx = 0usize;

    for nid in 0..num_nodes {
        node_edge_start[nid] = edge_idx as u32;
        while bm_pos < total_bits {
            let bit = (label_bitmap[bm_pos >> 6] >> (bm_pos & 63)) & 1;
            bm_pos += 1;
            if bit == 0 {
                if edge_idx >= labels_len {
                    bail!("corrupt LOUDS label_bitmap: edge index out of bounds");
                }
                edge_idx += 1;
            } else {
                break;
            }
        }
    }
    node_edge_start[num_nodes] = edge_idx as u32;

    // Iterative DFS over LOUDS trie
    let mut raw_entries: Vec<String> = Vec::new();
    let mut path: Vec<u8> = Vec::with_capacity(128);
    // Stack frame: (node_id, next_edge_index)
    let mut stack: Vec<(usize, usize)> = Vec::with_capacity(64);
    stack.push((0, node_edge_start[0] as usize));

    while let Some((nid, cur_edge)) = stack.last_mut() {
        let end_edge = node_edge_start[*nid + 1] as usize;
        if *cur_edge < end_edge {
            let e = *cur_edge;
            *cur_edge += 1;
            let child_id = e + 1;
            path.push(labels[e]);

            let word_idx = child_id >> 6;
            if word_idx < leaves.len() && ((leaves[word_idx] >> (child_id & 63)) & 1) == 1 {
                let mut rev = path.clone();
                rev.reverse();
                if let Ok(domain) = String::from_utf8(rev) {
                    if !domain.is_empty() {
                        raw_entries.push(domain);
                    }
                }
            }

            if child_id < num_nodes {
                stack.push((child_id, node_edge_start[child_id] as usize));
            }
        } else {
            stack.pop();
            if !stack.is_empty() {
                path.pop();
            }
        }
    }

    // Deduplicate Mihomo's `+.foo.com` + bare `foo.com` dual-leaf representation
    let keep: Vec<bool> = {
        let mut wildcard_bases: HashSet<&str> = HashSet::new();
        for s in &raw_entries {
            if let Some(base) = s.strip_prefix("+.") {
                wildcard_bases.insert(base);
            }
        }
        raw_entries
            .iter()
            .map(|s| s.starts_with("+.") || !wildcard_bases.contains(s.as_str()))
            .collect()
    };

    let entries: Vec<String> = raw_entries
        .into_iter()
        .zip(keep)
        .filter_map(|(s, k)| if k { Some(s) } else { None })
        .collect();

    Ok(entries)
}

fn decode_ipcidr_ranges(data: &[u8], pos: &mut usize) -> Result<Vec<String>> {
    let n_ranges = usize::try_from(read_u64_be(data, pos)?)
        .map_err(|_| anyhow!("ipcidr range count exceeds platform usize"))?;
    let needed = n_ranges
        .checked_mul(32)
        .ok_or_else(|| anyhow!("ipcidr range count overflow"))?;
    if needed > data.len().saturating_sub(*pos) {
        bail!("truncated ipcidr range table");
    }

    let mut out = Vec::with_capacity(n_ranges);
    for _ in 0..n_ranges {
        let from = read_u128_be(data, pos)?;
        let to = read_u128_be(data, pos)?;
        if from > to {
            continue;
        }
        if (from >> 32) == 0xffff && (to >> 32) == 0xffff {
            decompose_ipv4_range(from as u32, to as u32, &mut out);
        } else {
            decompose_ipv6_range(from, to, &mut out);
        }
    }
    Ok(out)
}

fn decompose_ipv4_range(start: u32, end: u32, out: &mut Vec<String>) {
    let mut cur = start;
    loop {
        let trailing = cur.trailing_zeros();
        let remaining = end - cur;
        let mut shift = trailing.min(32);
        while shift > 0 {
            let block_minus_1 = if shift == 32 {
                u32::MAX
            } else {
                (1u32 << shift) - 1
            };
            if block_minus_1 <= remaining {
                break;
            }
            shift -= 1;
        }
        let prefix = 32 - shift;
        out.push(format!("{}/{}", Ipv4Addr::from(cur), prefix));
        let block_minus_1 = if shift == 32 {
            u32::MAX
        } else {
            (1u32 << shift) - 1
        };
        if cur.checked_add(block_minus_1).map(|v| v == end).unwrap_or(true) {
            break;
        }
        cur = cur.wrapping_add(block_minus_1).wrapping_add(1);
    }
}

fn decompose_ipv6_range(start: u128, end: u128, out: &mut Vec<String>) {
    let mut cur = start;
    loop {
        let trailing = cur.trailing_zeros();
        let remaining = end - cur;
        let mut shift = trailing.min(128);
        while shift > 0 {
            let block_minus_1 = if shift == 128 {
                u128::MAX
            } else {
                (1u128 << shift) - 1
            };
            if block_minus_1 <= remaining {
                break;
            }
            shift -= 1;
        }
        let prefix = 128 - shift;
        out.push(format!("{}/{}", Ipv6Addr::from(cur), prefix));
        let block_minus_1 = if shift == 128 {
            u128::MAX
        } else {
            (1u128 << shift) - 1
        };
        if cur.checked_add(block_minus_1).map(|v| v == end).unwrap_or(true) {
            break;
        }
        cur = cur.wrapping_add(block_minus_1).wrapping_add(1);
    }
}

fn normalize_query(raw: &str) -> String {
    let mut q = raw.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://", "wss://", "ws://"] {
        if let Some(rest) = q.strip_prefix(scheme) {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
            let host_port = authority.rsplit('@').next().unwrap_or(authority);
            q = host_port.to_string();
            break;
        }
    }

    // Always unwrap bracketed IPv6 literals `[addr]` or `[addr]:port`
    if let Some(inner) = q.strip_prefix('[') {
        if let Some((addr, _)) = inner.split_once(']') {
            q = addr.to_string();
        }
    } else if q.parse::<IpAddr>().is_err() && models::normalize_ip_cidr(&q).is_none() {
        // Strip `:port` on bare `host:port` (single colon, host contains `.`, valid u16 port)
        // while keeping partial IPv6 fragments like `2408:8000` untouched
        if let Some((host, port)) = q.split_once(':') {
            if !port.contains(':') && host.contains('.') && port.parse::<u16>().is_ok() {
                q = host.to_string();
            }
        }
    }

    // Trim trailing DNS root dot on domain queries
    if q.ends_with('.') && q.len() > 1 && !q.contains('/') {
        q.pop();
    }
    q
}

#[derive(Debug, Clone, Copy)]
enum ParsedCidr {
    V4(u32, u8),
    V6(u128, u8),
}

fn parse_cidr_or_ip(raw: &str) -> Option<ParsedCidr> {
    if let Some((ip_part, prefix_part)) = raw.split_once('/') {
        let addr: IpAddr = ip_part.trim().parse().ok()?;
        let prefix: u8 = prefix_part.trim().parse().ok()?;
        match addr {
            IpAddr::V4(v4) if prefix <= 32 => {
                let mask = if prefix == 0 { 0 } else { !0u32 << (32 - prefix) };
                Some(ParsedCidr::V4(u32::from(v4) & mask, prefix))
            }
            IpAddr::V6(v6) if prefix <= 128 => {
                let mask = if prefix == 0 { 0 } else { !0u128 << (128 - prefix) };
                Some(ParsedCidr::V6(u128::from(v6) & mask, prefix))
            }
            _ => None,
        }
    } else {
        match raw.trim().parse::<IpAddr>().ok()? {
            IpAddr::V4(v4) => Some(ParsedCidr::V4(u32::from(v4), 32)),
            IpAddr::V6(v6) => Some(ParsedCidr::V6(u128::from(v6), 128)),
        }
    }
}

fn cidr_contains(outer: ParsedCidr, inner: ParsedCidr) -> bool {
    match (outer, inner) {
        (ParsedCidr::V4(o_net, o_p), ParsedCidr::V4(i_net, i_p)) => {
            if o_p > i_p {
                return false;
            }
            let mask = if o_p == 0 { 0 } else { !0u32 << (32 - o_p) };
            (i_net & mask) == o_net
        }
        (ParsedCidr::V6(o_net, o_p), ParsedCidr::V6(i_net, i_p)) => {
            if o_p > i_p {
                return false;
            }
            let mask = if o_p == 0 { 0 } else { !0u128 << (128 - o_p) };
            (i_net & mask) == o_net
        }
        _ => false,
    }
}

fn cidr_equal(a: ParsedCidr, b: ParsedCidr) -> bool {
    match (a, b) {
        (ParsedCidr::V4(an, ap), ParsedCidr::V4(bn, bp)) => an == bn && ap == bp,
        (ParsedCidr::V6(an, ap), ParsedCidr::V6(bn, bp)) => an == bn && ap == bp,
        _ => false,
    }
}

fn score_domain_entry(entry: &str, q_raw: &str, q_clean: &str, q_dot_suffix: &str) -> Option<u8> {
    let e_cow;
    let e: &str = if entry.bytes().any(|b| b.is_ascii_uppercase()) {
        e_cow = entry.to_ascii_lowercase();
        &e_cow
    } else {
        entry
    };
    let bare = e
        .strip_prefix("+.")
        .or_else(|| e.strip_prefix('.'))
        .unwrap_or(e);

    if e == q_raw || bare == q_clean {
        return Some(0); // Exact domain or exact wildcard root match
    }
    if (e.starts_with("+.") || e.starts_with('.'))
        && q_clean.len() > bare.len()
        && q_clean.ends_with(bare)
        && q_clean.as_bytes()[q_clean.len() - bare.len() - 1] == b'.'
    {
        return Some(1); // Wildcard ruleset entry actively matches queried subdomain
    }
    if bare.ends_with(q_dot_suffix) {
        return Some(2); // Subdomain of queried domain
    }
    if bare.starts_with(q_clean) {
        return Some(3); // Prefix match
    }
    if e.contains(q_raw) || bare.contains(q_clean) {
        return Some(4); // General substring match
    }
    None
}

fn score_ipcidr_entry(entry: &str, q_raw: &str, q_cidr: Option<ParsedCidr>) -> Option<u8> {
    if entry.eq_ignore_ascii_case(q_raw) {
        return Some(0);
    }
    if let (Some(qc), Some(ec)) = (q_cidr, parse_cidr_or_ip(entry)) {
        if cidr_equal(ec, qc) {
            return Some(0);
        }
        if cidr_contains(ec, qc) {
            return Some(1); // Ruleset CIDR covers the queried IP or subnet
        }
        if cidr_contains(qc, ec) {
            return Some(2); // Queried broader subnet contains this ruleset CIDR
        }
    }
    if entry.len() >= q_raw.len() && entry[..q_raw.len()].eq_ignore_ascii_case(q_raw) {
        return Some(2);
    }
    if entry.to_ascii_lowercase().contains(q_raw) {
        return Some(3);
    }
    None
}

fn match_entries<'a>(
    entries: &'a [String],
    behavior: &str,
    q_norm: &str,
) -> Vec<(u8, usize)> {
    if q_norm.is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<(u8, usize)> = Vec::new();
    if behavior == "ipcidr" {
        let q_cidr = parse_cidr_or_ip(q_norm);
        for (idx, entry) in entries.iter().enumerate() {
            if let Some(rank) = score_ipcidr_entry(entry, q_norm, q_cidr) {
                matches.push((rank, idx));
            }
        }
    } else {
        let q_clean = q_norm
            .strip_prefix("+.")
            .or_else(|| q_norm.strip_prefix('.'))
            .unwrap_or(q_norm);
        if q_clean.is_empty() {
            return Vec::new();
        }
        let q_dot_suffix = format!(".{}", q_clean);
        for (idx, entry) in entries.iter().enumerate() {
            if let Some(rank) = score_domain_entry(entry, q_norm, q_clean, &q_dot_suffix) {
                matches.push((rank, idx));
            }
        }
    }
    matches.sort_unstable_by(|&(r1, i1), &(r2, i2)| {
        r1.cmp(&r2)
            .then_with(|| entries[i1].len().cmp(&entries[i2].len()))
            .then_with(|| i1.cmp(&i2))
    });
    matches
}

/// Paginated, relevance-ranked query over a single builtin `.mrs` ruleset.
pub fn query_ruleset_entries(
    name: &str,
    query: &str,
    offset: usize,
    limit: usize,
) -> Result<RuleSetEntriesPage> {
    let limit = limit.clamp(1, 200);
    let ds = load_ruleset_cached(name)?;
    let total_count = ds.entries.len();
    let q_norm = normalize_query(query);

    if q_norm.is_empty() {
        let start = offset.min(total_count);
        let end = start.saturating_add(limit).min(total_count);
        return Ok(RuleSetEntriesPage {
            name: ds.name.clone(),
            behavior: ds.behavior.clone(),
            total_count,
            matched_count: total_count,
            offset: start,
            limit,
            entries: ds.entries[start..end].to_vec(),
            source: ds.source.clone(),
            updated_at: ds.updated_at.clone(),
        });
    }

    let matches = match_entries(&ds.entries, &ds.behavior, &q_norm);
    let matched_count = matches.len();
    let start = offset.min(matched_count);
    let end = start.saturating_add(limit).min(matched_count);
    let page_entries = matches[start..end]
        .iter()
        .map(|&(_, idx)| ds.entries[idx].clone())
        .collect();

    Ok(RuleSetEntriesPage {
        name: ds.name.clone(),
        behavior: ds.behavior.clone(),
        total_count,
        matched_count,
        offset: start,
        limit,
        entries: page_entries,
        source: ds.source.clone(),
        updated_at: ds.updated_at.clone(),
    })
}

/// Cross-ruleset reverse lookup: finds which of the 25 builtin `.mrs` rulesets contain
/// a given domain or IP, alongside the currently bound strategy group from `cfg.rules`.
/// Reuses the bounded LRU cache when warm and drops uncached decodes immediately to keep
/// steady-state RAM bounded on OpenWrt routers.
pub fn search_all_rulesets(
    cfg: &AppConfig,
    query: &str,
    limit_per_set: usize,
) -> Result<Vec<RuleSetGlobalMatch>> {
    let q_norm = normalize_query(query);
    if q_norm.is_empty() {
        return Ok(Vec::new());
    }
    let sample_limit = limit_per_set.clamp(1, 10);

    // Map builtin RULE-SET payload -> (priority_index, action, enabled)
    let mut rule_bindings: HashMap<&str, (usize, String, bool)> = HashMap::new();
    for (idx, r) in cfg.rules.iter().enumerate() {
        if r.rule_type.eq_ignore_ascii_case("RULE-SET") {
            rule_bindings
                .entry(r.payload.as_str())
                .or_insert_with(|| (idx, r.action.clone(), r.enabled));
        }
    }

    let is_ip_or_cidr = q_norm.parse::<IpAddr>().is_ok()
        || models::normalize_ip_cidr(&q_norm).is_some();

    let mut ranked_results: Vec<(u8, usize, RuleSetGlobalMatch)> = Vec::new();

    for spec in config_gen::all_builtin_ruleset_specs() {
        if is_ip_or_cidr && spec.behavior != "ipcidr" {
            continue;
        }
        if !is_ip_or_cidr && spec.behavior == "ipcidr" {
            // Only scan IP sets for non-IP queries if query looks numeric/hex IP fragment
            let looks_like_ip_fragment = q_norm
                .chars()
                .all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':' | '/'))
                && (q_norm.contains('.') || q_norm.contains(':'));
            if !looks_like_ip_fragment {
                continue;
            }
        }

        let (stamp, _, _) = inspect_ruleset_source(spec);
        let cached_hit = cache()
            .lock()
            .ok()
            .and_then(|guard| guard.peek(spec.name, &stamp));

        let transient_holder;
        let ds: &DecodedRuleSet = match cached_hit.as_deref() {
            Some(hit) => hit,
            None => {
                transient_holder = match decode_spec(spec) {
                    Ok(d) => d,
                    Err(_) => continue,
                };
                &transient_holder
            }
        };

        let matches = match_entries(&ds.entries, &ds.behavior, &q_norm);
        if matches.is_empty() {
            continue;
        }
        let best_rank = matches[0].0;
        let sample_entries = matches
            .iter()
            .take(sample_limit)
            .map(|&(_, idx)| ds.entries[idx].clone())
            .collect();

        let (rule_order, action, enabled) = rule_bindings
            .get(spec.name)
            .map(|(ord, act, en)| (*ord, Some(act.clone()), *en))
            .unwrap_or((usize::MAX, None, false));

        ranked_results.push((
            best_rank,
            rule_order,
            RuleSetGlobalMatch {
                name: ds.name.clone(),
                behavior: ds.behavior.clone(),
                total_count: ds.entries.len(),
                matched_count: matches.len(),
                sample_entries,
                action,
                enabled,
            },
        ));
    }

    // Prioritize direct/wildcard rule hits (rank 0..=1) ordered by actual rule precedence,
    // followed by looser substring matches.
    ranked_results.sort_by(|(r1, o1, m1), (r2, o2, m2)| {
        let tier1 = if *r1 <= 1 { 0u8 } else { 1u8 };
        let tier2 = if *r2 <= 1 { 0u8 } else { 1u8 };
        tier1
            .cmp(&tier2)
            .then_with(|| o1.cmp(o2))
            .then_with(|| r1.cmp(r2))
            .then_with(|| m2.matched_count.cmp(&m1.matched_count))
    });

    Ok(ranked_results.into_iter().map(|(_, _, item)| item).collect())
}

/// Evaluates whether `target` (already normalized domain or IP) is genuinely matched
/// by a Mihomo `.mrs` ruleset (exact Mihomo domain / wildcard / CIDR semantics, never substring).
pub fn exact_match_in_ruleset(name: &str, target: &str, is_ip: bool) -> Option<String> {
    let spec = config_gen::builtin_ruleset_spec(name)?;
    if is_ip && spec.behavior != "ipcidr" {
        return None;
    }
    if !is_ip && spec.behavior != "domain" {
        return None;
    }
    let q = target.trim().to_ascii_lowercase();
    if q.is_empty() {
        return None;
    }

    let (stamp, _, _) = inspect_ruleset_source(spec);
    let cached_hit = cache()
        .lock()
        .ok()
        .and_then(|guard| guard.peek(spec.name, &stamp));

    let transient_holder;
    let ds: &DecodedRuleSet = match cached_hit.as_deref() {
        Some(hit) => hit,
        None => {
            transient_holder = decode_spec(spec).ok()?;
            &transient_holder
        }
    };

    if is_ip {
        let q_cidr = parse_cidr_or_ip(&q)?;
        for entry in &ds.entries {
            if let Some(ec) = parse_cidr_or_ip(entry) {
                if cidr_equal(ec, q_cidr) || cidr_contains(ec, q_cidr) {
                    return Some(entry.clone());
                }
            }
        }
        return None;
    }

    let plus_exact = format!("+.{}", q);
    let mut wildcard_hit: Option<String> = None;
    for entry in &ds.entries {
        let e_cow;
        let e: &str = if entry.bytes().any(|b| b.is_ascii_uppercase()) {
            e_cow = entry.to_ascii_lowercase();
            &e_cow
        } else {
            entry
        };
        if e == q || e == plus_exact {
            return Some(entry.clone());
        }
        if wildcard_hit.is_none() {
            if let Some(bare) = e.strip_prefix("+.").or_else(|| e.strip_prefix('.')) {
                if q.len() > bare.len()
                    && q.ends_with(bare)
                    && q.as_bytes()[q.len() - bare.len() - 1] == b'.'
                {
                    wildcard_hit = Some(entry.clone());
                }
            }
        }
    }
    wildcard_hit
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as TestMutex;
    use std::time::Instant;

    static CACHE_TEST_LOCK: TestMutex<()> = TestMutex::new(());

    #[test]
    fn decode_and_search_geosite_cn_and_geoip_cn() {
        let _guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        invalidate_all_cache();

        let t0 = Instant::now();
        let cn_page = query_ruleset_entries("geosite-cn", "", 0, 50).unwrap();
        let decode_ms = t0.elapsed().as_millis();
        assert_eq!(cn_page.behavior, "domain");
        assert_eq!(cn_page.total_count, 110_177);
        assert_eq!(cn_page.matched_count, 110_177);
        assert_eq!(cn_page.entries.len(), 50);
        println!(
            "[mrs bench] geosite-cn decoded {} entries in {} ms",
            cn_page.total_count, decode_ms
        );

        let t1 = Instant::now();
        let baidu = query_ruleset_entries("geosite-cn", "baidu.com", 0, 20).unwrap();
        let search_ms = t1.elapsed().as_millis();
        assert!(baidu.matched_count > 0);
        assert!(
            baidu.entries[0] == "+.baidu.com" || baidu.entries[0] == "baidu.com",
            "exact/wildcard match should rank first, got {:?}",
            &baidu.entries[..baidu.entries.len().min(5)]
        );
        println!(
            "[mrs bench] geosite-cn search 'baidu.com' matched {} in {} ms (top: {})",
            baidu.matched_count, search_ms, baidu.entries[0]
        );

        // Pagination offset check
        let page2 = query_ruleset_entries("geosite-cn", "", 50, 50).unwrap();
        assert_eq!(page2.entries.len(), 50);
        assert_ne!(cn_page.entries[0], page2.entries[0]);

        // IP CIDR ruleset decode & IP containment search
        let ip_page = query_ruleset_entries("geoip-cn", "", 0, 50).unwrap();
        assert_eq!(ip_page.behavior, "ipcidr");
        assert_eq!(ip_page.total_count, 5_402);
        let ip_hit = query_ruleset_entries("geoip-cn", "114.114.114.114", 0, 20).unwrap();
        assert!(
            ip_hit.matched_count >= 1,
            "114.114.114.114 should match a geoip-cn CIDR"
        );
        assert!(models::ip_matches_cidr("114.114.114.114", &ip_hit.entries[0]));
    }

    #[test]
    fn cross_ruleset_search_and_bounded_lru_cache() {
        let _guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        invalidate_all_cache();
        let cfg = AppConfig::default();

        let ai_hits = search_all_rulesets(&cfg, "api.openai.com", 5).unwrap();
        assert!(
            ai_hits.iter().any(|h| h.name == "ai-intl" && h.action.as_deref() == Some("AI 服务")),
            "api.openai.com should hit ai-intl bound to AI 服务, got {:?}",
            ai_hits
        );

        let ip_hits = search_all_rulesets(&cfg, "114.114.114.114", 5).unwrap();
        assert!(
            ip_hits.iter().any(|h| h.name == "geoip-cn" && h.action.as_deref() == Some("DIRECT")),
            "114.114.114.114 should hit geoip-cn bound to DIRECT, got {:?}",
            ip_hits
        );

        // Verify bare host:port, bracketed IPv6:port, and CIDR-in-CIDR containment
        let port_hits = search_all_rulesets(&cfg, "api.openai.com:443", 5).unwrap();
        assert!(
            port_hits.iter().any(|h| h.name == "ai-intl"),
            "api.openai.com:443 should strip port and hit ai-intl"
        );
        let cidr_hits = search_all_rulesets(&cfg, "114.114.114.0/24", 5).unwrap();
        assert!(
            cidr_hits.iter().any(|h| h.name == "geoip-cn"),
            "114.114.114.0/24 should match containing geoip-cn CIDR"
        );
        let lan_cidr_hits = search_all_rulesets(&cfg, "192.168.1.0/24", 5).unwrap();
        assert!(
            lan_cidr_hits.iter().any(|h| h.name == "private-ip"),
            "192.168.1.0/24 should match private-ip 192.168.0.0/16"
        );
        assert_eq!(normalize_query("[2408:8000::1]:443"), "2408:8000::1");
        assert_eq!(normalize_query("https://api.openai.com?x=1"), "api.openai.com");

        // Verify LRU cache never exceeds MAX_CACHED_RULESETS even after opening 6 rulesets
        for name in ["netflix", "bilibili", "github", "youtube", "discord", "spotify"] {
            let p = query_ruleset_entries(name, "", 0, 10).unwrap();
            assert!(p.total_count > 0);
        }
        let cached_len = cache().lock().unwrap().items.len();
        assert!(
            cached_len <= MAX_CACHED_RULESETS,
            "cache size {} exceeded bound {}",
            cached_len,
            MAX_CACHED_RULESETS
        );

        invalidate_cache("spotify");
        assert!(!cache().lock().unwrap().items.contains_key("spotify"));
    }

    #[test]
    fn fast_header_peek_matches_all_25_embedded_rulesets() {
        for spec in config_gen::all_builtin_ruleset_specs() {
            let (count, _) = peek_ruleset_header(spec);
            assert!(
                count > 0,
                "embedded ruleset {} should have non-zero header count",
                spec.name
            );
        }
    }
}
