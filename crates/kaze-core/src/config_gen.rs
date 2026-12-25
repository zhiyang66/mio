use crate::models::{
    AppConfig, AppSettings, InspectedSubscriptionGroup, InspectedSubscriptionRule,
    SubscriptionInspection,
};
use crate::store;
use anyhow::{Context, Result};
use serde_yaml::{Mapping, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const PROBE_GROUP_NAME: &str = "__MioProbe";
const URL_TEST_TOLERANCE_MS: u64 = 50;
pub const PROBE_LISTENER_NAME: &str = "__mio_probe_in";

/// Deterministic local loopback port for silent single-node exit & unlock probing.
/// Avoids colliding with `mixed_port`, `controller_port`, and `local_api_port`.
pub fn probe_port(cfg: &AppConfig) -> u16 {
    let mut port = cfg.settings.controller_port.saturating_add(1);
    for _ in 0..32 {
        if port >= 1024
            && port != cfg.settings.mixed_port
            && port != cfg.settings.controller_port
            && port != cfg.settings.local_api_port
        {
            return port;
        }
        port = if port >= 65000 { 19099 } else { port + 1 };
    }
    19109
}

pub(crate) const EXCLUDE_INFO_REGEX: &str =
    r"(?i)traffic|expire|到期|剩余|剩余流量|已用流量|总流量|流量剩余|流量重置|流量[:：]|重置|过期|套餐|更新订阅|订阅地址|电报群|交流群|通知群|官方群|群组|通知|维护|失联|网址|邀请|客服|邮箱|kefu|联系我们|支持\s*ai\s*[:：]|解锁说明|[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}|^(?:\[[^\]]+\]\s*)*\s*(?:官网|域名|发布页|导航|公告|提示|说明|注意)";

/// Matches high-multiplier proxy nodes (e.g. `1.5x`, `2x`, `3x流量`, `10x`, `×3`, `x3`, `2倍`, `高倍`)
/// while preserving standard/low-rate nodes (`0.5x`, `1x`, `1.0x`, `低倍`) and words like `x64`/`Netflix`.
/// Strictly Go RE2 / Rust regex compatible (no lookaround).
pub(crate) const HIGH_RATE_MULTIPLIER_REGEX: &str =
    r"(?i)(?:高倍|(?:^|[^0-9a-z.])(?:1\.0*[1-9][0-9]*|1[0-9]+(?:\.[0-9]+)?|[2-9][0-9]*(?:\.[0-9]+)?)[x×](?:$|[^0-9a-z])|(?:^|[^0-9.])(?:1\.0*[1-9][0-9]*|1[0-9]+(?:\.[0-9]+)?|[2-9][0-9]*(?:\.[0-9]+)?)倍|(?:^|[^0-9a-z])×(?:1\.0*[1-9][0-9]*|1[0-9]+(?:\.[0-9]+)?|[2-9][0-9]*(?:\.[0-9]+)?)(?:$|[^0-9a-z.])|(?:^|[^0-9a-z])x(?:1\.0*[1-9][0-9]*|[2-9](?:\.[0-9]+)?|1[0-9]|20)(?:$|[^0-9a-z.]))";

pub(crate) fn compute_provider_prefix(
    sub: &crate::models::Subscription,
    enabled_count: usize,
) -> String {
    if !sub.prefix.is_empty() {
        sub.prefix.clone()
    } else if enabled_count > 1 {
        format!("[{}] ", sub.name)
    } else {
        String::new()
    }
}

pub struct BuiltinRuleSetSpec {
    pub name: &'static str,
    pub behavior: &'static str,
    pub url: &'static str,
    pub embedded: &'static [u8],
}

pub fn all_builtin_ruleset_specs() -> &'static [BuiltinRuleSetSpec] {
    BUILTIN_RULE_SETS
}

pub fn builtin_ruleset_spec(name: &str) -> Option<&'static BuiltinRuleSetSpec> {
    BUILTIN_RULE_SETS.iter().find(|s| s.name == name)
}

const BUILTIN_RULE_SETS: &[BuiltinRuleSetSpec] = &[
    BuiltinRuleSetSpec {
        name: "private-domain",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/private.mrs",
        embedded: include_bytes!("../rulesets/private-domain.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "private-ip",
        behavior: "ipcidr",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geoip/private.mrs",
        embedded: include_bytes!("../rulesets/private-ip.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "reject-ads",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/category-ads-all.mrs",
        embedded: include_bytes!("../rulesets/reject-ads.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "ai-intl",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/category-ai-!cn.mrs",
        embedded: include_bytes!("../rulesets/ai-intl.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "github",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/github.mrs",
        embedded: include_bytes!("../rulesets/github.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "youtube",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/youtube.mrs",
        embedded: include_bytes!("../rulesets/youtube.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "netflix",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/netflix.mrs",
        embedded: include_bytes!("../rulesets/netflix.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "disney",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/disney.mrs",
        embedded: include_bytes!("../rulesets/disney.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "tiktok",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/tiktok.mrs",
        embedded: include_bytes!("../rulesets/tiktok.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "spotify",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/spotify.mrs",
        embedded: include_bytes!("../rulesets/spotify.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "telegram-domain",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/telegram.mrs",
        embedded: include_bytes!("../rulesets/telegram-domain.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "telegram-ip",
        behavior: "ipcidr",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geoip/telegram.mrs",
        embedded: include_bytes!("../rulesets/telegram-ip.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "discord",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/discord.mrs",
        embedded: include_bytes!("../rulesets/discord.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "twitter",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/twitter.mrs",
        embedded: include_bytes!("../rulesets/twitter.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "apple-cn",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/apple-cn.mrs",
        embedded: include_bytes!("../rulesets/apple-cn.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "apple",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/apple.mrs",
        embedded: include_bytes!("../rulesets/apple.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "microsoft-cn",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/microsoft@cn.mrs",
        embedded: include_bytes!("../rulesets/microsoft-cn.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "microsoft",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/microsoft.mrs",
        embedded: include_bytes!("../rulesets/microsoft.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "steam-cn",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/steam@cn.mrs",
        embedded: include_bytes!("../rulesets/steam-cn.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "steam",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/steam.mrs",
        embedded: include_bytes!("../rulesets/steam.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "bilibili",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/bilibili.mrs",
        embedded: include_bytes!("../rulesets/bilibili.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "google",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/google.mrs",
        embedded: include_bytes!("../rulesets/google.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "gfw",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/gfw.mrs",
        embedded: include_bytes!("../rulesets/gfw.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "geosite-cn",
        behavior: "domain",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geosite/cn.mrs",
        embedded: include_bytes!("../rulesets/geosite-cn.mrs"),
    },
    BuiltinRuleSetSpec {
        name: "geoip-cn",
        behavior: "ipcidr",
        url: "https://testingcf.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@meta/geo/geoip/cn.mrs",
        embedded: include_bytes!("../rulesets/geoip-cn.mrs"),
    },
];

fn ensure_embedded_ruleset(runtime_dir: &Path, spec: &BuiltinRuleSetSpec) {
    let dir = runtime_dir.join("ruleset");
    let _ = fs::create_dir_all(&dir);
    let target = dir.join(format!("{}.mrs", spec.name));
    if !target.is_file() || fs::metadata(&target).map(|m| m.len() == 0).unwrap_or(true) {
        let _ = fs::write(&target, spec.embedded);
    }
}

fn y_str(s: &str) -> Value {
    Value::String(s.to_string())
}

fn y_bool(b: bool) -> Value {
    Value::Bool(b)
}

fn y_u64(n: u64) -> Value {
    Value::Number(n.into())
}

fn y_seq(items: Vec<Value>) -> Value {
    Value::Sequence(items)
}

fn insert(map: &mut Mapping, k: &str, v: Value) {
    map.insert(y_str(k), v);
}

fn normalize_rule_line(line: &str) -> String {
    line.split(',')
        .map(|part| part.trim())
        .collect::<Vec<_>>()
        .join(",")
}

/// Checks cached provider YAML files to determine whether at least one real (non-info)
/// proxy node matches `filter_pattern`. Prevents emitting an empty hidden url-test helper
/// that Mihomo would turn into `COMPATIBLE` (DIRECT), causing silent proxy bypass.
/// Escapes ASCII regex metacharacters in a Go RE2 and Rust `regex` safe way
/// (avoids escaping `-` outside character classes, which RE2 rejects).
pub(crate) fn escape_re2_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(
            ch,
            '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn normalized_keywords(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

pub(crate) fn match_keep_keyword(name: &str, keep_keywords: &[String]) -> bool {
    let lower = name.to_lowercase();
    keep_keywords.iter().any(|kw| {
        let t = kw.trim();
        !t.is_empty() && lower.contains(&t.to_lowercase())
    })
}

pub(crate) fn match_exclude_keyword(name: &str, extra_exclude_keywords: &[String]) -> Option<String> {
    let lower = name.to_lowercase();
    for kw in extra_exclude_keywords {
        let t = kw.trim();
        if !t.is_empty() && lower.contains(&t.to_lowercase()) {
            return Some(t.to_string());
        }
    }
    None
}

static EXCLUDE_INFO_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(EXCLUDE_INFO_REGEX).expect("valid EXCLUDE_INFO_REGEX")
});

static HIGH_RATE_MULTIPLIER_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(HIGH_RATE_MULTIPLIER_REGEX).expect("valid HIGH_RATE_MULTIPLIER_REGEX")
});

/// Fast cached check against the built-in airport info-node regex.
pub(crate) fn is_info_node_name(name: &str) -> bool {
    EXCLUDE_INFO_RE.is_match(name)
}

/// Returns `Some(reason)` if a proxy node should be excluded by built-in info rules
/// or user `extra_exclude_keywords` (unless rescued by `keep_node_keywords`).
pub(crate) fn classify_node_filter(name: &str, settings: &AppSettings) -> Option<String> {
    if match_keep_keyword(name, &settings.keep_node_keywords) {
        return None;
    }
    if EXCLUDE_INFO_RE.is_match(name) {
        return Some("信息/公告节点".to_string());
    }
    if let Some(kw) = match_exclude_keyword(name, &settings.extra_exclude_keywords) {
        return Some(format!("自定义排除: {}", kw));
    }
    None
}

fn base_exclude_regex_with_extra(extra_exclude_keywords: &[String]) -> String {
    let extras = normalized_keywords(extra_exclude_keywords);
    if extras.is_empty() {
        return EXCLUDE_INFO_REGEX.to_string();
    }
    let parts: Vec<String> = extras
        .iter()
        .map(|kw| format!("(?i){}", escape_re2_literal(kw)))
        .collect();
    format!("(?:{})|{}", EXCLUDE_INFO_REGEX, parts.join("|"))
}

/// Builds the Go-RE2-safe `exclude-filter` combining built-in info-node rules,
/// user `extra_exclude_keywords`, and `keep_node_keywords` rescue rules.
fn build_effective_info_exclude_regex(
    settings: &AppSettings,
    runtime_dir: &Path,
    provider_ids: &[String],
    provider_prefixes: &std::collections::HashMap<String, String>,
) -> String {
    let keeps = normalized_keywords(&settings.keep_node_keywords);
    if keeps.is_empty() {
        return base_exclude_regex_with_extra(&settings.extra_exclude_keywords);
    }

    let mut excluded_names = Vec::new();
    let mut seen = HashSet::new();
    let mut cached_provider_count = 0usize;

    for pid in provider_ids {
        let p = runtime_dir.join("providers").join(format!("{}.yaml", pid));
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(Value::Mapping(map)) = serde_yaml::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(Value::Sequence(proxies)) = map.get(&y_str("proxies")) else {
            continue;
        };
        cached_provider_count += 1;
        let prefix = provider_prefixes.get(pid).map(|s| s.as_str()).unwrap_or("");
        for item in proxies {
            let Some(raw_name) = item
                .as_mapping()
                .and_then(|m| m.get(&y_str("name")))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let full_name = if prefix.is_empty() {
                raw_name.to_string()
            } else {
                format!("{}{}", prefix, raw_name)
            };
            let kept = match_keep_keyword(raw_name, &keeps)
                || match_keep_keyword(&full_name, &keeps);
            if kept {
                continue;
            }
            if classify_node_filter(raw_name, settings).is_some()
                || classify_node_filter(&full_name, settings).is_some()
            {
                if seen.insert(full_name.clone()) {
                    excluded_names.push(escape_re2_literal(&full_name));
                }
                if !prefix.is_empty() && seen.insert(raw_name.to_string()) {
                    excluded_names.push(escape_re2_literal(raw_name));
                }
            }
        }
    }

    // Only emit a static anchored exclude list when every provider in this group is cached;
    // otherwise fall back to the pattern regex so uncached providers' info nodes never slip through.
    if provider_ids.is_empty() || cached_provider_count < provider_ids.len() {
        return base_exclude_regex_with_extra(&settings.extra_exclude_keywords);
    }
    if excluded_names.is_empty() {
        return String::new();
    }
    format!("^(?:{})$", excluded_names.join("|"))
}

fn cached_providers_match_filter(
    runtime_dir: &Path,
    provider_ids: &[String],
    provider_prefixes: &std::collections::HashMap<String, String>,
    filter_pattern: &str,
    settings: &AppSettings,
) -> bool {
    let Ok(filter_re) = regex::Regex::new(filter_pattern) else {
        return false;
    };
    let keeps = normalized_keywords(&settings.keep_node_keywords);

    for pid in provider_ids {
        let p = runtime_dir.join("providers").join(format!("{}.yaml", pid));
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(Value::Mapping(map)) = serde_yaml::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(Value::Sequence(proxies)) = map.get(&y_str("proxies")) else {
            continue;
        };
        let prefix = provider_prefixes.get(pid).map(|s| s.as_str()).unwrap_or("");
        for item in proxies {
            let Some(name) = item
                .as_mapping()
                .and_then(|m| m.get(&y_str("name")))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let full_name = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{}{}", prefix, name)
            };
            let kept = match_keep_keyword(name, &keeps) || match_keep_keyword(&full_name, &keeps);
            if !kept
                && (classify_node_filter(name, settings).is_some()
                    || classify_node_filter(&full_name, settings).is_some())
            {
                continue;
            }
            if filter_re.is_match(&full_name) {
                return true;
            }
        }
    }
    false
}

fn cached_providers_have_non_high_rate(
    runtime_dir: &Path,
    provider_ids: &[String],
    provider_prefixes: &std::collections::HashMap<String, String>,
    filter_pattern: Option<&str>,
    settings: &AppSettings,
) -> bool {
    let filter_re = match filter_pattern.map(str::trim).filter(|s| !s.is_empty()) {
        Some(pat) => match regex::Regex::new(pat) {
            Ok(re) => Some(re),
            Err(_) => return false,
        },
        None => None,
    };
    let keeps = normalized_keywords(&settings.keep_node_keywords);

    for pid in provider_ids {
        let p = runtime_dir.join("providers").join(format!("{}.yaml", pid));
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(Value::Mapping(map)) = serde_yaml::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(Value::Sequence(proxies)) = map.get(&y_str("proxies")) else {
            continue;
        };
        let prefix = provider_prefixes.get(pid).map(|s| s.as_str()).unwrap_or("");
        for item in proxies {
            let Some(name) = item
                .as_mapping()
                .and_then(|m| m.get(&y_str("name")))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let full_name = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{}{}", prefix, name)
            };
            let kept = match_keep_keyword(name, &keeps) || match_keep_keyword(&full_name, &keeps);
            if !kept
                && (classify_node_filter(name, settings).is_some()
                    || classify_node_filter(&full_name, settings).is_some())
            {
                continue;
            }
            if let Some(ref re) = filter_re {
                if !re.is_match(&full_name) {
                    continue;
                }
            }
            if !HIGH_RATE_MULTIPLIER_RE.is_match(&full_name) {
                return true;
            }
        }
    }
    false
}

/// Returns the `exclude-filter` for automatic selection groups (`url-test` / `fallback` / `load-balance`).
/// Excludes high-rate nodes only when enabled AND at least one non-high-rate cached candidate exists,
/// preventing empty auto groups when a subscription contains exclusively high-rate nodes or isn't cached yet.
fn resolve_auto_exclude_filter(
    settings: &AppSettings,
    runtime_dir: &Path,
    provider_ids: &[String],
    provider_prefixes: &std::collections::HashMap<String, String>,
    filter_pattern: Option<&str>,
) -> String {
    let info_excl = build_effective_info_exclude_regex(
        settings,
        runtime_dir,
        provider_ids,
        provider_prefixes,
    );
    if settings.avoid_high_rate_in_auto
        && cached_providers_have_non_high_rate(
            runtime_dir,
            provider_ids,
            provider_prefixes,
            filter_pattern,
            settings,
        )
    {
        if info_excl.is_empty() {
            HIGH_RATE_MULTIPLIER_REGEX.to_string()
        } else {
            format!("(?:{})|(?:{})", info_excl, HIGH_RATE_MULTIPLIER_REGEX)
        }
    } else {
        info_excl
    }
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

/// Builds an exact anchored regex `^(?:...|...)$` matching user-pinned node names across
/// `proxy-providers`, with prefix-shift resilience when switching between 1 and N subscriptions.
fn build_explicit_nodes_filter(
    selected_nodes: &[String],
    runtime_dir: &Path,
    provider_ids: &[String],
    provider_prefixes: &[(String, String)],
) -> String {
    let prefix_map: std::collections::HashMap<&str, &str> = provider_prefixes
        .iter()
        .map(|(id, pref)| (id.as_str(), pref.as_str()))
        .collect();

    let mut current_full_names: HashSet<String> = HashSet::new();
    let mut raw_to_full_names: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    for pid in provider_ids {
        let pref = prefix_map.get(pid.as_str()).copied().unwrap_or("");
        let p = runtime_dir.join("providers").join(format!("{}.yaml", pid));
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(Value::Mapping(map)) = serde_yaml::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(Value::Sequence(proxies)) = map.get(&y_str("proxies")) else {
            continue;
        };
        for item in proxies {
            let Some(name) = item
                .as_mapping()
                .and_then(|m| m.get(&y_str("name")))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let full = format!("{}{}", pref, name);
            current_full_names.insert(full.clone());
            raw_to_full_names
                .entry(name.to_string())
                .or_default()
                .push(full);
        }
    }

    let mut patterns: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_exact = |name: &str| {
        if seen.insert(name.to_string()) {
            patterns.push(regex::escape(name));
        }
    };

    for raw_sel in selected_nodes {
        let sel = raw_sel.trim();
        if sel.is_empty() {
            continue;
        }
        push_exact(sel);

        // Prefix-shift resilience if exact name isn't in current cached full names
        if !current_full_names.is_empty() && !current_full_names.contains(sel) {
            // Case A: selected while multiple subs were active ("[Sub] Node"), now single sub without prefix
            if provider_ids.len() == 1 {
                if let Some(base) = strip_bracket_prefix(sel) {
                    if current_full_names.contains(base) {
                        push_exact(base);
                    }
                }
            }
            // Case B: selected while 1 sub was active ("Node"), now additional-prefix was added ("[Sub] Node")
            if let Some(fulls) = raw_to_full_names.get(sel) {
                for full in fulls {
                    push_exact(full);
                }
            }
        }
    }

    format!("^(?:{})$", patterns.join("|"))
}

const LAN_LOCAL_DIRECT_RULES: &[&str] = &[
    "DOMAIN-SUFFIX,local,DIRECT",
    "DOMAIN-SUFFIX,lan,DIRECT",
    "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve",
    "IP-CIDR,100.64.0.0/10,DIRECT,no-resolve",
    "IP-CIDR,10.0.0.0/8,DIRECT,no-resolve",
    "IP-CIDR,172.16.0.0/12,DIRECT,no-resolve",
    "IP-CIDR,192.168.0.0/16,DIRECT,no-resolve",
    "IP-CIDR6,::1/128,DIRECT,no-resolve",
    "IP-CIDR6,fc00::/7,DIRECT,no-resolve",
    "IP-CIDR6,fe80::/10,DIRECT,no-resolve",
];

fn push_unique_rule(rules: &mut Vec<Value>, seen: &mut HashSet<String>, line: &str) {
    let norm = normalize_rule_line(line);
    if seen.insert(norm) {
        rules.push(y_str(line));
    }
}

/// Emits highest-priority LAN device policy rules (`SRC-IP-CIDR`) right after LAN-to-LAN
/// direct protection so devices with Forced Proxy / Reject can still reach the router, NAS,
/// printers, and local subnets while overriding all normal domain/builtin/subscription rules.
fn emit_device_policy_rules(
    cfg: &AppConfig,
    valid_group_names: &HashSet<String>,
    fallback_proxy_target: Option<&str>,
    rules: &mut Vec<Value>,
    seen: &mut HashSet<String>,
) {
    let mut resolved: Vec<String> = Vec::new();
    for dp in cfg.device_policies.iter().filter(|d| d.enabled) {
        let action = dp.action.trim();
        if action.is_empty() || action.eq_ignore_ascii_case("FOLLOW") {
            continue;
        }
        let Some(cidr) = crate::models::normalize_ip_cidr(&dp.ip) else {
            continue;
        };
        let target = if action == "DIRECT" || action == "REJECT" {
            action
        } else if valid_group_names.contains(action) {
            action
        } else if let Some(fb) = fallback_proxy_target {
            fb
        } else {
            continue;
        };
        resolved.push(format!("SRC-IP-CIDR,{},{}", cidr, target));
    }

    if resolved.is_empty() {
        return;
    }

    // Protect LAN-to-LAN / router / NAS access BEFORE per-device overrides
    for lan in LAN_LOCAL_DIRECT_RULES {
        push_unique_rule(rules, seen, lan);
    }
    for line in resolved {
        push_unique_rule(rules, seen, &line);
    }
}

pub fn is_openwrt_mode() -> bool {
    std::env::var("KAZE_OPENWRT_MODE")
        .ok()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

const TUN_EXCLUDE_PRIVATE_CIDRS: &[&str] = &[
    "127.0.0.0/8",
    "100.64.0.0/10",
    "192.168.0.0/16",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "169.254.0.0/16",
    "224.0.0.0/4",
    "255.255.255.255/32",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

fn build_base_settings(root: &mut Mapping, cfg: &AppConfig, openwrt_mode: bool) {
    let s = &cfg.settings;
    insert(root, "mixed-port", y_u64(s.mixed_port as u64));
    insert(root, "allow-lan", y_bool(s.allow_lan));
    insert(
        root,
        "bind-address",
        y_str(if s.allow_lan { "*" } else { "127.0.0.1" }),
    );
    insert(root, "mode", y_str(&s.mode));
    insert(root, "log-level", y_str(&s.log_level));
    insert(root, "ipv6", y_bool(s.ipv6));
    insert(root, "unified-delay", y_bool(s.unified_delay));
    insert(root, "tcp-concurrent", y_bool(s.tcp_concurrent));
    // Desktop enables `always` so Mihomo reports real process name/path on every connection
    // (`strict` skips process lookup unless a PROCESS-* rule exists);
    // routers forward LAN client traffic where local /proc process lookup wastes CPU.
    insert(
        root,
        "find-process-mode",
        y_str(if openwrt_mode { "off" } else { "always" }),
    );
    insert(
        root,
        "external-controller",
        y_str(&format!("127.0.0.1:{}", s.controller_port)),
    );
    insert(root, "secret", y_str(&s.controller_secret));

    let mut profile = Mapping::new();
    insert(&mut profile, "store-selected", y_bool(true));
    // Avoid BoltDB cache.db bloat & flash wear on OpenWrt routers (Fake-IP still works in RAM)
    insert(&mut profile, "store-fake-ip", y_bool(!openwrt_mode));
    insert(root, "profile", Value::Mapping(profile));

    // DNS configuration (universal across arbitrary subscriptions, supports subscription hosts & Fake-IP)
    let mut fake_ip_filter = vec![
        y_str("*.lan"),
        y_str("*.local"),
        y_str("+.lan"),
        y_str("+.local"),
        y_str("localhost.ptlogin2.qq.com"),
        y_str("+.msftconnecttest.com"),
        y_str("+.msftncsi.com"),
        y_str("time.*.com"),
        y_str("time.*.gov"),
        y_str("time.*.edu.cn"),
        y_str("time.*.apple.com"),
        y_str("ntp.*.com"),
        y_str("*.ntp.org.cn"),
        y_str("+.pool.ntp.org"),
        y_str("stun.*.*"),
        y_str("stun.*.*.*"),
        y_str("+.stun.*.*"),
        y_str("+.stun.*.*.*"),
        y_str("+.stun.*.*.*.*"),
        y_str("lens.l.google.com"),
        y_str("proxy.golang.org"),
    ];
    for extra in &s.fake_ip_filter_extra {
        let p = extra.trim();
        if !p.is_empty() && !p.contains('\n') && !p.contains('\r') {
            fake_ip_filter.push(y_str(p));
        }
    }
    for r in cfg.rules.iter().filter(|r| r.enabled && r.action == "DIRECT") {
        let p = r.payload.trim();
        if p.is_empty() {
            continue;
        }
        match r.rule_type.as_str() {
            "DOMAIN" => fake_ip_filter.push(y_str(p)),
            "DOMAIN-SUFFIX" => fake_ip_filter.push(y_str(&format!("+.{}", p))),
            _ => {}
        }
    }

    let mut dns = Mapping::new();
    insert(&mut dns, "enable", y_bool(true));
    let explicit_dns_listen = std::env::var("KAZE_DNS_LISTEN")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    if let Some(dns_listen) = explicit_dns_listen {
        insert(&mut dns, "listen", y_str(&dns_listen));
    } else if openwrt_mode {
        // Dual-stack IPv4+IPv6 DNS listener on OpenWrt routers for fw4 port-53 hijack
        insert(&mut dns, "listen", y_str(":1053"));
    }
    insert(&mut dns, "ipv6", y_bool(s.ipv6));
    insert(&mut dns, "use-hosts", y_bool(true));
    insert(&mut dns, "use-system-hosts", y_bool(true));
    if openwrt_mode {
        // Keep local router/DHCP hostnames (*.lan / *.local) resolving via OpenWrt dnsmasq
        let mut policy = Mapping::new();
        insert(&mut policy, "+.lan", y_str("127.0.0.1:53"));
        insert(&mut policy, "+.local", y_str("127.0.0.1:53"));
        insert(&mut dns, "nameserver-policy", Value::Mapping(policy));
    }
    insert(
        &mut dns,
        "enhanced-mode",
        y_str(if s.dns_fake_ip { "fake-ip" } else { "redir-host" }),
    );
    insert(&mut dns, "fake-ip-range", y_str("198.18.0.1/16"));
    insert(&mut dns, "fake-ip-filter", y_seq(fake_ip_filter));
    insert(
        &mut dns,
        "default-nameserver",
        y_seq(vec![y_str("223.5.5.5"), y_str("119.29.29.29")]),
    );
    insert(
        &mut dns,
        "proxy-server-nameserver",
        y_seq(vec![
            y_str("https://doh.pub/dns-query"),
            y_str("https://dns.alidns.com/dns-query"),
            y_str("223.5.5.5"),
            y_str("119.29.29.29"),
        ]),
    );
    insert(
        &mut dns,
        "nameserver",
        y_seq(vec![
            y_str("https://doh.pub/dns-query"),
            y_str("https://dns.alidns.com/dns-query"),
        ]),
    );
    // In redir-host mode (Fake-IP disabled), add overseas DoH fallback with respect-rules so
    // overseas domains resolve without GFW poisoning while proxy-server-nameserver stays direct.
    if !s.dns_fake_ip {
        insert(&mut dns, "respect-rules", y_bool(true));
        insert(
            &mut dns,
            "fallback",
            y_seq(vec![
                y_str("https://1.1.1.1/dns-query"),
                y_str("https://8.8.8.8/dns-query"),
            ]),
        );
        let mut fb_filter = Mapping::new();
        insert(&mut fb_filter, "geoip", y_bool(false));
        insert(
            &mut fb_filter,
            "ipcidr",
            y_seq(vec![y_str("240.0.0.0/4"), y_str("0.0.0.0/32")]),
        );
        insert(&mut dns, "fallback-filter", Value::Mapping(fb_filter));
    }
    insert(root, "dns", Value::Mapping(dns));

    // TUN configuration
    let stack = match s.tun_stack.as_str() {
        "system" => "system",
        "gvisor" => "gvisor",
        _ => "mixed",
    };
    let mut tun = Mapping::new();
    insert(&mut tun, "enable", y_bool(s.enable_tun));
    insert(&mut tun, "stack", y_str(stack));
    // macOS requires utun[0-9]* interface names (omitting `device` lets Mihomo auto-allocate utunN)
    #[cfg(not(target_os = "macos"))]
    insert(&mut tun, "device", y_str("kaze-tun"));
    insert(&mut tun, "auto-route", y_bool(true));
    insert(&mut tun, "auto-detect-interface", y_bool(true));
    if openwrt_mode {
        // Keep strict-route disabled & exclude LAN/RFC1918/loopback/Tailscale(CGNAT)/multicast CIDRs
        // so router management, LAN-to-LAN traffic, Tailscale/WireGuard tunnels, and single-arm
        // side-router topologies stay reachable while Fake-IP (198.18.0.0/16) and public internet
        // traffic route cleanly into kaze-tun.
        insert(&mut tun, "strict-route", y_bool(false));
        insert(
            &mut tun,
            "route-exclude-address",
            y_seq(
                TUN_EXCLUDE_PRIVATE_CIDRS
                    .iter()
                    .map(|cidr| y_str(cidr))
                    .collect(),
            ),
        );
    } else {
        // Match common Windows Ethernet and Hyper-V links instead of the jumbo TUN default.
        #[cfg(windows)]
        insert(&mut tun, "mtu", y_u64(1500));
        // On Windows, strict-route prevents IPv6 physical-NIC bypass and SMHNR DNS race leaks
        // that otherwise let dual-stack apps escape kaze-tun completely.
        // Always pair strict-route with private/LAN/WSL2/Tailscale/AirDrop route exclusions so
        // local networks & virtual adapters stay reachable while Fake-IP (198.18.0.0/16) and
        // public internet traffic remain strictly captured by TUN.
        insert(&mut tun, "strict-route", y_bool(s.tun_strict_route));
        if s.tun_strict_route {
            insert(
                &mut tun,
                "route-exclude-address",
                y_seq(
                    TUN_EXCLUDE_PRIVATE_CIDRS
                        .iter()
                        .map(|cidr| y_str(cidr))
                        .collect(),
                ),
            );
        }
    }
    insert(
        &mut tun,
        "dns-hijack",
        y_seq(vec![y_str("any:53"), y_str("tcp://any:53")]),
    );
    insert(root, "tun", Value::Mapping(tun));

    // Sniffer: extract domains from TLS/HTTP/QUIC (including raw-IP / DoH-cached TUN traffic)
    // so domain rules & AI/Streaming work reliably and ConnectionsView shows real domains.
    let mut sniff_http = Mapping::new();
    insert(
        &mut sniff_http,
        "ports",
        y_seq(vec![y_u64(80), y_str("8080-8880")]),
    );
    insert(&mut sniff_http, "override-destination", y_bool(true));
    let mut sniff_tls = Mapping::new();
    insert(&mut sniff_tls, "ports", y_seq(vec![y_u64(443), y_u64(8443)]));
    let mut sniff_quic = Mapping::new();
    insert(&mut sniff_quic, "ports", y_seq(vec![y_u64(443), y_u64(8443)]));
    let mut sniff = Mapping::new();
    insert(&mut sniff, "HTTP", Value::Mapping(sniff_http));
    insert(&mut sniff, "TLS", Value::Mapping(sniff_tls));
    insert(&mut sniff, "QUIC", Value::Mapping(sniff_quic));
    let mut sniffer = Mapping::new();
    insert(&mut sniffer, "enable", y_bool(s.enable_sniffer));
    insert(&mut sniffer, "force-dns-mapping", y_bool(true));
    insert(&mut sniffer, "parse-pure-ip", y_bool(true));
    insert(&mut sniffer, "override-destination", y_bool(true));
    insert(&mut sniffer, "sniff", Value::Mapping(sniff));
    insert(
        &mut sniffer,
        "skip-domain",
        y_seq(vec![y_str("Mijia Cloud"), y_str("+.push.apple.com")]),
    );
    insert(root, "sniffer", Value::Mapping(sniffer));
}

fn strip_sub_prefix(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix('[') {
        if let Some(idx) = rest.find("] ") {
            return rest[idx + 2..].trim();
        }
    }
    name.trim()
}

fn collect_all_cached_sub_node_names(
    runtime_dir: &Path,
    provider_prefixes: &[(String, String)],
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for (sid, prefix) in provider_prefixes {
        let path = runtime_dir.join("providers").join(format!("{}.yaml", sid));
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(Value::Mapping(doc)) = serde_yaml::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(Value::Sequence(proxies)) = doc.get(&y_str("proxies")) else {
            continue;
        };
        for item in proxies {
            if let Some(raw_name) = item
                .as_mapping()
                .and_then(|m| m.get(&y_str("name")))
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                let full = format!("{}{}", prefix, raw_name);
                out.push((sid.clone(), raw_name.to_string(), full));
            }
        }
    }
    out
}

fn has_dialer_cycle(
    start: &str,
    dialer_map: &std::collections::HashMap<String, String>,
) -> bool {
    let mut visited = HashSet::new();
    let mut cur = start;
    while let Some(next) = dialer_map.get(cur) {
        if next == start || !visited.insert(next.as_str()) {
            return true;
        }
        cur = next.as_str();
    }
    false
}

/// Resolves enabled custom / chained nodes into Mihomo `proxies:` YAML entries and
/// returns `(proxy_yamls, enabled_names, group_name -> Vec<node_name>, hidden_relay_groups)`.
/// Note: Mihomo's `dialer-proxy` only accepts top-level proxies or proxy-groups, NOT direct
/// proxy-provider node names. Whenever a user selects a specific provider node as front relay
/// in Mode A, we emit a `hidden: true` single-node relay group backed by that provider!
fn build_custom_nodes_payload(
    cfg: &AppConfig,
    runtime_dir: &Path,
    provider_prefixes: &[(String, String)],
    available_group_names: &HashSet<String>,
    existing_proxy_names: &HashSet<String>,
    default_group: Option<&str>,
    providers_backed: bool,
) -> (
    Vec<Value>,
    Vec<String>,
    std::collections::HashMap<String, Vec<String>>,
    Vec<Value>,
) {
    let sub_node_triples = collect_all_cached_sub_node_names(runtime_dir, provider_prefixes);

    let enabled_nodes: Vec<&crate::models::CustomNode> = cfg
        .custom_nodes
        .iter()
        .filter(|n| {
            let nm = n.name.trim();
            n.enabled
                && !nm.is_empty()
                && nm != "DIRECT"
                && nm != "REJECT"
                && nm != "GLOBAL"
                && nm != PROBE_GROUP_NAME
                && !existing_proxy_names.contains(nm)
        })
        .collect();

    if enabled_nodes.is_empty() {
        return (
            Vec::new(),
            Vec::new(),
            std::collections::HashMap::new(),
            Vec::new(),
        );
    }

    // Pre-filter to nodes that can actually build valid Mihomo YAML so custom_name_set never
    // contains unbuildable nodes that would leave dangling dialer-proxy references.
    let enabled_nodes: Vec<_> = enabled_nodes
        .into_iter()
        .filter(|n| crate::node_uri::build_custom_node_yaml(n, runtime_dir, cfg, None).is_some())
        .collect();

    if enabled_nodes.is_empty() {
        return (
            Vec::new(),
            Vec::new(),
            std::collections::HashMap::new(),
            Vec::new(),
        );
    }

    let custom_name_set: HashSet<&str> = enabled_nodes.iter().map(|n| n.name.trim()).collect();

    // First pass: resolve each custom node's requested dialer-proxy
    let mut resolved_dialers: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut relay_group_by_node: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut hidden_relay_groups: Vec<Value> = Vec::new();

    for node in &enabled_nodes {
        let nm = node.name.trim();
        let Some(raw_dialer) = node
            .dialer_proxy
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if raw_dialer == nm || raw_dialer == "DIRECT" || raw_dialer == "REJECT" {
            continue;
        }
        // 1. Exact group name or custom node name or existing top-level single-sub proxy name
        let resolved = if available_group_names.contains(raw_dialer)
            || custom_name_set.contains(raw_dialer)
            || existing_proxy_names.contains(raw_dialer)
        {
            Some(raw_dialer.to_string())
        } else {
            // 2. Subscription provider node name (exact full match or prefix-adapted match)
            let bare = strip_sub_prefix(raw_dialer);
            let matched = sub_node_triples
                .iter()
                .find(|(_, _, full)| full == raw_dialer)
                .or_else(|| {
                    sub_node_triples
                        .iter()
                        .find(|(_, raw, _)| raw == raw_dialer || raw == bare)
                });
            if let Some((sid, _, full)) = matched {
                if providers_backed {
                    let relay_name = if let Some(existing_rg) = relay_group_by_node.get(full) {
                        existing_rg.clone()
                    } else {
                        let rg_name = format!("__MioRelay_{}", hidden_relay_groups.len() + 1);
                        let mut rg = Mapping::new();
                        insert(&mut rg, "name", y_str(&rg_name));
                        insert(&mut rg, "type", y_str("select"));
                        insert(&mut rg, "hidden", y_bool(true));
                        insert(&mut rg, "use", y_seq(vec![y_str(sid)]));
                        insert(
                            &mut rg,
                            "filter",
                            y_str(&format!("^{}$", regex::escape(full))),
                        );
                        hidden_relay_groups.push(Value::Mapping(rg));
                        relay_group_by_node.insert(full.clone(), rg_name.clone());
                        rg_name
                    };
                    Some(relay_name)
                } else {
                    Some(full.clone())
                }
            } else {
                None
            }
        };
        if let Some(target) = resolved {
            resolved_dialers.insert(nm.to_string(), target);
        }
    }

    // Break any cycle among custom nodes safely so Mihomo never rejects config
    let mut safe_dialers = resolved_dialers.clone();
    for node in &enabled_nodes {
        let nm = node.name.trim();
        if has_dialer_cycle(nm, &safe_dialers) {
            safe_dialers.remove(nm);
        }
    }

    let mut proxy_yamls: Vec<Value> = Vec::new();
    let mut emitted_names: Vec<String> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut by_group: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    for node in &enabled_nodes {
        let nm = node.name.trim().to_string();
        if !seen_names.insert(nm.clone()) {
            continue;
        }
        let dialer = safe_dialers.get(&nm).map(|s| s.as_str());
        let Some(yaml_map) = crate::node_uri::build_custom_node_yaml(node, runtime_dir, cfg, dialer)
        else {
            continue;
        };
        proxy_yamls.push(Value::Mapping(yaml_map));
        emitted_names.push(nm.clone());

        let mut assigned = false;
        for tg in &node.target_groups {
            let tg = tg.trim();
            // Guard against Group -> CustomNode -> dialer-proxy: Group cycle
            if !tg.is_empty() && available_group_names.contains(tg) && dialer != Some(tg) {
                by_group.entry(tg.to_string()).or_default().push(nm.clone());
                assigned = true;
            }
        }
        if !assigned {
            if let Some(def_g) = default_group {
                if dialer != Some(def_g) {
                    by_group
                        .entry(def_g.to_string())
                        .or_default()
                        .push(nm.clone());
                }
            }
        }
    }

    (proxy_yamls, emitted_names, by_group, hidden_relay_groups)
}

fn append_probe_listener_and_group(
    root: &mut Mapping,
    cfg: &AppConfig,
    provider_ids: &[String],
    extra_proxy_names: &[String],
) {
    // 1. Add silent loopback HTTP listener bound strictly to 127.0.0.1
    let mut listener = Mapping::new();
    insert(&mut listener, "name", y_str(PROBE_LISTENER_NAME));
    insert(&mut listener, "type", y_str("http"));
    insert(&mut listener, "listen", y_str("127.0.0.1"));
    insert(&mut listener, "port", y_u64(probe_port(cfg) as u64));
    insert(&mut listener, "proxy", y_str(PROBE_GROUP_NAME));

    let mut listeners = root
        .get(&y_str("listeners"))
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default();
    listeners.retain(|item| {
        item.as_mapping()
            .and_then(|m| m.get(&y_str("name")))
            .and_then(|v| v.as_str())
            != Some(PROBE_LISTENER_NAME)
    });
    listeners.push(Value::Mapping(listener));
    insert(root, "listeners", y_seq(listeners));

    // 2. Add hidden __MioProbe select group with all proxies + providers + DIRECT
    let mut probe_group = Mapping::new();
    insert(&mut probe_group, "name", y_str(PROBE_GROUP_NAME));
    insert(&mut probe_group, "type", y_str("select"));
    insert(&mut probe_group, "hidden", y_bool(true));

    let mut p_refs: Vec<Value> = vec![y_str("DIRECT")];
    let mut seen: HashSet<String> = HashSet::from(["DIRECT".to_string()]);
    for pname in extra_proxy_names {
        if seen.insert(pname.clone()) {
            p_refs.push(y_str(pname));
        }
    }
    insert(&mut probe_group, "proxies", y_seq(p_refs));
    if !provider_ids.is_empty() {
        insert(
            &mut probe_group,
            "use",
            y_seq(provider_ids.iter().map(|i| y_str(i)).collect()),
        );
    }

    let mut groups = root
        .get(&y_str("proxy-groups"))
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default();
    groups.retain(|item| {
        item.as_mapping()
            .and_then(|m| m.get(&y_str("name")))
            .and_then(|v| v.as_str())
            != Some(PROBE_GROUP_NAME)
    });
    groups.push(Value::Mapping(probe_group));
    insert(root, "proxy-groups", y_seq(groups));
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum HostTarget {
    Domain(String),
    LiteralIp,
}

#[derive(Default, Clone)]
struct HostAliasTable {
    exact: std::collections::HashMap<String, HostTarget>,
    /// Keyed by `(kind, suffix)` where `kind` is `'*'` (`*.suffix`), `'+'` (`+.suffix`), or `'.'` (`.suffix`).
    wildcards: std::collections::HashMap<(char, String), HostTarget>,
}

impl HostAliasTable {
    fn from_hosts_mapping(hmap: &Mapping) -> Self {
        let mut table = Self::default();
        table.merge_hosts_mapping(hmap);
        table
    }

    fn merge_hosts_mapping(&mut self, hmap: &Mapping) {
        for (k, v) in hmap {
            let Some(raw_key) = k.as_str() else {
                continue;
            };
            let key = raw_key.trim().trim_end_matches('.').to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            if v.is_null() {
                if let Some(suffix) = key.strip_prefix("*.") {
                    self.wildcards.remove(&('*', suffix.to_string()));
                } else if let Some(suffix) = key.strip_prefix("+.") {
                    self.wildcards.remove(&('+', suffix.to_string()));
                } else if let Some(suffix) = key.strip_prefix('.') {
                    self.wildcards.remove(&('.', suffix.to_string()));
                } else {
                    self.exact.remove(&key);
                }
                continue;
            }
            let Some(target) = parse_host_target(v) else {
                continue;
            };
            if let Some(suffix) = key.strip_prefix("*.") {
                if !suffix.is_empty() {
                    self.wildcards.insert(('*', suffix.to_string()), target);
                }
            } else if let Some(suffix) = key.strip_prefix("+.") {
                if !suffix.is_empty() {
                    self.wildcards.insert(('+', suffix.to_string()), target);
                }
            } else if let Some(suffix) = key.strip_prefix('.') {
                if !suffix.is_empty() {
                    self.wildcards.insert(('.', suffix.to_string()), target);
                }
            } else {
                self.exact.insert(key, target);
            }
        }
    }

    fn has_domain_aliases(&self) -> bool {
        self.exact
            .values()
            .chain(self.wildcards.values())
            .any(|t| matches!(t, HostTarget::Domain(_)))
    }

    fn lookup_one(&self, host: &str) -> Option<&HostTarget> {
        if let Some(t) = self.exact.get(host) {
            return Some(t);
        }
        // Single-level wildcard `*.suffix` (matches `label.suffix` only, takes precedence over `.suffix`/`+.suffix`)
        if let Some(dot) = host.find('.') {
            let first_label = &host[..dot];
            let rest = &host[dot + 1..];
            if !first_label.is_empty() && !rest.is_empty() {
                if let Some(t) = self.wildcards.get(&('*', rest.to_string())) {
                    return Some(t);
                }
            }
        }
        // Multi-level suffix wildcard `.suffix` / `+.suffix` (longest suffix wins)
        let mut best: Option<(usize, char, &HostTarget)> = None;
        for ((kind, suffix), target) in &self.wildcards {
            let matched = match *kind {
                '+' => {
                    host == suffix.as_str()
                        || (host.len() > suffix.len()
                            && host.ends_with(suffix.as_str())
                            && host.as_bytes()[host.len() - suffix.len() - 1] == b'.')
                }
                '.' => {
                    host.len() > suffix.len()
                        && host.ends_with(suffix.as_str())
                        && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
                }
                _ => false,
            };
            if matched {
                let better = match best {
                    None => true,
                    Some((best_len, best_kind, _)) => {
                        suffix.len() > best_len || (suffix.len() == best_len && *kind < best_kind)
                    }
                };
                if better {
                    best = Some((suffix.len(), *kind, target));
                }
            }
        }
        best.map(|(_, _, t)| t)
    }

    /// Resolves domain-to-domain `hosts:` redirections (which Mihomo's `ProxyServerHostResolver`
    /// ignores when dialing proxy servers directly). Literal IP entries return `None` so Mihomo
    /// resolves them natively via `hosts:` + `use-hosts: true`.
    fn resolve_domain_alias(&self, raw_server: &str) -> Option<String> {
        if !self.has_domain_aliases() {
            return None;
        }
        let orig = raw_server.trim().trim_end_matches('.').to_ascii_lowercase();
        if orig.is_empty() || orig.parse::<std::net::IpAddr>().is_ok() {
            return None;
        }
        let mut cur = orig.clone();
        let mut visited = HashSet::new();
        visited.insert(cur.clone());
        let mut rewrote = false;
        for _ in 0..8 {
            match self.lookup_one(&cur) {
                Some(HostTarget::Domain(next)) => {
                    if !visited.insert(next.clone()) {
                        break;
                    }
                    cur = next.clone();
                    rewrote = true;
                }
                Some(HostTarget::LiteralIp) | None => break,
            }
        }
        if rewrote && cur != orig {
            Some(cur)
        } else {
            None
        }
    }
}

fn parse_host_string_target(raw: &str) -> Option<HostTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("domain:")
        .or_else(|| trimmed.strip_prefix("DOMAIN:"))
        .unwrap_or(trimmed)
        .trim()
        .trim_end_matches('.');
    if stripped.is_empty() {
        return None;
    }
    if stripped.parse::<std::net::IpAddr>().is_ok() {
        return Some(HostTarget::LiteralIp);
    }
    let valid_domain = stripped.len() <= 253
        && stripped.contains('.')
        && stripped
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    if valid_domain {
        Some(HostTarget::Domain(stripped.to_ascii_lowercase()))
    } else {
        None
    }
}

fn parse_host_target(val: &Value) -> Option<HostTarget> {
    match val {
        Value::Sequence(seq) if !seq.is_empty() => {
            let mut first_domain: Option<String> = None;
            for item in seq {
                let Some(s) = item.as_str() else {
                    continue;
                };
                match parse_host_string_target(s) {
                    Some(HostTarget::LiteralIp) => return Some(HostTarget::LiteralIp),
                    Some(HostTarget::Domain(d)) => {
                        if first_domain.is_none() {
                            first_domain = Some(d);
                        }
                    }
                    None => {}
                }
            }
            first_domain.map(HostTarget::Domain)
        }
        Value::String(raw) => parse_host_string_target(raw),
        _ => None,
    }
}

fn ensure_ws_host_header(proxy_map: &mut Mapping, orig_server: &str) {
    let is_ws = proxy_map
        .get(&y_str("network"))
        .and_then(|v| v.as_str())
        .map(|s| s.eq_ignore_ascii_case("ws"))
        .unwrap_or(false);
    if !is_ws {
        return;
    }
    let ws_entry = proxy_map
        .entry(y_str("ws-opts"))
        .or_insert_with(|| Value::Mapping(Mapping::new()));
    if let Value::Mapping(ws_map) = ws_entry {
        let headers_entry = ws_map
            .entry(y_str("headers"))
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        if let Value::Mapping(hmap) = headers_entry {
            let has_host = hmap.iter().any(|(k, v)| {
                k.as_str()
                    .map(|s| s.eq_ignore_ascii_case("host"))
                    .unwrap_or(false)
                    && v.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false)
            });
            if !has_host {
                insert(hmap, "Host", y_str(orig_server));
            }
        }
    }
}

fn mapping_str_non_empty(map: &Mapping, key: &str) -> bool {
    map.get(&y_str(key))
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

/// Rewrites a single proxy entry's `server` when matched by a domain-to-domain `hosts:` alias,
/// preserving default TLS SNI / `servername` / WebSocket `Host` when not explicitly configured.
fn rewrite_proxy_server_from_hosts(proxy_map: &mut Mapping, table: &HostAliasTable) -> bool {
    let Some(orig_server) = proxy_map
        .get(&y_str("server"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let Some(resolved) = table.resolve_domain_alias(&orig_server) else {
        return false;
    };

    insert(proxy_map, "server", y_str(&resolved));

    let ptype = proxy_map
        .get(&y_str("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let tls_enabled = proxy_map
        .get(&y_str("tls"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match ptype.as_str() {
        "trojan" => {
            if !mapping_str_non_empty(proxy_map, "sni") {
                insert(proxy_map, "sni", y_str(&orig_server));
            }
            ensure_ws_host_header(proxy_map, &orig_server);
        }
        "hysteria" | "hysteria2" | "tuic" | "anytls" | "juicity" => {
            if !mapping_str_non_empty(proxy_map, "sni") {
                insert(proxy_map, "sni", y_str(&orig_server));
            }
        }
        "vmess" | "vless" => {
            if tls_enabled && !mapping_str_non_empty(proxy_map, "servername") {
                insert(proxy_map, "servername", y_str(&orig_server));
            }
            ensure_ws_host_header(proxy_map, &orig_server);
        }
        "http" | "socks5" => {
            if tls_enabled && !mapping_str_non_empty(proxy_map, "sni") {
                insert(proxy_map, "sni", y_str(&orig_server));
            }
        }
        "ss" => {
            let plugin = proxy_map
                .get(&y_str("plugin"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if matches!(
                plugin.as_str(),
                "v2ray-plugin" | "gost-plugin" | "shadow-tls" | "restls"
            ) {
                if let Some(Value::Mapping(opts)) = proxy_map.get_mut(&y_str("plugin-opts")) {
                    let needs_host = matches!(plugin.as_str(), "shadow-tls" | "restls")
                        || opts
                            .get(&y_str("tls"))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                    if needs_host && !mapping_str_non_empty(opts, "host") {
                        insert(opts, "host", y_str(&orig_server));
                    }
                }
            }
        }
        _ => {}
    }

    true
}

fn rewrite_proxies_seq_from_hosts(proxies: &mut [Value], table: &HostAliasTable) -> usize {
    if !table.has_domain_aliases() {
        return 0;
    }
    let mut changed = 0usize;
    for item in proxies.iter_mut() {
        if let Some(pmap) = item.as_mapping_mut() {
            if rewrite_proxy_server_from_hosts(pmap, table) {
                changed += 1;
            }
        }
    }
    changed
}

fn rewrite_root_proxies_from_hosts(root: &mut Mapping) {
    let Some(table) = root
        .get(&y_str("hosts"))
        .and_then(|v| v.as_mapping())
        .map(HostAliasTable::from_hosts_mapping)
        .filter(|t| t.has_domain_aliases())
    else {
        return;
    };
    if let Some(Value::Sequence(proxies)) = root.get_mut(&y_str("proxies")) {
        rewrite_proxies_seq_from_hosts(proxies, &table);
    }
}

fn write_file_if_changed_atomic(path: &Path, content: &str) -> Result<()> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("provider"),
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&tmp, content).with_context(|| format!("failed to write {}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            let _ = fs::remove_file(path);
            if fs::rename(&tmp, path).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("failed to replace {}", path.display()));
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum DerivedProviderMode {
    /// Persist live `./providers/<sid>.resolved.yaml` and prune stale ones.
    PersistLive,
    /// Pure read-only preview: compute paths without writing or deleting any files on disk.
    ReadOnlyPreview,
    /// Isolated validation: write derived files to `./providers/.override-check-<tag>-<sid>.resolved.yaml`
    /// and record their paths so the caller cleans them up without touching live files.
    TempCheck { tag: String },
}

pub fn generate_mihomo_yaml(cfg: &AppConfig, runtime_dir: &Path) -> Result<String> {
    let (yaml, _, _) = generate_mihomo_yaml_with_mode_and_report(
        cfg,
        runtime_dir,
        is_openwrt_mode(),
        &DerivedProviderMode::PersistLive,
    )?;
    Ok(yaml)
}

/// Generates Mihomo YAML for read-only display/MCP inspection without writing or deleting
/// any derived `.resolved.yaml` files in `runtime_dir`.
pub fn generate_mihomo_yaml_readonly(cfg: &AppConfig, runtime_dir: &Path) -> Result<String> {
    let (yaml, _, _) = generate_mihomo_yaml_with_mode_and_report(
        cfg,
        runtime_dir,
        is_openwrt_mode(),
        &DerivedProviderMode::ReadOnlyPreview,
    )?;
    Ok(yaml)
}

/// Generates Mihomo YAML for isolated dry-run validation (`validate_global_override`), writing any
/// needed derived provider files to unique temporary paths returned in the 3rd tuple element so
/// live `providers/<id>.resolved.yaml` files are never mutated or deleted.
pub fn generate_mihomo_yaml_for_validation(
    cfg: &AppConfig,
    runtime_dir: &Path,
    check_tag: &str,
) -> Result<(String, crate::override_yaml::OverrideApplyReport, Vec<PathBuf>)> {
    generate_mihomo_yaml_with_mode_and_report(
        cfg,
        runtime_dir,
        is_openwrt_mode(),
        &DerivedProviderMode::TempCheck {
            tag: check_tag.to_string(),
        },
    )
}

#[cfg(test)]
fn generate_mihomo_yaml_with_mode(
    cfg: &AppConfig,
    runtime_dir: &Path,
    openwrt_mode: bool,
) -> Result<String> {
    let (yaml, _, _) = generate_mihomo_yaml_with_mode_and_report(
        cfg,
        runtime_dir,
        openwrt_mode,
        &DerivedProviderMode::PersistLive,
    )?;
    Ok(yaml)
}

fn generate_mihomo_yaml_with_mode_and_report(
    cfg: &AppConfig,
    runtime_dir: &Path,
    openwrt_mode: bool,
    derived_mode: &DerivedProviderMode,
) -> Result<(String, crate::override_yaml::OverrideApplyReport, Vec<PathBuf>)> {
    store::ensure_dirs()?;
    let mut temp_derived_paths: Vec<PathBuf> = Vec::new();

    let url_test_interval = cfg.settings.url_test_interval.clamp(30, 86400);
    // Mode B: Single-subscription exclusive mode (keep active subscription's own groups & rules)
    if !cfg.settings.use_client_rules {
        let active_sub = cfg.active_single_subscription();

        if let Some(sub) = active_sub {
            let cached = runtime_dir.join("providers").join(format!("{}.yaml", sub.id));
            if cached.is_file() {
                if let Ok(raw) = fs::read_to_string(&cached) {
                    if let Ok(Value::Mapping(mut sub_map)) = serde_yaml::from_str::<Value>(&raw) {
                        // Only enter single-sub exclusive mode when subscription carries non-empty proxy-groups
                        let has_sub_groups = sub_map
                            .get(&y_str("proxy-groups"))
                            .and_then(|v| v.as_sequence())
                            .map(|s| !s.is_empty())
                            .unwrap_or(false);
                        if has_sub_groups {
                            // Strip upstream ports & controller keys to prevent local port collisions
                            for conflict_key in [
                                "port",
                                "socks-port",
                                "redir-port",
                                "tproxy-port",
                                "external-controller-tls",
                                "external-controller-unix",
                            ] {
                                sub_map.remove(&y_str(conflict_key));
                            }
                            build_base_settings(&mut sub_map, cfg, openwrt_mode);
                            if let Some(Value::Sequence(groups)) = sub_map.get_mut("proxy-groups") {
                                for group in groups.iter_mut().filter_map(Value::as_mapping_mut) {
                                    if group.get("type").and_then(Value::as_str) == Some("url-test") {
                                        insert(group, "interval", y_u64(url_test_interval));
                                        group.entry(y_str("tolerance")).or_insert(y_u64(URL_TEST_TOLERANCE_MS));
                                    }
                                }
                            }

                            // Preserve user's custom (non-builtin) rules at the top of single-sub rules
                            // when targeting DIRECT, REJECT, or a valid group present in this subscription.
                            let sub_group_names: HashSet<String> = sub_map
                                .get(&y_str("proxy-groups"))
                                .and_then(|v| v.as_sequence())
                                .map(|seq| {
                                    seq.iter()
                                        .filter_map(|g| {
                                            g.as_mapping()
                                                .and_then(|m| m.get(&y_str("name")))
                                                .and_then(|n| n.as_str())
                                                .map(|s| s.to_string())
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();

                            let has_geoip = runtime_dir.join("geoip.metadb").exists()
                                || runtime_dir.join("Country.mmdb").exists();
                            let has_geosite = runtime_dir.join("geosite.dat").exists()
                                || runtime_dir.join("GEOSITE.dat").exists();

                            let mut custom_prefix: Vec<Value> = Vec::new();
                            let mut seen_prefix: HashSet<String> = HashSet::new();

                            let single_fallback_group: Option<String> = sub_map
                                .get(&y_str("proxy-groups"))
                                .and_then(|v| v.as_sequence())
                                .and_then(|seq| {
                                    seq.iter().find_map(|g| {
                                        let m = g.as_mapping()?;
                                        let name = m.get(&y_str("name"))?.as_str()?;
                                        if name != "DIRECT" && name != "REJECT" && name != "广告拦截" {
                                            Some(name.to_string())
                                        } else {
                                            None
                                        }
                                    })
                                });

                            // ① Highest priority: LAN Device Policies (after LAN-local direct guard)
                            emit_device_policy_rules(
                                cfg,
                                &sub_group_names,
                                single_fallback_group.as_deref(),
                                &mut custom_prefix,
                                &mut seen_prefix,
                            );

                            // ② Second priority: User's manual (non-builtin) rules
                            for r in cfg
                                .rules
                                .iter()
                                .filter(|r| r.enabled && !r.id.starts_with("builtin-"))
                            {
                                let payload = r.payload.trim();
                                if payload.is_empty() || r.rule_type == "RULE-SET" {
                                    continue;
                                }
                                if r.rule_type == "GEOIP" && !has_geoip {
                                    continue;
                                }
                                if r.rule_type == "GEOSITE" && !has_geosite {
                                    continue;
                                }
                                let action = r.action.trim();
                                let valid_target = action == "DIRECT"
                                    || action == "REJECT"
                                    || sub_group_names.contains(action);
                                if !valid_target {
                                    continue;
                                }
                                let is_ip = matches!(
                                    r.rule_type.as_str(),
                                    "IP-CIDR" | "IP-CIDR6" | "GEOIP"
                                );
                                let line = if is_ip && r.no_resolve {
                                    format!("{},{},{},no-resolve", r.rule_type, payload, action)
                                } else {
                                    format!("{},{},{}", r.rule_type, payload, action)
                                };
                                push_unique_rule(&mut custom_prefix, &mut seen_prefix, &line);
                            }

                            if !custom_prefix.is_empty() {
                                let existing_rules = sub_map
                                    .get(&y_str("rules"))
                                    .and_then(|v| v.as_sequence())
                                    .cloned()
                                    .unwrap_or_default();
                                for item in existing_rules {
                                    let dup = item
                                        .as_str()
                                        .map(|s| seen_prefix.contains(&normalize_rule_line(s)))
                                        .unwrap_or(false);
                                    if !dup {
                                        custom_prefix.push(item);
                                    }
                                }
                                insert(&mut sub_map, "rules", y_seq(custom_prefix));
                            }

                            // Inject enabled custom / chained nodes into single-sub YAML + silent probe listener
                            let existing_sub_proxy_names: HashSet<String> = sub_map
                                .get(&y_str("proxies"))
                                .and_then(|v| v.as_sequence())
                                .map(|seq| {
                                    seq.iter()
                                        .filter_map(|p| {
                                            p.as_mapping()
                                                .and_then(|m| m.get(&y_str("name")))
                                                .and_then(|n| n.as_str())
                                                .map(|s| s.to_string())
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            let single_prov_prefixes = vec![(sub.id.clone(), String::new())];
                            let (custom_yamls, _custom_names, custom_by_group, _) =
                                build_custom_nodes_payload(
                                    cfg,
                                    runtime_dir,
                                    &single_prov_prefixes,
                                    &sub_group_names,
                                    &existing_sub_proxy_names,
                                    single_fallback_group.as_deref(),
                                    false,
                                );
                            if !custom_yamls.is_empty() {
                                let mut proxies_seq = sub_map
                                    .get(&y_str("proxies"))
                                    .and_then(|v| v.as_sequence())
                                    .cloned()
                                    .unwrap_or_default();
                                proxies_seq.extend(custom_yamls);
                                insert(&mut sub_map, "proxies", y_seq(proxies_seq));

                                if let Some(Value::Sequence(gs)) =
                                    sub_map.get_mut(&y_str("proxy-groups"))
                                {
                                    for g in gs.iter_mut() {
                                        let Some(gm) = g.as_mapping_mut() else {
                                            continue;
                                        };
                                        let gname = gm
                                            .get(&y_str("name"))
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_string();
                                        if let Some(inject_list) = custom_by_group.get(&gname) {
                                            let mut existing = gm
                                                .get(&y_str("proxies"))
                                                .and_then(|v| v.as_sequence())
                                                .cloned()
                                                .unwrap_or_default();
                                            let mut prepended: Vec<Value> = inject_list
                                                .iter()
                                                .map(|n| y_str(n))
                                                .collect();
                                            for item in existing.drain(..) {
                                                let dup = item
                                                    .as_str()
                                                    .map(|s| inject_list.iter().any(|x| x == s))
                                                    .unwrap_or(false);
                                                if !dup {
                                                    prepended.push(item);
                                                }
                                            }
                                            insert(gm, "proxies", y_seq(prepended));
                                        }
                                    }
                                }
                            }

                            let override_report = if cfg.global_override.enabled
                                && !cfg.global_override.yaml.trim().is_empty()
                            {
                                crate::override_yaml::apply_global_override(
                                    &mut sub_map,
                                    &cfg.global_override.yaml,
                                )?
                            } else {
                                crate::override_yaml::OverrideApplyReport::default()
                            };

                            // Mihomo's ProxyServerHostResolver ignores domain-to-domain `hosts:`
                            // aliases unless routed via loopback DNS; expand them onto `proxies`
                            // directly so subscriptions like TAGMeta work cleanly in Mode B.
                            rewrite_root_proxies_from_hosts(&mut sub_map);

                            let probe_extra =
                                crate::override_yaml::collect_top_level_proxy_names(&sub_map);
                            let sub_provider_ids: Vec<String> = sub_map
                                .get(&y_str("proxy-providers"))
                                .and_then(|v| v.as_mapping())
                                .map(|m| {
                                    m.keys()
                                        .filter_map(|k| k.as_str().map(|s| s.to_string()))
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !probe_extra.is_empty() || !sub_provider_ids.is_empty() {
                                append_probe_listener_and_group(
                                    &mut sub_map,
                                    cfg,
                                    &sub_provider_ids,
                                    &probe_extra,
                                );
                            }

                            if matches!(derived_mode, DerivedProviderMode::PersistLive) {
                                for s_item in &cfg.subscriptions {
                                    if store::validate_sub_id(&s_item.id).is_ok() {
                                        let stale = runtime_dir
                                            .join("providers")
                                            .join(format!("{}.resolved.yaml", s_item.id));
                                        if stale.exists() {
                                            let _ = fs::remove_file(&stale);
                                        }
                                    }
                                }
                            }

                            let yaml = serde_yaml::to_string(&Value::Mapping(sub_map))
                                .context("failed to serialize single-sub Mihomo YAML")?;
                            return Ok((yaml, override_report, temp_derived_paths));
                        }
                    }
                }
            }
        }
    }

    // Mode A: Client unified rules & multi-subscription merge mode
    let s = &cfg.settings;
    let mut root = Mapping::new();
    build_base_settings(&mut root, cfg, openwrt_mode);

    let enabled_subs: Vec<_> = if s.use_client_rules {
        cfg.subscriptions
            .iter()
            .filter(|sub| sub.enabled && !sub.url.trim().is_empty())
            .collect()
    } else {
        cfg.active_single_subscription()
            .into_iter()
            .collect()
    };

    let mut providers = Mapping::new();
    let mut primary_ids: Vec<String> = Vec::new();
    let mut backup_ids: Vec<String> = Vec::new();
    let mut all_ids: Vec<String> = Vec::new();
    let mut provider_prefixes: Vec<(String, String)> = Vec::new();

    for sub in &enabled_subs {
        if store::validate_sub_id(&sub.id).is_err() {
            continue;
        }
        let mut p = Mapping::new();
        let rel_path = format!("./providers/{}.yaml", sub.id);

        // AppService schedules validated HTTP updates on desktop and routers. Keep the
        // native HTTP bootstrap for legacy profiles without a local copy.
        let managed_http = sub.kind == "http"
            && runtime_dir.join(&rel_path).is_file();
        if sub.kind == "file" || managed_http {
            let cached = runtime_dir.join("providers").join(format!("{}.yaml", sub.id));
            if !cached.is_file() {
                continue;
            }
            insert(&mut p, "type", y_str("file"));
            insert(&mut p, "path", y_str(&rel_path));
        } else {
            insert(&mut p, "type", y_str("http"));
            insert(&mut p, "url", y_str(sub.url.trim()));
            insert(&mut p, "path", y_str(&rel_path));
            insert(&mut p, "interval", y_u64(sub.interval.max(300)));

            let mut header = Mapping::new();
            insert(&mut header, "User-Agent", y_seq(vec![y_str("clash.meta")]));
            insert(&mut p, "header", Value::Mapping(header));
            if sub
                .update_proxy
                .as_deref()
                .map(|v| v.trim().eq_ignore_ascii_case("DIRECT"))
                .unwrap_or(false)
            {
                insert(&mut p, "proxy", y_str("DIRECT"));
            }
        }

        let prefix = compute_provider_prefix(sub, enabled_subs.len());

        if !prefix.is_empty() {
            let mut ov = Mapping::new();
            insert(&mut ov, "additional-prefix", y_str(&prefix));
            insert(&mut p, "override", Value::Mapping(ov));
        }

        let mut hc = Mapping::new();
        insert(&mut hc, "enable", y_bool(true));
        insert(&mut hc, "url", y_str(&s.test_url));
        insert(&mut hc, "interval", y_u64(url_test_interval));
        insert(&mut hc, "lazy", y_bool(false));
        insert(&mut p, "health-check", Value::Mapping(hc));

        insert(&mut providers, &sub.id, Value::Mapping(p));

        all_ids.push(sub.id.clone());
        provider_prefixes.push((sub.id.clone(), prefix));
        if sub.role == "backup" {
            backup_ids.push(sub.id.clone());
        } else {
            primary_ids.push(sub.id.clone());
        }
    }

    // Merge top-level `hosts:` from every enabled subscription's cached YAML so any
    // subscription using custom host aliases for its proxy servers resolves cleanly in Mode A.
    let mut merged_hosts = Mapping::new();
    let mut parsed_sub_yamls: std::collections::HashMap<String, Mapping> =
        std::collections::HashMap::new();
    for sid in &all_ids {
        let p = runtime_dir.join("providers").join(format!("{}.yaml", sid));
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(Value::Mapping(sub_yaml)) = serde_yaml::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(Value::Mapping(hmap)) = sub_yaml.get(&y_str("hosts")) {
            for (k, v) in hmap {
                merged_hosts.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        parsed_sub_yamls.insert(sid.clone(), sub_yaml);
    }
    if !merged_hosts.is_empty() {
        insert(&mut root, "hosts", Value::Mapping(merged_hosts));
    }

    if !providers.is_empty() {
        insert(&mut root, "proxy-providers", Value::Mapping(providers));
    }

    let has_enabled_custom_nodes = cfg
        .custom_nodes
        .iter()
        .any(|n| n.enabled && !n.name.trim().is_empty());

    let effective_groups = if cfg.proxy_groups.is_empty() && (!all_ids.is_empty() || has_enabled_custom_nodes) {
        crate::models::default_proxy_groups()
    } else {
        cfg.proxy_groups.clone()
    };

    let planned_group_names: HashSet<String> = effective_groups
        .iter()
        .map(|g| g.name.clone())
        .collect();
    let planned_default_group =
        crate::models::resolve_primary_proxy_target_name(&effective_groups);
    let (custom_proxy_yamls, enabled_custom_names, custom_nodes_by_group, hidden_relay_groups) =
        build_custom_nodes_payload(
            cfg,
            runtime_dir,
            &provider_prefixes,
            &planned_group_names,
            &HashSet::new(),
            planned_default_group,
            true,
        );
    let enabled_custom_set: HashSet<&str> =
        enabled_custom_names.iter().map(|s| s.as_str()).collect();
    let has_any_proxy_source = !all_ids.is_empty() || !enabled_custom_names.is_empty();

    if !custom_proxy_yamls.is_empty() {
        insert(&mut root, "proxies", y_seq(custom_proxy_yamls));
    }

    let mut groups: Vec<Value> = Vec::new();
    let mut valid_group_names: HashSet<String> = HashSet::new();

    if has_any_proxy_source {
        let enabled_set: HashSet<&str> = all_ids.iter().map(|s| s.as_str()).collect();
        let provider_prefix_map: std::collections::HashMap<String, String> =
            provider_prefixes.iter().cloned().collect();
        let has_both_roles = !primary_ids.is_empty() && !backup_ids.is_empty();

        // Auxiliary primary/backup auto groups when both primary and backup exist
        if has_both_roles {
            for (gname, ids) in [("主力自动", &primary_ids), ("备用自动", &backup_ids)] {
                let mut g = Mapping::new();
                insert(&mut g, "name", y_str(gname));
                insert(&mut g, "type", y_str("url-test"));
                insert(&mut g, "use", y_seq(ids.iter().map(|i| y_str(i)).collect()));
                let auto_exclude = resolve_auto_exclude_filter(
                    s,
                    runtime_dir,
                    ids,
                    &provider_prefix_map,
                    None,
                );
                if !auto_exclude.is_empty() {
                    insert(&mut g, "exclude-filter", y_str(&auto_exclude));
                }
                insert(&mut g, "url", y_str(&s.test_url));
                insert(&mut g, "interval", y_u64(url_test_interval));
                insert(&mut g, "tolerance", y_u64(URL_TEST_TOLERANCE_MS));
                insert(&mut g, "lazy", y_bool(false));
                groups.push(Value::Mapping(g));
                valid_group_names.insert(gname.to_string());
            }
        }

        // Strictly acyclic group references: select groups may reference non-select groups
        // (url-test / fallback / load-balance) + DIRECT, while non-select groups only use providers.
        // This guarantees zero proxy-group loops regardless of custom user sorting!
        let auto_child_names: Vec<String> = effective_groups
            .iter()
            .filter(|g| {
                g.id != "grp-reject"
                    && g.name != "广告拦截"
                    && matches!(
                        g.group_type.as_str(),
                        "url-test" | "fallback" | "load-balance"
                    )
            })
            .map(|g| g.name.clone())
            .collect();

        let user_group_names: HashSet<&str> =
            effective_groups.iter().map(|g| g.name.as_str()).collect();
        let mut hidden_auto_groups: Vec<Value> = Vec::new();

        for cg in &effective_groups {
            let mut g = Mapping::new();
            insert(&mut g, "name", y_str(&cg.name));
            let is_reject_group = cg.id == "grp-reject" || cg.name == "广告拦截";
            let is_final_group = cg.id == "grp-final" || cg.name == "Final 兜底";
            let gtype = if is_reject_group || is_final_group {
                "select"
            } else {
                match cg.group_type.as_str() {
                    "url-test" => "url-test",
                    "fallback" => "fallback",
                    "load-balance" => "load-balance",
                    _ => "select",
                }
            };
            insert(&mut g, "type", y_str(gtype));

            if is_reject_group {
                insert(&mut g, "proxies", y_seq(vec![y_str("REJECT"), y_str("DIRECT")]));
                valid_group_names.insert(cg.name.clone());
                groups.push(Value::Mapping(g));
                continue;
            }

            let selected_provider_ids: Vec<String> = if cg.subscription_ids.is_empty() {
                all_ids.clone()
            } else {
                let matched: Vec<String> = cg
                    .subscription_ids
                    .iter()
                    .filter(|id| enabled_set.contains(id.as_str()))
                    .cloned()
                    .collect();
                if matched.is_empty() {
                    all_ids.clone()
                } else {
                    matched
                }
            };
            let selected_providers: Vec<Value> =
                selected_provider_ids.iter().map(|i| y_str(i)).collect();

            let explicit_nodes: Vec<String> = cg
                .selected_nodes
                .iter()
                .map(|n| n.trim())
                .filter(|n| !n.is_empty())
                .map(|n| n.to_string())
                .collect();
            let has_explicit_nodes = !explicit_nodes.is_empty();

            if has_explicit_nodes {
                // Explicit node selection mode: pin group strictly to user-picked nodes
                // without injecting meta groups or EXCLUDE_INFO_REGEX.
                let explicit_custom: Vec<Value> = explicit_nodes
                    .iter()
                    .filter(|n| enabled_custom_set.contains(n.as_str()))
                    .map(|n| y_str(n))
                    .collect();
                let explicit_sub: Vec<String> = explicit_nodes
                    .iter()
                    .filter(|n| !enabled_custom_set.contains(n.as_str()))
                    .cloned()
                    .collect();
                if !explicit_custom.is_empty() {
                    insert(&mut g, "proxies", y_seq(explicit_custom));
                }
                if !explicit_sub.is_empty() && !selected_providers.is_empty() {
                    let exact_filter = build_explicit_nodes_filter(
                        &explicit_sub,
                        runtime_dir,
                        &selected_provider_ids,
                        &provider_prefixes,
                    );
                    insert(&mut g, "use", y_seq(selected_providers));
                    insert(&mut g, "filter", y_str(&exact_filter));
                } else if g.get(&y_str("proxies")).is_none() {
                    insert(&mut g, "proxies", y_seq(vec![y_str("DIRECT")]));
                }
            } else if gtype == "fallback"
                && has_both_roles
                && cg.subscription_ids.is_empty()
                && cg.filter.trim().is_empty()
            {
                // Multi-subscription failover: primary pool first, backup pool second
                let mut fb_refs: Vec<Value> = Vec::new();
                if let Some(cnodes) = custom_nodes_by_group.get(&cg.name) {
                    for cn in cnodes {
                        fb_refs.push(y_str(cn));
                    }
                }
                fb_refs.push(y_str("主力自动"));
                fb_refs.push(y_str("备用自动"));
                insert(&mut g, "proxies", y_seq(fb_refs));
            } else {
                let targeted_custom = custom_nodes_by_group
                    .get(&cg.name)
                    .cloned()
                    .unwrap_or_default();
                if gtype == "select" {
                    let mut p_refs: Vec<Value> = Vec::new();
                    let mut seen_refs: HashSet<String> = HashSet::new();
                    let mut push_ref = |name: &str| {
                        if seen_refs.insert(name.to_string()) {
                            p_refs.push(y_str(name));
                        }
                    };
                    let prefer_direct = cg.id == "grp-apple-ms" || cg.name == "苹果与微软";
                    if is_final_group {
                        if let Some(primary_name) =
                            crate::models::resolve_primary_proxy_target_name(&effective_groups)
                        {
                            if primary_name != cg.name && user_group_names.contains(primary_name) {
                                push_ref(primary_name);
                            }
                        }
                        push_ref("DIRECT");
                    } else if prefer_direct {
                        push_ref("DIRECT");
                    }
                    // Prepend user's custom / chained nodes targeting this group so they are 1 click away
                    for cn in &targeted_custom {
                        push_ref(cn);
                    }

                    // For region-filtered select groups (e.g. AI 服务 excluding HK), only create and
                    // prepend a hidden matching url-test helper when cached providers actually have
                    // >= 1 matching node; otherwise fall back safely to global Auto 自动测速 so
                    // empty filters never collapse into Mihomo COMPATIBLE (DIRECT).
                    let filter_trimmed = cg.filter.trim();
                    if !selected_providers.is_empty()
                        && !filter_trimmed.is_empty()
                        && cached_providers_match_filter(
                            runtime_dir,
                            &selected_provider_ids,
                            &provider_prefix_map,
                            filter_trimmed,
                            s,
                        )
                    {
                        let helper_name = format!("{} · 自动优选", cg.name);
                        if !user_group_names.contains(helper_name.as_str())
                            && !valid_group_names.contains(&helper_name)
                        {
                            let mut hg = Mapping::new();
                            insert(&mut hg, "name", y_str(&helper_name));
                            insert(&mut hg, "type", y_str("url-test"));
                            insert(&mut hg, "hidden", y_bool(true));
                            insert(&mut hg, "use", y_seq(selected_providers.clone()));
                            insert(&mut hg, "filter", y_str(filter_trimmed));
                            let helper_exclude = resolve_auto_exclude_filter(
                                s,
                                runtime_dir,
                                &selected_provider_ids,
                                &provider_prefix_map,
                                Some(filter_trimmed),
                            );
                            if !helper_exclude.is_empty() {
                                insert(&mut hg, "exclude-filter", y_str(&helper_exclude));
                            }
                            let turl = if cg.test_url.trim().is_empty() {
                                &s.test_url
                            } else {
                                cg.test_url.trim()
                            };
                            insert(&mut hg, "url", y_str(turl));
                            insert(&mut hg, "interval", y_u64(url_test_interval));
                            insert(&mut hg, "tolerance", y_u64(URL_TEST_TOLERANCE_MS));
                            insert(&mut hg, "lazy", y_bool(false));
                            hidden_auto_groups.push(Value::Mapping(hg));
                            valid_group_names.insert(helper_name.clone());
                            push_ref(&helper_name);
                        }
                    }

                    for cname in &auto_child_names {
                        if cname != &cg.name {
                            push_ref(cname);
                        }
                    }
                    if selected_providers.is_empty() && targeted_custom.is_empty() {
                        for cn in &enabled_custom_names {
                            push_ref(cn);
                        }
                    }
                    if !prefer_direct && !is_final_group {
                        push_ref("DIRECT");
                    }
                    insert(&mut g, "proxies", y_seq(p_refs));
                } else {
                    // url-test / fallback / load-balance: include targeted custom nodes (or all custom nodes if no subscriptions)
                    let mut c_refs: Vec<Value> = targeted_custom.iter().map(|n| y_str(n)).collect();
                    if selected_providers.is_empty() && c_refs.is_empty() {
                        c_refs = enabled_custom_names.iter().map(|n| y_str(n)).collect();
                    }
                    if !c_refs.is_empty() {
                        insert(&mut g, "proxies", y_seq(c_refs));
                    }
                }
                if !selected_providers.is_empty() {
                    insert(&mut g, "use", y_seq(selected_providers));
                    if !cg.filter.trim().is_empty() {
                        insert(&mut g, "filter", y_str(cg.filter.trim()));
                    }
                    let exclude_filter = if gtype == "select" {
                        build_effective_info_exclude_regex(
                            s,
                            runtime_dir,
                            &selected_provider_ids,
                            &provider_prefix_map,
                        )
                    } else {
                        let fp = cg.filter.trim();
                        resolve_auto_exclude_filter(
                            s,
                            runtime_dir,
                            &selected_provider_ids,
                            &provider_prefix_map,
                            if fp.is_empty() { None } else { Some(fp) },
                        )
                    };
                    if !exclude_filter.is_empty() {
                        insert(&mut g, "exclude-filter", y_str(&exclude_filter));
                    }
                } else if g.get(&y_str("proxies")).is_none() {
                    insert(&mut g, "proxies", y_seq(vec![y_str("DIRECT")]));
                }
            }

            if gtype != "select" {
                let turl = if cg.test_url.trim().is_empty() {
                    &s.test_url
                } else {
                    cg.test_url.trim()
                };
                insert(&mut g, "url", y_str(turl));
                let interval = if gtype == "url-test" && cg.interval == 0 {
                    url_test_interval
                } else {
                    cg.interval.max(30)
                };
                insert(&mut g, "interval", y_u64(interval));
                if gtype == "url-test" {
                    insert(&mut g, "tolerance", y_u64(URL_TEST_TOLERANCE_MS));
                }
                insert(&mut g, "lazy", y_bool(false));
            }

            valid_group_names.insert(cg.name.clone());
            groups.push(Value::Mapping(g));
        }

        // Put user's custom groups ahead of auxiliary 主力自动/备用自动 & hidden regional auto-helpers
        if has_both_roles && groups.len() > 2 {
            let aux = groups.drain(0..2).collect::<Vec<_>>();
            groups.extend(aux);
        }
        groups.extend(hidden_auto_groups);
        groups.extend(hidden_relay_groups);
    }

    if !groups.is_empty() {
        insert(&mut root, "proxy-groups", y_seq(groups));
    }

    let primary_proxy_target = if !has_any_proxy_source {
        "DIRECT"
    } else {
        crate::models::resolve_primary_proxy_target_name(&effective_groups).unwrap_or("DIRECT")
    };
    let match_fallback_target = if !has_any_proxy_source {
        "DIRECT"
    } else {
        crate::models::resolve_fallback_target_name(&effective_groups).unwrap_or("DIRECT")
    };

    let has_geoip =
        runtime_dir.join("geoip.metadb").exists() || runtime_dir.join("Country.mmdb").exists();
    let has_geosite = runtime_dir.join("geosite.dat").exists()
        || runtime_dir.join("GEOSITE.dat").exists();

    let mut rule_providers = Mapping::new();
    let mut rules: Vec<Value> = Vec::new();
    let mut seen_rules: HashSet<String> = HashSet::new();

    // ① Highest priority: LAN Device Policies (after LAN-local direct guard)
    emit_device_policy_rules(
        cfg,
        &valid_group_names,
        if !has_any_proxy_source {
            None
        } else {
            Some(primary_proxy_target)
        },
        &mut rules,
        &mut seen_rules,
    );

    // ② Manual rules ALWAYS precede ③ Builtin scene rules so user overrides reliably win
    let ordered_rules = cfg
        .rules
        .iter()
        .filter(|r| r.enabled && !r.id.starts_with("builtin-"))
        .chain(
            cfg.rules
                .iter()
                .filter(|r| r.enabled && r.id.starts_with("builtin-")),
        );

    for r in ordered_rules {
        let payload = r.payload.trim();
        if payload.is_empty() {
            continue;
        }
        // Skip GEOIP / GEOSITE if local database files don't exist yet so Mihomo never fails offline startup
        if r.rule_type == "GEOIP" && !has_geoip {
            continue;
        }
        if r.rule_type == "GEOSITE" && !has_geosite {
            continue;
        }
        if r.rule_type == "RULE-SET" {
            if let Some(spec) = BUILTIN_RULE_SETS.iter().find(|sp| sp.name == payload) {
                ensure_embedded_ruleset(runtime_dir, spec);
                if !rule_providers.contains_key(&y_str(spec.name)) {
                    let mut rp = Mapping::new();
                    insert(&mut rp, "type", y_str("http"));
                    insert(&mut rp, "behavior", y_str(spec.behavior));
                    insert(&mut rp, "format", y_str("mrs"));
                    insert(&mut rp, "url", y_str(spec.url));
                    insert(&mut rp, "path", y_str(&format!("./ruleset/{}.mrs", spec.name)));
                    insert(&mut rp, "interval", y_u64(86400));
                    insert(&mut rule_providers, spec.name, Value::Mapping(rp));
                }
            } else {
                // Unknown rule-set name; skip so Mihomo never fails validation
                continue;
            }
        }
        let target = if r.action == "DIRECT" || r.action == "REJECT" {
            r.action.as_str()
        } else if valid_group_names.contains(&r.action) {
            r.action.as_str()
        } else if !has_any_proxy_source {
            // Without subscriptions or custom nodes, skip proxy-targeted rules (except DIRECT/REJECT)
            continue;
        } else {
            primary_proxy_target
        };
        let is_ip_or_ipset = matches!(r.rule_type.as_str(), "IP-CIDR" | "IP-CIDR6" | "GEOIP")
            || (r.rule_type == "RULE-SET"
                && BUILTIN_RULE_SETS
                    .iter()
                    .any(|sp| sp.name == payload && sp.behavior == "ipcidr"));
        let effective_no_resolve = if r.id == "builtin-cn-ip"
            && r.rule_type == "RULE-SET"
            && payload == "geoip-cn"
        {
            !s.resolve_cn_ip_for_direct
        } else {
            r.no_resolve
        };
        let line = if is_ip_or_ipset && effective_no_resolve {
            format!("{},{},{},no-resolve", r.rule_type, payload, target)
        } else {
            format!("{},{},{}", r.rule_type, payload, target)
        };
        push_unique_rule(&mut rules, &mut seen_rules, &line);
    }

    if !rule_providers.is_empty() {
        insert(&mut root, "rule-providers", Value::Mapping(rule_providers));
    }

    for lan in LAN_LOCAL_DIRECT_RULES {
        push_unique_rule(&mut rules, &mut seen_rules, lan);
    }

    if has_geoip {
        let geoip_rule = if s.resolve_cn_ip_for_direct {
            "GEOIP,CN,DIRECT"
        } else {
            "GEOIP,CN,DIRECT,no-resolve"
        };
        push_unique_rule(&mut rules, &mut seen_rules, geoip_rule);
    }

    rules.push(y_str(&format!("MATCH,{}", match_fallback_target)));
    insert(&mut root, "rules", y_seq(rules));

    let override_report = if cfg.global_override.enabled
        && !cfg.global_override.yaml.trim().is_empty()
    {
        crate::override_yaml::apply_global_override(&mut root, &cfg.global_override.yaml)?
    } else {
        crate::override_yaml::OverrideApplyReport::default()
    };

    // Mihomo's ProxyServerHostResolver ignores domain-to-domain `hosts:` redirections when dialing
    // proxy-provider nodes directly. Expand such aliases AFTER `apply_global_override` so `hosts: null`
    // and per-key `hosts` overrides follow the exact same semantics without mutating original YAML.
    let override_cleared_hosts = override_report.applied_keys.iter().any(|k| k == "hosts")
        && root.get(&y_str("hosts")).and_then(|v| v.as_mapping()).is_none();
    let override_hosts_map: Option<Mapping> = if !override_cleared_hosts
        && cfg.global_override.enabled
        && !cfg.global_override.yaml.trim().is_empty()
    {
        serde_yaml::from_str::<Value>(&cfg.global_override.yaml)
            .ok()
            .and_then(|v| v.as_mapping().cloned())
            .and_then(|m| m.get(&y_str("hosts")).and_then(|h| h.as_mapping()).cloned())
    } else {
        None
    };
    let root_host_aliases = root
        .get(&y_str("hosts"))
        .and_then(|v| v.as_mapping())
        .map(HostAliasTable::from_hosts_mapping)
        .unwrap_or_default();

    for sid in &all_ids {
        let live_resolved_path = runtime_dir
            .join("providers")
            .join(format!("{}.resolved.yaml", sid));
        let is_file_provider = root
            .get(&y_str("proxy-providers"))
            .and_then(|v| v.as_mapping())
            .and_then(|pm| pm.get(&y_str(sid)))
            .and_then(|v| v.as_mapping())
            .and_then(|m| m.get(&y_str("type")))
            .and_then(|v| v.as_str())
            == Some("file");
        if !is_file_provider {
            if matches!(derived_mode, DerivedProviderMode::PersistLive)
                && live_resolved_path.exists()
            {
                let _ = fs::remove_file(&live_resolved_path);
            }
            continue;
        }

        let effective_aliases = if override_cleared_hosts {
            HostAliasTable::default()
        } else {
            let mut tbl = root_host_aliases.clone();
            if let Some(sub_yaml) = parsed_sub_yamls.get(sid) {
                if let Some(Value::Mapping(sub_hmap)) = sub_yaml.get(&y_str("hosts")) {
                    tbl.merge_hosts_mapping(sub_hmap);
                }
            }
            if let Some(ref ov_hmap) = override_hosts_map {
                tbl.merge_hosts_mapping(ov_hmap);
            }
            tbl
        };

        let mut used_derived = false;
        if effective_aliases.has_domain_aliases() {
            if let Some(mut proxies_seq) = parsed_sub_yamls
                .get(sid)
                .and_then(|y| y.get(&y_str("proxies")))
                .and_then(|v| v.as_sequence())
                .cloned()
            {
                if rewrite_proxies_seq_from_hosts(&mut proxies_seq, &effective_aliases) > 0 {
                    let mut derived = Mapping::new();
                    insert(&mut derived, "proxies", y_seq(proxies_seq));
                    let (rel_path, write_target) = match derived_mode {
                        DerivedProviderMode::PersistLive => (
                            format!("./providers/{}.resolved.yaml", sid),
                            Some(live_resolved_path.clone()),
                        ),
                        DerivedProviderMode::ReadOnlyPreview => {
                            (format!("./providers/{}.resolved.yaml", sid), None)
                        }
                        DerivedProviderMode::TempCheck { tag } => {
                            let fname = format!(".override-check-{}-{}.resolved.yaml", tag, sid);
                            (
                                format!("./providers/{}", fname),
                                Some(runtime_dir.join("providers").join(fname)),
                            )
                        }
                    };
                    if let Some(disk_path) = write_target {
                        let resolved_yaml = serde_yaml::to_string(&Value::Mapping(derived))
                            .with_context(|| {
                                format!("failed to serialize resolved provider {}", sid)
                            })?;
                        write_file_if_changed_atomic(&disk_path, &resolved_yaml)?;
                        if matches!(derived_mode, DerivedProviderMode::TempCheck { .. }) {
                            temp_derived_paths.push(disk_path);
                        }
                    }
                    if let Some(Value::Mapping(pm)) = root.get_mut(&y_str("proxy-providers")) {
                        if let Some(Value::Mapping(pmap)) = pm.get_mut(&y_str(sid)) {
                            insert(pmap, "path", y_str(&rel_path));
                        }
                    }
                    used_derived = true;
                }
            }
        }
        if !used_derived
            && matches!(derived_mode, DerivedProviderMode::PersistLive)
            && live_resolved_path.exists()
        {
            let _ = fs::remove_file(&live_resolved_path);
        }
    }

    // Prune stale `.resolved.yaml` files belonging to disabled subscriptions during live writes.
    if matches!(derived_mode, DerivedProviderMode::PersistLive) {
        let active_set: HashSet<&str> = all_ids.iter().map(|s| s.as_str()).collect();
        for s_item in &cfg.subscriptions {
            if !active_set.contains(s_item.id.as_str())
                && store::validate_sub_id(&s_item.id).is_ok()
            {
                let stale = runtime_dir
                    .join("providers")
                    .join(format!("{}.resolved.yaml", s_item.id));
                if stale.exists() {
                    let _ = fs::remove_file(&stale);
                }
            }
        }
    }

    // Expand domain-to-domain `hosts:` aliases on top-level proxies too (chained nodes cloned
    // from subscription providers and proxies injected by global override).
    rewrite_root_proxies_from_hosts(&mut root);

    let probe_extra = crate::override_yaml::collect_top_level_proxy_names(&root);
    let surviving_providers: Vec<String> = root
        .get(&y_str("proxy-providers"))
        .and_then(|v| v.as_mapping())
        .map(|m| {
            m.keys()
                .filter_map(|k| k.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !surviving_providers.is_empty() || !probe_extra.is_empty() {
        append_probe_listener_and_group(&mut root, cfg, &surviving_providers, &probe_extra);
    }

    let yaml = serde_yaml::to_string(&Value::Mapping(root))
        .context("failed to serialize Mihomo YAML")?;
    Ok((yaml, override_report, temp_derived_paths))
}

pub fn write_mihomo_config(cfg: &AppConfig) -> Result<String> {
    let rdir = store::runtime_dir();
    let yaml = generate_mihomo_yaml(cfg, &rdir)?;
    let path = store::mihomo_config_path();
    fs::write(&path, &yaml).context("failed to write runtime config.yaml")?;
    Ok(yaml)
}

/// Parses a single subscription's local cached YAML to show its native proxy-groups & rules in single-sub mode.
pub fn inspect_subscription_yaml(sub_id: &str) -> SubscriptionInspection {
    let content = store::read_provider_content(sub_id);
    if content.trim().is_empty() {
        return SubscriptionInspection::default();
    }
    let Ok(Value::Mapping(map)) = serde_yaml::from_str::<Value>(&content) else {
        return SubscriptionInspection::default();
    };

    let mut groups = Vec::new();
    if let Some(Value::Sequence(gs)) = map.get(&y_str("proxy-groups")) {
        for item in gs {
            if let Value::Mapping(gm) = item {
                let name = gm
                    .get(&y_str("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let group_type = gm
                    .get(&y_str("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("select")
                    .to_string();
                let count = gm
                    .get(&y_str("proxies"))
                    .and_then(|v| v.as_sequence())
                    .map(|s| s.len())
                    .unwrap_or(0);
                if !name.is_empty() {
                    groups.push(InspectedSubscriptionGroup {
                        name,
                        group_type,
                        count,
                    });
                }
            }
        }
    }

    let mut rules = Vec::new();
    let mut total_rules = 0usize;
    if let Some(Value::Sequence(rs)) = map.get(&y_str("rules")) {
        total_rules = rs.len();
        for item in rs.iter().take(200) {
            if let Some(line) = item.as_str() {
                let parts: Vec<&str> = line.split(',').collect();
                if parts.len() >= 3 {
                    rules.push(InspectedSubscriptionRule {
                        rule_type: parts[0].trim().to_string(),
                        payload: parts[1].trim().to_string(),
                        target: parts[2].trim().to_string(),
                    });
                } else if parts.len() == 2 {
                    rules.push(InspectedSubscriptionRule {
                        rule_type: parts[0].trim().to_string(),
                        payload: "*".to_string(),
                        target: parts[1].trim().to_string(),
                    });
                }
            }
        }
    }

    SubscriptionInspection {
        groups,
        rules,
        total_rules,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Subscription;
    use std::path::PathBuf;
    use std::process::Command;

    #[test]
    fn generated_failover_config_passes_real_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!("kaze-test-{}", uuid::Uuid::new_v4()));
        let prov = tmp.join("providers");
        fs::create_dir_all(&prov).unwrap();

        let sample_provider = r#"proxies:
  - name: "Traffic: 10 GB"
    type: ss
    server: 127.0.0.1
    port: 10001
    cipher: aes-128-gcm
    password: pass
  - name: "HK-01"
    type: ss
    server: 127.0.0.1
    port: 10002
    cipher: aes-128-gcm
    password: pass
"#;
        let primary_src = prov.join("sub-p1.yaml");
        let backup_src = prov.join("sub-b1.yaml");
        fs::write(&primary_src, sample_provider).unwrap();
        fs::write(&backup_src, sample_provider).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.mixed_port = 17897;
        cfg.settings.controller_port = 19897;
        cfg.subscriptions.push(Subscription {
            id: "sub-p1".into(),
            name: "主力".into(),
            kind: "file".into(),
            url: primary_src.display().to_string(),
            role: "primary".into(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });
        cfg.subscriptions.push(Subscription {
            id: "sub-b1".into(),
            name: "备用".into(),
            kind: "file".into(),
            url: backup_src.display().to_string(),
            role: "backup".into(),
            enabled: true,
            interval: 3600,
            prefix: "[备用] ".into(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });

        cfg.rules.insert(
            0,
            crate::models::CustomRule {
                id: "rule-custom-direct".into(),
                rule_type: "DOMAIN-SUFFIX".into(),
                payload: "custom-direct.example.com".into(),
                action: "DIRECT".into(),
                enabled: true,
                comment: "自定义直连测试".into(),
                no_resolve: false,
            },
        );

        let yaml = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        assert!(yaml.contains("DOMAIN-SUFFIX,custom-direct.example.com,DIRECT"));
        assert!(yaml.contains("+.custom-direct.example.com"));
        assert!(!yaml.contains("cloudonward.net"));
        assert!(yaml.contains("Proxy 节点选择"));
        assert!(yaml.contains("Auto 自动测速"));
        assert!(yaml.contains("自动容灾"));
        let doc: Value = serde_yaml::from_str(&yaml).unwrap();
        let groups = doc["proxy-groups"].as_sequence().unwrap();
        let mut tested = 0;
        for group in groups.iter().filter(|g| g["type"] == "url-test") {
            assert_eq!(group["interval"], 3600);
            assert_eq!(group["tolerance"], 50);
            tested += 1;
        }
        assert!(tested >= 3); // Auto, primary, backup
        assert_eq!(doc["proxy-providers"]["sub-p1"]["health-check"]["interval"], 3600);

        let cfg_path = tmp.join("config.yaml");
        fs::write(&cfg_path, &yaml).unwrap();

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        assert!(bin.exists(), "mihomo sidecar missing at {}", bin.display());

        let out = Command::new(&bin)
            .arg("-t")
            .arg("-d")
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("failed to execute mihomo -t");

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let _ = fs::remove_dir_all(&tmp);

        assert!(
            out.status.success(),
            "mihomo -t failed!\nstdout:\n{}\nstderr:\n{}",
            stdout,
            stderr
        );
    }

    #[test]
    fn empty_subscriptions_produces_no_proxy_groups_and_passes_real_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!("kaze_test_empty_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("providers")).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.mixed_port = 17898;
        cfg.settings.controller_port = 19898;

        assert!(cfg.proxy_groups.is_empty());
        let yaml = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        assert!(!yaml.contains("proxy-groups:"));
        assert!(yaml.contains("MATCH,DIRECT"));

        let cfg_path = tmp.join("config.yaml");
        fs::write(&cfg_path, &yaml).unwrap();

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let out = Command::new(&bin)
            .arg("-t")
            .arg("-d")
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("failed to execute mihomo -t");

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let _ = fs::remove_dir_all(&tmp);

        assert!(
            out.status.success(),
            "empty-sub mihomo -t failed!\nstdout:\n{}\nstderr:\n{}",
            stdout,
            stderr
        );
    }

    #[test]
    fn single_sub_preserves_custom_direct_rules_and_ai_uses_regional_helper() {
        let tmp = std::env::temp_dir().join(format!("kaze_test_single_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("providers")).unwrap();

        let sub_yaml = r#"hosts:
  relay-alias.example.internal: 127.0.0.1
proxies:
  - name: "HK-01"
    type: ss
    server: relay-alias.example.internal
    port: 10001
    cipher: aes-128-gcm
    password: pass
  - name: "US-01"
    type: ss
    server: relay-alias.example.internal
    port: 10002
    cipher: aes-128-gcm
    password: pass
proxy-groups:
  - name: "Final"
    type: select
    proxies: ["HK-01", "US-01", "DIRECT"]
  - name: "Auto"
    type: url-test
    proxies: ["HK-01", "US-01"]
    url: https://www.gstatic.com/generate_204
    interval: 120
rules:
  - MATCH,Final
"#;
        let sub_id = "sub-single-test";
        let cached = tmp.join("providers").join(format!("{}.yaml", sub_id));
        fs::write(&cached, sub_yaml).unwrap();

        // 1. Single-sub mode preserves user custom DIRECT rule while ignoring builtin multi-sub rules
        let mut cfg = AppConfig::default();
        cfg.rules.insert(
            0,
            crate::models::CustomRule {
                id: "rule-single-direct".into(),
                rule_type: "DOMAIN-SUFFIX".into(),
                payload: "custom-direct.example.com".into(),
                action: "DIRECT".into(),
                enabled: true,
                comment: "自定义直连测试".into(),
                no_resolve: false,
            },
        );
        cfg.settings.use_client_rules = false;
        cfg.settings.active_single_sub_id = Some(sub_id.into());
        cfg.settings.url_test_interval = 7200;
        cfg.subscriptions.push(Subscription {
            id: sub_id.into(),
            name: "测试单订阅".into(),
            kind: "file".into(),
            url: cached.display().to_string(),
            role: "primary".into(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });

        let single_out = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let single_doc: Value = serde_yaml::from_str(&single_out).unwrap();
        assert_eq!(single_doc["proxy-groups"][1]["interval"], 7200);
        assert_eq!(single_doc["proxy-groups"][1]["tolerance"], 50);
        assert_eq!(fs::read_to_string(&cached).unwrap(), sub_yaml);
        let idx_custom = single_out
            .find("DOMAIN-SUFFIX,custom-direct.example.com,DIRECT")
            .expect("custom DIRECT rule missing in single-sub mode");
        let idx_match = single_out
            .find("MATCH,Final")
            .expect("MATCH,Final missing in single-sub mode");
        assert!(idx_custom < idx_match, "custom rule must precede MATCH");
        assert!(
            !single_out.contains("RULE-SET,ai-intl"),
            "builtin multi-sub rule-set should not leak into single-sub mode"
        );

        let cfg_path = tmp.join("single.yaml");
        fs::write(&cfg_path, &single_out).unwrap();
        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let check_single = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("failed to execute mihomo -t");
        assert!(
            check_single.status.success(),
            "single-sub mihomo -t failed:\n{}",
            String::from_utf8_lossy(&check_single.stdout)
        );

        // 2. Multi-sub mode places regional hidden helper first in AI 服务 when US nodes exist
        //    AND merges subscription-level `hosts:` with `use-hosts: true` & `proxy-server-nameserver`.
        cfg.settings.use_client_rules = true;
        cfg.proxy_groups = crate::models::default_proxy_groups();
        cfg.proxy_groups.iter_mut().find(|g| g.id == "grp-auto").unwrap().interval = 90;
        let multi_out = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let multi: Value = serde_yaml::from_str(&multi_out).unwrap();
        let interval = |name: &str| {
            multi["proxy-groups"].as_sequence().unwrap().iter()
                .find(|g| g["name"] == name).unwrap()["interval"].as_u64().unwrap()
        };
        assert_eq!(interval("Auto 自动测速"), 90);
        assert_eq!(interval("AI 服务 · 自动优选"), 7200);
        assert_eq!(interval("自动容灾"), 180);
        assert!(multi_out.contains("AI 服务 · 自动优选"));
        assert!(multi_out.contains("daily-cloudcode-pa.sandbox.googleapis.com,AI 服务"));
        assert!(multi_out.contains("aiplatform.googleapis.com,AI 服务"));
        assert!(
            multi_out.contains("relay-alias.example.internal"),
            "Mode A must merge subscription hosts into root config"
        );
        assert!(multi_out.contains("use-hosts: true"));
        assert!(multi_out.contains("proxy-server-nameserver:"));
        assert!(
            multi_out.contains("find-process-mode: always"),
            "Desktop mode must set find-process-mode: always so connections show real process names"
        );

        // 3. When subscription has ONLY HK nodes (0 matching AI 服务 filter), helper must be skipped
        //    so AI 服务 never falls into COMPATIBLE (DIRECT).
        let hk_only_yaml = r#"proxies:
  - name: "HK-Only-01"
    type: ss
    server: 127.0.0.1
    port: 10001
    cipher: aes-128-gcm
    password: pass
"#;
        fs::write(&cached, hk_only_yaml).unwrap();
        let hk_multi_out = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        assert!(
            !hk_multi_out.contains("AI 服务 · 自动优选"),
            "AI helper must be omitted when 0 nodes match filter"
        );
        // Restore mixed yaml for mihomo -t validation of multi_out
        fs::write(&cached, sub_yaml).unwrap();

        let multi_path = tmp.join("multi.yaml");
        fs::write(&multi_path, &multi_out).unwrap();
        let check_multi = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&multi_path)
            .output()
            .expect("failed to execute mihomo -t");
        let _ = fs::remove_dir_all(&tmp);
        assert!(
            check_multi.status.success(),
            "multi-sub mihomo -t failed:\n{}",
            String::from_utf8_lossy(&check_multi.stdout)
        );
    }

    #[test]
    fn openwrt_tun_config_passes_real_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!("kaze-owrt-cfg-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("providers")).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.allow_lan = true;
        cfg.settings.enable_tun = true;
        cfg.settings.tun_stack = "mixed".to_string();
        cfg.subscriptions = vec![];
        cfg.proxy_groups = vec![];

        let yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, true).unwrap();
        assert!(yaml.contains("find-process-mode: 'off'") || yaml.contains("find-process-mode: off"));
        assert!(yaml.contains("listen: ':1053'") || yaml.contains("listen: :1053"));
        assert!(yaml.contains("nameserver-policy:"));
        assert!(yaml.contains("strict-route: false"));
        assert!(yaml.contains("route-exclude-address:"));
        assert!(yaml.contains("192.168.0.0/16"));

        let cfg_path = tmp.join("openwrt.yaml");
        fs::write(&cfg_path, &yaml).unwrap();

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let check = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("failed to execute mihomo -t");
        let _ = fs::remove_dir_all(&tmp);
        assert!(
            check.status.success(),
            "openwrt mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
    }

    #[test]
    fn device_policies_and_manual_rules_ordering_passes_real_mihomo_validation() {
        use crate::models::{CustomRule, DevicePolicy};

        let tmp = std::env::temp_dir().join(format!("kaze-devpol-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("providers")).unwrap();

        let sub_yaml = r#"proxies:
  - name: "US-01"
    type: ss
    server: 127.0.0.1
    port: 10001
    cipher: aes-128-gcm
    password: pass
proxy-groups:
  - name: "SubProxy"
    type: select
    proxies:
      - "US-01"
      - DIRECT
rules:
  - DOMAIN-SUFFIX,example.com,SubProxy
  - MATCH,SubProxy
"#;
        let tmp_cached = tmp.join("providers/sub-devtest.yaml");
        fs::write(&tmp_cached, sub_yaml).unwrap();
        let cached = store::provider_file_path("sub-devtest");
        let _ = fs::create_dir_all(cached.parent().unwrap());
        fs::write(&cached, sub_yaml).unwrap();

        let mut cfg = AppConfig::default();
        cfg.subscriptions.push(Subscription {
            id: "sub-devtest".into(),
            name: "DevSub".into(),
            kind: "file".into(),
            url: cached.display().to_string(),
            role: "primary".into(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });
        cfg.proxy_groups = crate::models::default_proxy_groups();
        cfg.device_policies = vec![
            DevicePolicy {
                id: "dev-tv".into(),
                ip: "192.168.1.50".into(),
                mac: "aa:bb:cc:dd:ee:01".into(),
                name: "客厅电视".into(),
                action: "Proxy 节点选择".into(),
                enabled: true,
            },
            DevicePolicy {
                id: "dev-nas".into(),
                ip: "192.168.1.60/32".into(),
                mac: "aa:bb:cc:dd:ee:02".into(),
                name: "群晖 NAS".into(),
                action: "DIRECT".into(),
                enabled: true,
            },
            DevicePolicy {
                id: "dev-v6".into(),
                ip: "fd00::50".into(),
                mac: String::new(),
                name: "IPv6 设备".into(),
                action: "REJECT".into(),
                enabled: true,
            },
        ];
        // Put a manual rule AFTER builtin rules in storage to prove config_gen still prioritizes it
        cfg.rules.push(CustomRule {
            id: "rule-proc-manual".into(),
            rule_type: "PROCESS-NAME".into(),
            payload: "Antigravity".into(),
            action: "AI 服务".into(),
            enabled: true,
            comment: "手动进程规则".into(),
            no_resolve: false,
        });

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());

        // 1. Multi-sub mode: LAN-local < Device Policy < Manual Rule < Builtin Rule < MATCH
        cfg.settings.use_client_rules = true;
        let multi_yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, true).unwrap();
        let pos_lan = multi_yaml.find("IP-CIDR,192.168.0.0/16,DIRECT,no-resolve").unwrap();
        let pos_dev_tv = multi_yaml.find("SRC-IP-CIDR,192.168.1.50/32,Proxy 节点选择").unwrap();
        let pos_dev_nas = multi_yaml.find("SRC-IP-CIDR,192.168.1.60/32,DIRECT").unwrap();
        let pos_dev_v6 = multi_yaml.find("SRC-IP-CIDR,fd00::50/128,REJECT").unwrap();
        let pos_manual = multi_yaml.find("PROCESS-NAME,Antigravity,AI 服务").unwrap();
        let pos_builtin = multi_yaml.find("RULE-SET,ai-intl,AI 服务").unwrap();
        let pos_match = multi_yaml.find("MATCH,Final 兜底").unwrap();
        assert!(pos_lan < pos_dev_tv, "LAN direct must precede device policy");
        assert!(pos_dev_tv < pos_dev_nas && pos_dev_nas < pos_dev_v6);
        assert!(pos_dev_v6 < pos_manual, "Device policies must precede manual rules");
        assert!(pos_manual < pos_builtin, "Manual rules must precede builtin rules");
        assert!(pos_builtin < pos_match, "Builtin rules must precede MATCH");

        let multi_path = tmp.join("dev-multi.yaml");
        fs::write(&multi_path, &multi_yaml).unwrap();
        let check_multi = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&multi_path)
            .output()
            .expect("mihomo -t failed");
        assert!(
            check_multi.status.success(),
            "multi device-policy mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check_multi.stdout),
            String::from_utf8_lossy(&check_multi.stderr)
        );

        // 2. Single-sub mode: Device policies remap unknown multi-sub group to SubProxy and precede sub rules
        cfg.settings.use_client_rules = false;
        cfg.settings.active_single_sub_id = Some("sub-devtest".into());
        let single_yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, true).unwrap();
        let s_lan = single_yaml.find("IP-CIDR,192.168.0.0/16,DIRECT,no-resolve").unwrap();
        let s_tv = single_yaml.find("SRC-IP-CIDR,192.168.1.50/32,SubProxy").unwrap();
        let s_nas = single_yaml.find("SRC-IP-CIDR,192.168.1.60/32,DIRECT").unwrap();
        let s_sub = single_yaml.find("DOMAIN-SUFFIX,example.com,SubProxy").unwrap();
        assert!(s_lan < s_tv && s_tv < s_nas && s_nas < s_sub);

        let single_path = tmp.join("dev-single.yaml");
        fs::write(&single_path, &single_yaml).unwrap();
        let check_single = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&single_path)
            .output()
            .expect("mihomo -t failed");
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_file(&cached);
        assert!(
            check_single.status.success(),
            "single device-policy mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check_single.stdout),
            String::from_utf8_lossy(&check_single.stderr)
        );
    }

    #[test]
    fn explicit_selected_nodes_group_passes_real_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!(
            "kaze-explicit-nodes-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let prov_dir = tmp.join("providers");
        fs::create_dir_all(&prov_dir).unwrap();
        let sub_a = r#"proxies:
  - name: "🇭🇰 香港 (IEPL) +1.0x"
    type: ss
    server: 1.1.1.1
    port: 443
    cipher: aes-256-gcm
    password: pass
  - name: "🇯🇵 日本测试专线"
    type: ss
    server: 1.1.1.2
    port: 443
    cipher: aes-256-gcm
    password: pass
"#;
        let sub_b = r#"proxies:
  - name: "🇺🇸 美国原生家宽"
    type: ss
    server: 1.1.1.3
    port: 443
    cipher: aes-256-gcm
    password: pass
"#;
        fs::write(prov_dir.join("sub-exp-a.yaml"), sub_a).unwrap();
        fs::write(prov_dir.join("sub-exp-b.yaml"), sub_b).unwrap();

        let mut cfg = AppConfig::default();
        cfg.subscriptions = vec![
            Subscription {
                id: "sub-exp-a".into(),
                name: "主机场".into(),
                kind: "file".into(),
                url: "a.yaml".into(),
                role: "primary".into(),
                enabled: true,
                interval: 86400,
                prefix: String::new(),
                updated_at: None,
                traffic_info: None,
                update_proxy: None,
            },
            Subscription {
                id: "sub-exp-b".into(),
                name: "备用机场".into(),
                kind: "file".into(),
                url: "b.yaml".into(),
                role: "backup".into(),
                enabled: true,
                interval: 86400,
                prefix: "[备] ".into(),
                updated_at: None,
                traffic_info: None,
                update_proxy: None,
            },
        ];
        cfg.proxy_groups.push(crate::models::CustomProxyGroup {
            id: "grp-pinned-select".into(),
            name: "我的专线".into(),
            group_type: "select".into(),
            test_url: "https://www.gstatic.com/generate_204".into(),
            interval: 300,
            subscription_ids: vec![],
            selected_nodes: vec![
                "[主机场] 🇭🇰 香港 (IEPL) +1.0x".into(),
                "[备] 🇺🇸 美国原生家宽".into(),
            ],
            filter: String::new(),
            comment: "手动指定两个节点".into(),
        });
        cfg.proxy_groups.push(crate::models::CustomProxyGroup {
            id: "grp-pinned-fallback".into(),
            name: "指定节点容灾".into(),
            group_type: "fallback".into(),
            test_url: "https://www.gstatic.com/generate_204".into(),
            interval: 180,
            subscription_ids: vec![],
            // Unprefixed name should still resolve to `[主机场] 🇯🇵 日本测试专线` via prefix-shift resilience
            selected_nodes: vec!["🇯🇵 日本测试专线".into(), "已下线的旧节点".into()],
            filter: String::new(),
            comment: "测试 fallback + 前缀兼容 + 不存在节点容错".into(),
        });

        let yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, false).unwrap();
        let doc: Value = serde_yaml::from_str(&yaml).unwrap();
        let groups = doc
            .as_mapping()
            .unwrap()
            .get(&y_str("proxy-groups"))
            .unwrap()
            .as_sequence()
            .unwrap();

        let pinned_sel = groups
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("我的专线"))
            .expect("pinned select group missing");
        assert!(
            pinned_sel.get("proxies").is_none(),
            "explicit select group must not inject DIRECT/meta proxies"
        );
        assert!(
            pinned_sel.get("exclude-filter").is_none(),
            "explicit node group must not apply EXCLUDE_INFO_REGEX"
        );
        let sel_filter = pinned_sel.get("filter").and_then(|v| v.as_str()).unwrap();
        let sel_re = regex::Regex::new(sel_filter).unwrap();
        assert!(sel_re.is_match("[主机场] 🇭🇰 香港 (IEPL) +1.0x"));
        assert!(sel_re.is_match("[备] 🇺🇸 美国原生家宽"));
        assert!(!sel_re.is_match("[主机场] 🇯🇵 日本测试专线"));

        let pinned_fb = groups
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("指定节点容灾"))
            .expect("pinned fallback group missing");
        assert!(
            pinned_fb.get("proxies").is_none(),
            "explicit fallback group must not fall into 主力自动/备用自动"
        );
        let fb_filter = pinned_fb.get("filter").and_then(|v| v.as_str()).unwrap();
        let fb_re = regex::Regex::new(fb_filter).unwrap();
        assert!(fb_re.is_match("[主机场] 🇯🇵 日本测试专线"));

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let cfg_path = tmp.join("explicit-nodes.yaml");
        fs::write(&cfg_path, &yaml).unwrap();
        let check = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("mihomo -t failed");
        let _ = fs::remove_dir_all(&tmp);
        assert!(
            check.status.success(),
            "explicit selected_nodes mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
    }

    #[test]
    fn custom_chained_nodes_and_probe_listener_pass_real_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!("kaze-chain-test-{}", uuid::Uuid::new_v4()));
        let prov = tmp.join("providers");
        fs::create_dir_all(&prov).unwrap();

        let sample_provider = r#"proxies:
  - name: "🇭🇰 香港 IEPL 01"
    type: ss
    server: 127.0.0.1
    port: 10011
    cipher: aes-128-gcm
    password: pass
  - name: "🇺🇸 美国原生节点"
    type: trojan
    server: 127.0.0.1
    port: 10012
    password: secret
    sni: us.example.com
"#;
        fs::write(prov.join("sub-main.yaml"), sample_provider).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.use_client_rules = true;
        cfg.subscriptions.push(Subscription {
            id: "sub-main".into(),
            name: "主机场".into(),
            kind: "file".into(),
            url: "local://sub-main.yaml".into(),
            role: "primary".into(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });
        cfg.proxy_groups = crate::models::default_proxy_groups();

        // 1. Standalone residential SOCKS5 chained via HK IEPL subscription node
        cfg.custom_nodes.push(crate::models::CustomNode {
            id: "cn-res".into(),
            name: "🇺🇸 美国住宅 · 链式".into(),
            source: "uri".into(),
            uri: "198.51.100.88:10808:myuser:mypass".into(),
            protocol: "socks5".into(),
            server: "198.51.100.88".into(),
            port: 10808,
            source_subscription_id: None,
            source_node_name: None,
            dialer_proxy: Some("🇭🇰 香港 IEPL 01".into()),
            target_groups: vec!["AI 服务".into()],
            enabled: true,
            comment: "AI 纯净落地".into(),
        });

        // 2. Existing subscription node cloned & chained via Proxy group
        cfg.custom_nodes.push(crate::models::CustomNode {
            id: "cn-clone".into(),
            name: "🇺🇸 已有美国 · 经中转".into(),
            source: "existing".into(),
            uri: String::new(),
            protocol: "trojan".into(),
            server: "127.0.0.1".into(),
            port: 10012,
            source_subscription_id: Some("sub-main".into()),
            source_node_name: Some("🇺🇸 美国原生节点".into()),
            dialer_proxy: Some("Proxy 节点选择".into()),
            target_groups: vec!["AI 服务".into(), "Streaming 流媒体".into()],
            enabled: true,
            comment: "复用已有节点走链式".into(),
        });

        let yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, false).unwrap();
        assert!(yaml.contains("__MioRelay_1"));
        assert!(yaml.contains("dialer-proxy: __MioRelay_1"));
        assert!(yaml.contains("dialer-proxy: Proxy 节点选择") || yaml.contains("dialer-proxy: 'Proxy 节点选择'"));
        assert!(yaml.contains("__MioProbe"));
        assert!(yaml.contains("__mio_probe_in"));

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let cfg_path = tmp.join("chain-probe.yaml");
        fs::write(&cfg_path, &yaml).unwrap();
        let check = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("mihomo -t failed");
        let _ = fs::remove_dir_all(&tmp);
        assert!(
            check.status.success(),
            "chain + probe listener mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
    }

    #[test]
    fn desktop_tun_strict_route_and_sniffer_pass_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!("kaze-tun-strict-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.enable_tun = true;
        cfg.settings.tun_strict_route = true;
        cfg.settings.enable_sniffer = true;

        let desktop_yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, false).unwrap();
        let desktop_doc: Value = serde_yaml::from_str(&desktop_yaml).unwrap();
        let tun = desktop_doc
            .get(&y_str("tun"))
            .and_then(|v| v.as_mapping())
            .expect("tun section missing");
        assert_eq!(tun.get(&y_str("strict-route")), Some(&y_bool(true)));
        assert_eq!(tun.get("mtu").and_then(Value::as_u64), cfg!(windows).then_some(1500));
        let excludes = tun
            .get(&y_str("route-exclude-address"))
            .and_then(|v| v.as_sequence())
            .expect("desktop strict-route should emit route-exclude-address");
        assert!(excludes.contains(&y_str("192.168.0.0/16")));
        assert!(excludes.contains(&y_str("172.16.0.0/12")));
        assert!(excludes.contains(&y_str("100.64.0.0/10")));
        assert!(excludes.contains(&y_str("fe80::/10")));
        assert!(!excludes.contains(&y_str("198.18.0.0/16")));

        let mut non_strict_cfg = cfg.clone();
        non_strict_cfg.settings.tun_strict_route = false;
        let non_strict_yaml = generate_mihomo_yaml_with_mode(&non_strict_cfg, &tmp, false).unwrap();
        let non_strict_doc: Value = serde_yaml::from_str(&non_strict_yaml).unwrap();
        let non_strict_tun = non_strict_doc
            .get(&y_str("tun"))
            .and_then(|v| v.as_mapping())
            .expect("non-strict tun missing");
        assert_eq!(
            non_strict_tun.get(&y_str("strict-route")),
            Some(&y_bool(false))
        );
        assert!(non_strict_tun.get(&y_str("route-exclude-address")).is_none());
        assert_eq!(non_strict_tun.get("mtu"), tun.get("mtu"));

        let sniffer = desktop_doc
            .get(&y_str("sniffer"))
            .and_then(|v| v.as_mapping())
            .expect("sniffer section missing");
        assert_eq!(sniffer.get(&y_str("enable")), Some(&y_bool(true)));
        assert_eq!(sniffer.get(&y_str("force-dns-mapping")), Some(&y_bool(true)));
        assert_eq!(sniffer.get(&y_str("parse-pure-ip")), Some(&y_bool(true)));
        assert_eq!(
            sniffer.get(&y_str("override-destination")),
            Some(&y_bool(true))
        );

        // OpenWrt must still force strict-route: false even if setting is true
        let openwrt_yaml = generate_mihomo_yaml_with_mode(&cfg, &tmp, true).unwrap();
        let openwrt_doc: Value = serde_yaml::from_str(&openwrt_yaml).unwrap();
        let owrt_tun = openwrt_doc
            .get(&y_str("tun"))
            .and_then(|v| v.as_mapping())
            .expect("openwrt tun missing");
        assert_eq!(owrt_tun.get(&y_str("strict-route")), Some(&y_bool(false)));
        assert!(!owrt_tun.contains_key("mtu"));

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let cfg_path = tmp.join("tun-strict.yaml");
        fs::write(&cfg_path, &desktop_yaml).unwrap();
        let check = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("mihomo -t failed");
        let _ = fs::remove_dir_all(&tmp);
        assert!(
            check.status.success(),
            "desktop strict-route + sniffer mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
    }

    #[test]
    fn final_group_decoupled_and_high_rate_avoidance_with_fallback() {
        let high_re = regex::Regex::new(HIGH_RATE_MULTIPLIER_REGEX).unwrap();
        for should_match in [
            "🇭🇰 香港3x流量 01 IEPL",
            "🇺🇸 美国高倍01 3x流量",
            "JP Node 2x",
            "SG 1.5X",
            "TW 1.05x",
            "US 10x",
            "HK ×3 IEPL",
            "HK x3",
            "JP 2倍专线",
            "SG 1.5倍",
        ] {
            assert!(high_re.is_match(should_match), "expected high-rate match: {}", should_match);
        }
        for should_keep in [
            "🇭🇰 香港 01 IEPL",
            "🇯🇵 日本 1x 专线",
            "🇸🇬 新加坡 1.0x",
            "🇺🇸 美国 0.5x 低倍",
            "🇹🇼 台湾 0.2x",
            "x64 Windows Relay",
            "Netflix 解锁专线",
            "Xbox 游戏线路",
            "🇭🇰 香港低倍 01",
            "v2.5x test",
        ] {
            assert!(!high_re.is_match(should_keep), "unexpected high-rate match: {}", should_keep);
        }

        let tmp = std::env::temp_dir().join(format!("kaze-final-hr-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(tmp.join("providers")).unwrap();

        let sub_yaml = r#"
proxies:
  - name: "🇭🇰 香港3x流量 01 IEPL"
    type: ss
    server: 1.1.1.1
    port: 443
    cipher: aes-128-gcm
    password: secret
  - name: "🇯🇵 日本 01 标准"
    type: ss
    server: 1.1.1.2
    port: 443
    cipher: aes-128-gcm
    password: secret
"#;
        fs::write(tmp.join("providers").join("sub-mixed.yaml"), sub_yaml).unwrap();

        let only_high_yaml = r#"
proxies:
  - name: "🇭🇰 香港3x流量 01"
    type: ss
    server: 1.1.1.3
    port: 443
    cipher: aes-128-gcm
    password: secret
"#;
        fs::write(tmp.join("providers").join("sub-high.yaml"), only_high_yaml).unwrap();

        let mut cfg = AppConfig::default();
        cfg.proxy_groups = crate::models::default_proxy_groups();
        // Move "AI 服务" to index 0 to simulate user drag-reordering
        let ai_pos = cfg.proxy_groups.iter().position(|g| g.id == "grp-ai").unwrap();
        let ai_grp = cfg.proxy_groups.remove(ai_pos);
        cfg.proxy_groups.insert(0, ai_grp);
        cfg.subscriptions.push(crate::models::Subscription {
            id: "sub-mixed".into(),
            name: "Mixed".into(),
            kind: "file".into(),
            url: "sub-mixed.yaml".into(),
            role: "primary".into(),
            enabled: true,
            interval: 86400,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });

        let yaml = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        assert!(yaml.contains("MATCH,Final 兜底"), "MATCH must stay pinned to Final 兜底 after reordering");
        assert!(
            yaml.contains("RULE-SET,geoip-cn,DIRECT\n"),
            "default resolve_cn_ip_for_direct=true must omit no-resolve so domestic domains go DIRECT"
        );
        assert!(
            !yaml.contains("RULE-SET,geoip-cn,DIRECT,no-resolve"),
            "default resolve_cn_ip_for_direct=true must not append no-resolve to geoip-cn"
        );
        let mut strict_cfg = cfg.clone();
        strict_cfg.settings.resolve_cn_ip_for_direct = false;
        let strict_yaml = generate_mihomo_yaml(&strict_cfg, &tmp).unwrap();
        assert!(
            strict_yaml.contains("RULE-SET,geoip-cn,DIRECT,no-resolve\n"),
            "resolve_cn_ip_for_direct=false must keep no-resolve to avoid Fake-IP DNS leaks"
        );
        assert!(yaml.contains("DOMAIN-SUFFIX,download.nvidia.com,DIRECT"));
        assert!(yaml.contains("+.download.nvidia.com"), "direct rule must enter fake-ip-filter");

        let parsed: Value = serde_yaml::from_str(&yaml).unwrap();
        let groups = parsed.get(&y_str("proxy-groups")).unwrap().as_sequence().unwrap();
        let final_grp = groups
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("Final 兜底"))
            .expect("Final 兜底 missing");
        let final_proxies: Vec<&str> = final_grp
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(final_proxies[0], "Proxy 节点选择");
        assert_eq!(final_proxies[1], "DIRECT");

        let auto_grp = groups
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("Auto 自动测速"))
            .unwrap();
        let auto_excl = auto_grp.get("exclude-filter").and_then(|v| v.as_str()).unwrap();
        assert!(auto_excl.contains("高倍"), "Auto group should avoid high-rate nodes when normal nodes exist");

        let proxy_grp = groups
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("Proxy 节点选择"))
            .unwrap();
        let proxy_excl = proxy_grp.get("exclude-filter").and_then(|v| v.as_str()).unwrap();
        assert!(!proxy_excl.contains("高倍"), "Manual select group must keep high-rate nodes available");

        // Validate generated YAML with real mihomo -t (verifies Go RE2 regex + Final->Proxy acyclicity)
        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());
        let cfg_path = tmp.join("final-hr.yaml");
        fs::write(&cfg_path, &yaml).unwrap();
        let check = Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .output()
            .expect("mihomo -t failed");
        assert!(
            check.status.success(),
            "Final + high-rate mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );

        // When subscription has ONLY high-rate nodes, Auto must NOT exclude them
        cfg.subscriptions[0].id = "sub-high".into();
        let yaml_only_high = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let parsed_high: Value = serde_yaml::from_str(&yaml_only_high).unwrap();
        let auto_high = parsed_high
            .get(&y_str("proxy-groups"))
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("Auto 自动测速"))
            .unwrap();
        let auto_high_excl = auto_high.get("exclude-filter").and_then(|v| v.as_str()).unwrap();
        assert!(!auto_high_excl.contains("高倍"), "Auto must keep high-rate nodes when no normal nodes exist");

        // Verify info-node filter catches contact/AI-summary pseudo nodes without killing real nodes carrying website ads
        let info_re = regex::Regex::new(EXCLUDE_INFO_REGEX).unwrap();
        for fake in [
            "客服邮箱kefu@rioluii.link",
            "[RioLU.443 精靈學院] 客服邮箱kefu@rioluii.link",
            "官网 https://app.rioluiii.link",
            "[RioLU.443 精靈學院] 官网 https://app.rioluiii.link",
            "支持AI:新加坡/马来/美国/台湾",
            "[RioLU.443 精靈學院] 支持AI:新加坡/马来/美国/台湾",
            "Traffic: 87.73 GB | 150 GB",
            "Expire: 2026-12-29",
        ] {
            assert!(info_re.is_match(fake), "expected info node to be excluded: {}", fake);
        }
        for real in [
            "[RioLU.443 精靈學院] 🇭🇰 香港01 重新导入订阅若失效",
            "[RioLU.443 精靈學院] 🇭🇰 香港02 官网https://ok.riolu.work",
            "[RioLU.443 精靈學院] 🇯🇵 日本01 官网https://portal.riolu00.link",
            "[RioLU.443 精靈學院] 🇯🇵 日本02 官网https://user.riolu.work",
            "[api-huacloud.dev] 🇺🇸 美国 AI 专线",
        ] {
            assert!(!info_re.is_match(real), "real proxy node was wrongly excluded: {}", real);
        }

        // Verify custom keep / extra exclude keywords (Go RE2 safe)
        let mut custom_cfg = cfg.clone();
        custom_cfg.subscriptions[0].id = "sub-1".into();
        custom_cfg.settings.extra_exclude_keywords = vec!["测试节点".into(), "foo.bar".into()];
        custom_cfg.settings.keep_node_keywords = vec!["过期".into()];
        let custom_dir = std::env::temp_dir().join(format!("kaze_test_keep_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(custom_dir.join("providers")).unwrap();
        fs::write(
            custom_dir.join("providers").join("sub-1.yaml"),
            "proxies:\n  - {name: '🇭🇰 香港正常', type: ss, server: 1.1.1.1, port: 443, cipher: aes-128-gcm, password: p}\n  - {name: '过期提示', type: ss, server: 1.1.1.1, port: 443, cipher: aes-128-gcm, password: p}\n  - {name: '客服邮箱kefu@rioluii.link', type: ss, server: 1.1.1.1, port: 443, cipher: aes-128-gcm, password: p}\n  - {name: '测试节点 01', type: ss, server: 1.1.1.1, port: 443, cipher: aes-128-gcm, password: p}\n",
        )
        .unwrap();
        let custom_yaml = generate_mihomo_yaml(&custom_cfg, &custom_dir).unwrap();
        let parsed_custom: Value = serde_yaml::from_str(&custom_yaml).unwrap();
        let custom_proxy = parsed_custom
            .get(&y_str("proxy-groups"))
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .find(|g| g.get("name").and_then(|v| v.as_str()) == Some("Proxy 节点选择"))
            .unwrap();
        let custom_excl = custom_proxy.get("exclude-filter").and_then(|v| v.as_str()).unwrap();
        let custom_re = regex::Regex::new(custom_excl).unwrap();
        assert!(!custom_re.is_match("过期提示"), "keep keyword must rescue matching node");
        assert!(custom_re.is_match("客服邮箱kefu@rioluii.link"), "info node must stay excluded");
        assert!(custom_re.is_match("测试节点 01"), "extra exclude keyword must hide node");
        let custom_cfg_path = custom_dir.join("config.yaml");
        fs::write(&custom_cfg_path, &custom_yaml).unwrap();
        let custom_check = std::process::Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&custom_dir)
            .arg("-f")
            .arg(&custom_cfg_path)
            .output()
            .expect("mihomo -t custom filter failed");
        assert!(
            custom_check.status.success(),
            "custom filter mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&custom_check.stdout),
            String::from_utf8_lossy(&custom_check.stderr)
        );
        let _ = fs::remove_dir_all(&custom_dir);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hosts_domain_aliases_expand_safely_in_both_modes_and_pass_mihomo_validation() {
        let tmp = std::env::temp_dir().join(format!("kaze_test_hosts_alias_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("providers")).unwrap();

        // Unit checks on HostAliasTable matching rules (exact > *. > +./. longest, literal IP stop, multi-hop, cycle)
        let mut hmap = Mapping::new();
        insert(&mut hmap, "ls4276qn58.feishupkg.net", y_str("lg5942pw83.larkenterprise.net"));
        insert(&mut hmap, "hop1.example.test", y_str("domain:hop2.example.test"));
        insert(&mut hmap, "hop2.example.test", y_str("final.relay.test"));
        insert(&mut hmap, "cyc-a.test", y_str("cyc-b.test"));
        insert(&mut hmap, "cyc-b.test", y_str("cyc-a.test"));
        insert(&mut hmap, "*.wild.test", y_str("single-level.relay.test"));
        insert(&mut hmap, "+.wild.test", y_str("multi-level.relay.test"));
        insert(&mut hmap, "direct.wild.test", y_str("127.0.0.1"));
        let table = HostAliasTable::from_hosts_mapping(&hmap);

        assert_eq!(
            table.resolve_domain_alias("ls4276qn58.feishupkg.net").as_deref(),
            Some("lg5942pw83.larkenterprise.net")
        );
        assert_eq!(
            table.resolve_domain_alias("hop1.example.test").as_deref(),
            Some("final.relay.test")
        );
        assert_eq!(
            table.resolve_domain_alias("cyc-a.test").as_deref(),
            Some("cyc-b.test")
        );
        assert_eq!(
            table.resolve_domain_alias("foo.wild.test").as_deref(),
            Some("single-level.relay.test")
        );
        assert_eq!(
            table.resolve_domain_alias("a.b.wild.test").as_deref(),
            Some("multi-level.relay.test")
        );
        assert_eq!(
            table.resolve_domain_alias("direct.wild.test"),
            None,
            "exact literal-IP host must override wildcard alias and stay native"
        );

        let sub_yaml = r#"hosts:
  ls4276qn58.feishupkg.net: lg5942pw83.larkenterprise.net
  trojan-alias.example.net: real-trojan.relay.net
  vmess-alias.example.net: real-vmess.relay.net
  ip-alias.example.net: 127.0.0.1
proxies:
  - name: "🇭🇰 HK SS Obfs"
    type: ss
    server: ls4276qn58.feishupkg.net
    port: 12022
    cipher: aes-128-gcm
    password: pass
    plugin: obfs
    plugin-opts:
      mode: http
      host: 87e97033f6f7.microsoft.com
    udp: true
  - name: "🇯🇵 JP Trojan Implicit SNI"
    type: trojan
    server: trojan-alias.example.net
    port: 443
    password: pass
  - name: "🇸🇬 SG Trojan Explicit SNI"
    type: trojan
    server: trojan-alias.example.net
    port: 443
    password: pass
    sni: custom-sni.example.org
  - name: "🇺🇸 US VMess WS TLS"
    type: vmess
    server: vmess-alias.example.net
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    alterId: 0
    cipher: auto
    tls: true
    network: ws
    ws-opts:
      path: /ws
  - name: "🇬🇧 UK Literal IP Host"
    type: ss
    server: ip-alias.example.net
    port: 10001
    cipher: aes-128-gcm
    password: pass
proxy-groups:
  - name: "TAGSS"
    type: select
    proxies:
      - "🇭🇰 HK SS Obfs"
      - "🇯🇵 JP Trojan Implicit SNI"
      - "🇸🇬 SG Trojan Explicit SNI"
      - "🇺🇸 US VMess WS TLS"
      - "🇬🇧 UK Literal IP Host"
rules:
  - MATCH,TAGSS
"#;
        let sub_id = "sub-tagmeta-test";
        let orig_path = tmp.join("providers").join(format!("{}.yaml", sub_id));
        let resolved_path = tmp.join("providers").join(format!("{}.resolved.yaml", sub_id));
        fs::write(&orig_path, sub_yaml).unwrap();

        let mut cfg = AppConfig::default();
        cfg.subscriptions.push(Subscription {
            id: sub_id.into(),
            name: "TAGMeta".into(),
            kind: "file".into(),
            url: orig_path.display().to_string(),
            role: "primary".into(),
            enabled: true,
            interval: 86400,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });

        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../src-tauri/binaries")
            .join(crate::mihomo::MihomoManager::target_sidecar_name());

        // 1. Mode A (multi-sub merge): emits `.resolved.yaml` and preserves original file untouched
        cfg.settings.use_client_rules = true;
        let mode_a_yaml = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let mode_a_doc: Value = serde_yaml::from_str(&mode_a_yaml).unwrap();
        assert_eq!(
            mode_a_doc["proxy-providers"][sub_id]["path"].as_str(),
            Some("./providers/sub-tagmeta-test.resolved.yaml")
        );
        assert!(resolved_path.is_file(), "derived .resolved.yaml must be created");
        assert_eq!(
            fs::read_to_string(&orig_path).unwrap(),
            sub_yaml,
            "original cached subscription YAML must never be mutated"
        );

        let derived_doc: Value =
            serde_yaml::from_str(&fs::read_to_string(&resolved_path).unwrap()).unwrap();
        let proxies = derived_doc["proxies"].as_sequence().unwrap();
        assert_eq!(proxies[0]["server"].as_str(), Some("lg5942pw83.larkenterprise.net"));
        assert_eq!(
            proxies[0]["plugin-opts"]["host"].as_str(),
            Some("87e97033f6f7.microsoft.com")
        );
        assert!(proxies[0].get("sni").is_none());

        assert_eq!(proxies[1]["server"].as_str(), Some("real-trojan.relay.net"));
        assert_eq!(proxies[1]["sni"].as_str(), Some("trojan-alias.example.net"));

        assert_eq!(proxies[2]["server"].as_str(), Some("real-trojan.relay.net"));
        assert_eq!(proxies[2]["sni"].as_str(), Some("custom-sni.example.org"));

        assert_eq!(proxies[3]["server"].as_str(), Some("real-vmess.relay.net"));
        assert_eq!(proxies[3]["servername"].as_str(), Some("vmess-alias.example.net"));
        assert_eq!(
            proxies[3]["ws-opts"]["headers"]["Host"].as_str(),
            Some("vmess-alias.example.net")
        );

        assert_eq!(
            proxies[4]["server"].as_str(),
            Some("ip-alias.example.net"),
            "literal-IP hosts entry must remain unchanged for native Mihomo resolution"
        );

        let mode_a_cfg_path = tmp.join("mode_a.yaml");
        fs::write(&mode_a_cfg_path, &mode_a_yaml).unwrap();
        let check_a = std::process::Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&mode_a_cfg_path)
            .output()
            .expect("mihomo -t Mode A failed");
        assert!(
            check_a.status.success(),
            "Mode A mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check_a.stdout),
            String::from_utf8_lossy(&check_a.stderr)
        );

        // 2. Mode B (single-sub exclusive): expands inline proxies in memory and validates with mihomo -t
        cfg.settings.use_client_rules = false;
        cfg.settings.active_single_sub_id = Some(sub_id.into());
        let mode_b_yaml = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let mode_b_doc: Value = serde_yaml::from_str(&mode_b_yaml).unwrap();
        let b_proxies = mode_b_doc["proxies"].as_sequence().unwrap();
        assert_eq!(b_proxies[0]["server"].as_str(), Some("lg5942pw83.larkenterprise.net"));
        assert_eq!(b_proxies[1]["server"].as_str(), Some("real-trojan.relay.net"));
        assert_eq!(b_proxies[1]["sni"].as_str(), Some("trojan-alias.example.net"));
        assert_eq!(b_proxies[4]["server"].as_str(), Some("ip-alias.example.net"));

        let mode_b_cfg_path = tmp.join("mode_b.yaml");
        fs::write(&mode_b_cfg_path, &mode_b_yaml).unwrap();
        let check_b = std::process::Command::new(&bin)
            .args(["-t", "-d"])
            .arg(&tmp)
            .arg("-f")
            .arg(&mode_b_cfg_path)
            .output()
            .expect("mihomo -t Mode B failed");
        assert!(
            check_b.status.success(),
            "Mode B mihomo -t failed:\n{}\n{}",
            String::from_utf8_lossy(&check_b.stdout),
            String::from_utf8_lossy(&check_b.stderr)
        );

        // 3. Removing domain aliases from subscription cleans up stale `.resolved.yaml`
        cfg.settings.use_client_rules = true;
        fs::write(
            &orig_path,
            "proxies:\n  - {name: 'HK-Plain', type: ss, server: 1.1.1.1, port: 443, cipher: aes-128-gcm, password: p}\n",
        )
        .unwrap();
        let plain_yaml = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let plain_doc: Value = serde_yaml::from_str(&plain_yaml).unwrap();
        assert_eq!(
            plain_doc["proxy-providers"][sub_id]["path"].as_str(),
            Some("./providers/sub-tagmeta-test.yaml")
        );
        assert!(
            !resolved_path.exists(),
            "stale .resolved.yaml must be deleted when subscription no longer uses domain aliases"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn hosts_alias_dry_run_and_override_edge_cases_do_not_mutate_live_files() {
        let tmp = std::env::temp_dir().join(format!(
            "kaze-hosts-dryrun-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(tmp.join("providers")).unwrap();

        let sub_yaml = r#"hosts:
  alias.feishupkg.net: real.larkenterprise.net
  seq-alias.example.net:
    - "domain:seq-real.relay.net"
  multi-ip.example.net:
    - "1.2.3.4"
    - "5.6.7.8"
proxies:
  - name: "🇭🇰 HK SS"
    type: ss
    server: alias.feishupkg.net
    port: 12022
    cipher: aes-128-gcm
    password: pass
  - name: "🇯🇵 JP Trojan WS"
    type: trojan
    server: seq-alias.example.net
    port: 443
    password: pass
    network: ws
    ws-opts:
      path: /t-ws
  - name: "🇬🇧 UK Multi IP"
    type: ss
    server: multi-ip.example.net
    port: 10001
    cipher: aes-128-gcm
    password: pass
"#;
        let sub_id = "sub-dryrun-test";
        let orig_path = tmp.join("providers").join(format!("{}.yaml", sub_id));
        let resolved_path = tmp
            .join("providers")
            .join(format!("{}.resolved.yaml", sub_id));
        fs::write(&orig_path, sub_yaml).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.use_client_rules = true;
        cfg.subscriptions.push(Subscription {
            id: sub_id.into(),
            name: "DryRunSub".into(),
            kind: "file".into(),
            url: orig_path.display().to_string(),
            role: "primary".into(),
            enabled: true,
            interval: 86400,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });

        // 1. Read-only preview before live generation must NOT create `.resolved.yaml` on disk
        let preview_yaml = generate_mihomo_yaml_readonly(&cfg, &tmp).unwrap();
        let preview_doc: Value = serde_yaml::from_str(&preview_yaml).unwrap();
        assert_eq!(
            preview_doc["proxy-providers"][sub_id]["path"].as_str(),
            Some("./providers/sub-dryrun-test.resolved.yaml")
        );
        assert!(
            !resolved_path.exists(),
            "readonly preview must never write derived provider files to disk"
        );

        // 2. Live generation creates `.resolved.yaml`, expands sequence domain alias + trojan WS Host, keeps multi-IP intact
        let _ = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        assert!(resolved_path.is_file());
        let live_before = fs::read_to_string(&resolved_path).unwrap();
        let derived_doc: Value = serde_yaml::from_str(&live_before).unwrap();
        let proxies = derived_doc["proxies"].as_sequence().unwrap();
        assert_eq!(proxies[0]["server"].as_str(), Some("real.larkenterprise.net"));
        assert_eq!(proxies[1]["server"].as_str(), Some("seq-real.relay.net"));
        assert_eq!(proxies[1]["sni"].as_str(), Some("seq-alias.example.net"));
        assert_eq!(
            proxies[1]["ws-opts"]["headers"]["Host"].as_str(),
            Some("seq-alias.example.net")
        );
        assert_eq!(
            proxies[2]["server"].as_str(),
            Some("multi-ip.example.net"),
            "multi-IP hosts sequence must remain untouched"
        );

        // 3. Dry-run validate_override_with_core_in_dir with `hosts: null` and with overriding `hosts:` must NOT mutate or delete live `.resolved.yaml`
        let res_clear = crate::override_yaml::validate_override_with_core_in_dir(
            &cfg,
            "hosts: null\n",
            true,
            &tmp,
        )
        .await;
        assert!(res_clear.valid, "hosts: null dry-run should validate cleanly: {:?}", res_clear);
        assert_eq!(
            fs::read_to_string(&resolved_path).unwrap(),
            live_before,
            "validate_override_with_core_in_dir(hosts: null) must not delete or alter live .resolved.yaml"
        );

        let res_override = crate::override_yaml::validate_override_with_core_in_dir(
            &cfg,
            "hosts:\n  alias.feishupkg.net: draft-only.relay.net\n",
            true,
            &tmp,
        )
        .await;
        assert!(
            res_override.valid,
            "draft hosts override dry-run should validate cleanly: {:?}",
            res_override
        );
        assert_eq!(
            fs::read_to_string(&resolved_path).unwrap(),
            live_before,
            "validate_global_override with draft hosts must not overwrite live .resolved.yaml"
        );
        // Ensure zero leftover `.override-check-*` temp files remain
        let leftover: Vec<_> = fs::read_dir(tmp.join("providers"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".override-check-"))
            .collect();
        assert!(leftover.is_empty(), "temp validation derived files must be cleaned up");

        // 4. Saving `hosts: null` in live global_override clears expansion and removes `.resolved.yaml`
        let mut cleared_cfg = cfg.clone();
        cleared_cfg.global_override = crate::models::GlobalOverrideConfig {
            enabled: true,
            yaml: "hosts: null\n".to_string(),
        };
        let cleared_yaml = generate_mihomo_yaml(&cleared_cfg, &tmp).unwrap();
        let cleared_doc: Value = serde_yaml::from_str(&cleared_yaml).unwrap();
        assert_eq!(
            cleared_doc["proxy-providers"][sub_id]["path"].as_str(),
            Some("./providers/sub-dryrun-test.yaml")
        );
        assert!(
            !resolved_path.exists(),
            "live hosts: null override must clear stale .resolved.yaml"
        );

        // 5. Re-enable live, then disable subscription -> stale `.resolved.yaml` must be pruned
        let _ = generate_mihomo_yaml(&cfg, &tmp).unwrap();
        assert!(resolved_path.is_file());
        let mut disabled_cfg = cfg.clone();
        disabled_cfg.subscriptions[0].enabled = false;
        let _ = generate_mihomo_yaml(&disabled_cfg, &tmp).unwrap();
        assert!(
            !resolved_path.exists(),
            "disabling subscription must prune stale .resolved.yaml on live config generation"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
