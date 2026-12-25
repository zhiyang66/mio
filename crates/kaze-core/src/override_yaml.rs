use crate::config_gen::{PROBE_GROUP_NAME, PROBE_LISTENER_NAME};
use crate::mihomo::MihomoManager;
use crate::models::{AppConfig, GlobalOverrideConfig, GlobalOverrideValidationResult};
use crate::store;
use anyhow::{anyhow, bail, Context, Result};
use serde_yaml::{Mapping, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

const MAX_OVERRIDE_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Default)]
pub struct OverrideApplyReport {
    pub applied_keys: Vec<String>,
    pub warnings: Vec<String>,
}

fn y_str(s: &str) -> Value {
    Value::String(s.to_string())
}

/// Rejects YAML anchors/aliases/merge keys (`&anchor`, `*alias`, `<<:`) to prevent YAML Billion-Laughs OOM bombs.
fn reject_yaml_aliases(raw_yaml: &str) -> Result<()> {
    for (idx, line) in raw_yaml.lines().enumerate() {
        let mut in_single = false;
        let mut in_double = false;
        let mut escaped = false;
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if in_single {
                if b == b'\'' {
                    in_single = false;
                }
                i += 1;
                continue;
            }
            if in_double {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_double = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'#' => break,
                b'<' if i + 2 < bytes.len() && bytes[i + 1] == b'<' && bytes[i + 2] == b':' => {
                    bail!(
                        "第 {} 行包含 YAML 合并键 `<<:`（出于防内存放大攻击安全策略，全局覆写禁用锚点与别名）",
                        idx + 1
                    );
                }
                b'&' | b'*' => {
                    let prev_ok = i == 0
                        || matches!(bytes[i - 1], b' ' | b'\t' | b':' | b'-' | b'[' | b'{' | b',');
                    let next_ident = bytes
                        .get(i + 1)
                        .map(|n| n.is_ascii_alphanumeric() || *n == b'_' || *n == b'-')
                        .unwrap_or(false);
                    if prev_ok && next_ident {
                        bail!(
                            "第 {} 行包含 YAML 锚点/别名语法（出于防内存放大攻击安全策略，全局覆写禁用 &/* 别名展开）",
                            idx + 1
                        );
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    Ok(())
}

/// Parses user global override YAML. Empty or comment-only content returns `Ok(None)`.
pub fn parse_override_mapping(raw_yaml: &str) -> Result<Option<Mapping>> {
    if raw_yaml.len() > MAX_OVERRIDE_BYTES {
        bail!("全局覆写 YAML 过大（最大支持 512 KB）");
    }
    let trimmed = raw_yaml.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    reject_yaml_aliases(trimmed)?;
    let parsed: Value =
        serde_yaml::from_str(trimmed).map_err(|e| anyhow!("YAML 语法解析失败：{}", e))?;
    match parsed {
        Value::Null => Ok(None),
        Value::Mapping(m) => Ok(Some(m)),
        _ => bail!("全局覆写 YAML 根节点必须是键值对映射（Mapping），不能是纯数组或标量"),
    }
}

fn deep_merge_mapping(target: &mut Mapping, patch: Mapping) {
    for (k, v) in patch {
        match v {
            Value::Null => {
                target.remove(&k);
            }
            Value::Mapping(patch_map) => {
                if let Some(Value::Mapping(existing_map)) = target.get_mut(&k) {
                    deep_merge_mapping(existing_map, patch_map);
                } else {
                    let mut fresh = Mapping::new();
                    deep_merge_mapping(&mut fresh, patch_map);
                    target.insert(k, Value::Mapping(fresh));
                }
            }
            other => {
                target.insert(k, other);
            }
        }
    }
}

fn normalize_rule_key(v: &Value) -> Option<String> {
    v.as_str().map(|s| {
        s.split(',')
            .map(|p| p.trim())
            .collect::<Vec<_>>()
            .join(",")
            .to_ascii_lowercase()
    })
}

fn is_match_rule(v: &Value) -> bool {
    v.as_str()
        .map(|s| s.trim().to_ascii_uppercase().starts_with("MATCH,"))
        .unwrap_or(false)
}

fn filter_reserved_named_items(
    items: Vec<Value>,
    reserved_exact: &str,
    reserved_prefix: Option<&str>,
    field_label: &str,
    warnings: &mut Vec<String>,
) -> Vec<Value> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let name_opt = item
            .as_mapping()
            .and_then(|m| m.get(&y_str("name")))
            .and_then(|n| n.as_str());
        let is_reserved = name_opt
            .map(|s| {
                s == reserved_exact
                    || reserved_prefix.map(|p| s.starts_with(p)).unwrap_or(false)
            })
            .unwrap_or(false);
        if is_reserved {
            warnings.push(format!(
                "已忽略 {} 中的内部保留项 `{}`",
                field_label,
                name_opt.unwrap_or(reserved_exact)
            ));
        } else {
            out.push(item);
        }
    }
    out
}

const PROTECTED_CONTROL_KEYS: &[&str] = &[
    "external-controller",
    "secret",
    "external-controller-tls",
    "external-controller-unix",
    "external-controller-pipe",
    "external-controller-cors",
];

/// Applies Mio Global YAML Override onto a generated Mihomo YAML root mapping.
pub fn apply_global_override(root: &mut Mapping, raw_yaml: &str) -> Result<OverrideApplyReport> {
    let mut report = OverrideApplyReport::default();
    let Some(mut patch) = parse_override_mapping(raw_yaml)? else {
        return Ok(report);
    };

    let protected_snapshots: Vec<(&str, Option<Value>)> = PROTECTED_CONTROL_KEYS
        .iter()
        .map(|k| (*k, root.get(&y_str(k)).cloned()))
        .collect();

    for key_name in PROTECTED_CONTROL_KEYS {
        if patch.remove(&y_str(key_name)).is_some() {
            report.warnings.push(format!(
                "已忽略受保护控制字段 `{}`（由 Mio 设置统一托管，防止控制面板失联或越权暴露）",
                key_name
            ));
        }
    }

    // Extract special sequence operators so Mihomo receives clean standard YAML
    let prepend_rules = patch.remove(&y_str("prepend-rules"));
    let append_rules = patch.remove(&y_str("append-rules"));
    let prepend_proxies = patch.remove(&y_str("prepend-proxies"));
    let append_proxies = patch.remove(&y_str("append-proxies"));
    let prepend_groups = patch.remove(&y_str("prepend-proxy-groups"));
    let append_groups = patch.remove(&y_str("append-proxy-groups"));
    let append_fake_ip = patch.remove(&y_str("append-fake-ip-filter"));

    if let Some(val) = patch.remove(&y_str("listeners")) {
        match val {
            Value::Null => {
                patch.insert(y_str("listeners"), Value::Null);
            }
            Value::Sequence(seq) => {
                let cleaned = filter_reserved_named_items(
                    seq,
                    PROBE_LISTENER_NAME,
                    None,
                    "listeners",
                    &mut report.warnings,
                );
                patch.insert(y_str("listeners"), Value::Sequence(cleaned));
            }
            _ => bail!("`listeners` 必须是数组（Sequence）或 null"),
        }
    }
    if let Some(val) = patch.remove(&y_str("proxy-groups")) {
        match val {
            Value::Null => {
                patch.insert(y_str("proxy-groups"), Value::Null);
            }
            Value::Sequence(seq) => {
                let cleaned = filter_reserved_named_items(
                    seq,
                    PROBE_GROUP_NAME,
                    Some("__MioRelay_"),
                    "proxy-groups",
                    &mut report.warnings,
                );
                patch.insert(y_str("proxy-groups"), Value::Sequence(cleaned));
            }
            _ => bail!("`proxy-groups` 必须是策略组数组（Sequence）或 null"),
        }
    }

    // Record top-level keys that will be applied
    for k in patch.keys() {
        if let Some(ks) = k.as_str() {
            report.applied_keys.push(ks.to_string());
        }
    }

    // 1. Deep-merge standard Mihomo keys
    deep_merge_mapping(root, patch);

    // 2. Apply prepend-proxies / append-proxies
    if let Some(val) = prepend_proxies {
        let Value::Sequence(items) = val else {
            bail!("`prepend-proxies` 必须是节点数组（Sequence）");
        };
        report.applied_keys.push("prepend-proxies".to_string());
        let mut existing = root
            .get(&y_str("proxies"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        let mut next = items;
        next.append(&mut existing);
        root.insert(y_str("proxies"), Value::Sequence(next));
    }
    if let Some(val) = append_proxies {
        let Value::Sequence(mut items) = val else {
            bail!("`append-proxies` 必须是节点数组（Sequence）");
        };
        report.applied_keys.push("append-proxies".to_string());
        let mut existing = root
            .get(&y_str("proxies"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        existing.append(&mut items);
        root.insert(y_str("proxies"), Value::Sequence(existing));
    }

    // 3. Apply prepend-proxy-groups / append-proxy-groups
    if let Some(val) = prepend_groups {
        let Value::Sequence(items) = val else {
            bail!("`prepend-proxy-groups` 必须是策略组数组（Sequence）");
        };
        report.applied_keys.push("prepend-proxy-groups".to_string());
        let cleaned = filter_reserved_named_items(
            items,
            PROBE_GROUP_NAME,
            Some("__MioRelay_"),
            "prepend-proxy-groups",
            &mut report.warnings,
        );
        let mut existing = root
            .get(&y_str("proxy-groups"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        let mut next = cleaned;
        next.append(&mut existing);
        root.insert(y_str("proxy-groups"), Value::Sequence(next));
    }
    if let Some(val) = append_groups {
        let Value::Sequence(items) = val else {
            bail!("`append-proxy-groups` 必须是策略组数组（Sequence）");
        };
        report.applied_keys.push("append-proxy-groups".to_string());
        let mut cleaned = filter_reserved_named_items(
            items,
            PROBE_GROUP_NAME,
            Some("__MioRelay_"),
            "append-proxy-groups",
            &mut report.warnings,
        );
        let mut existing = root
            .get(&y_str("proxy-groups"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        existing.append(&mut cleaned);
        root.insert(y_str("proxy-groups"), Value::Sequence(existing));
    }

    // 4. Apply prepend-rules / append-rules
    if let Some(val) = prepend_rules {
        let Value::Sequence(items) = val else {
            bail!("`prepend-rules` 必须是规则字符串数组（Sequence）");
        };
        for item in &items {
            if !item.is_string() {
                bail!("`prepend-rules` 的每一项都必须是字符串（如 DOMAIN-SUFFIX,example.com,DIRECT）");
            }
        }
        report.applied_keys.push("prepend-rules".to_string());
        let existing = root
            .get(&y_str("rules"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        let mut seen: HashSet<String> = HashSet::new();
        let mut next = Vec::with_capacity(items.len() + existing.len());
        for item in items.into_iter().chain(existing.into_iter()) {
            if let Some(key) = normalize_rule_key(&item) {
                if !seen.insert(key) {
                    continue;
                }
            }
            next.push(item);
        }
        root.insert(y_str("rules"), Value::Sequence(next));
    }
    if let Some(val) = append_rules {
        let Value::Sequence(items) = val else {
            bail!("`append-rules` 必须是规则字符串数组（Sequence）");
        };
        for item in &items {
            if !item.is_string() {
                bail!("`append-rules` 的每一项都必须是字符串（如 DOMAIN-SUFFIX,example.com,DIRECT）");
            }
        }
        report.applied_keys.push("append-rules".to_string());
        let mut existing = root
            .get(&y_str("rules"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();
        let mut seen: HashSet<String> = existing
            .iter()
            .filter_map(normalize_rule_key)
            .collect();
        let deduped: Vec<Value> = items
            .into_iter()
            .filter(|item| {
                normalize_rule_key(item)
                    .map(|k| seen.insert(k))
                    .unwrap_or(true)
            })
            .collect();

        // Insert right before trailing MATCH,... so appended rules actually take effect
        if let Some(match_idx) = existing.iter().rposition(is_match_rule) {
            let tail = existing.split_off(match_idx);
            existing.extend(deduped);
            existing.extend(tail);
        } else {
            existing.extend(deduped);
        }
        root.insert(y_str("rules"), Value::Sequence(existing));
    }

    // 5. Apply append-fake-ip-filter into dns.fake-ip-filter
    if let Some(val) = append_fake_ip {
        let Value::Sequence(items) = val else {
            bail!("`append-fake-ip-filter` 必须是域名模式字符串数组（Sequence）");
        };
        for item in &items {
            if !item.is_string() {
                bail!("`append-fake-ip-filter` 的每一项都必须是字符串（如 +.lan 或 +.corp.local）");
            }
        }
        report.applied_keys.push("append-fake-ip-filter".to_string());
        let dns_entry = root
            .entry(y_str("dns"))
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        if let Value::Mapping(dns_map) = dns_entry {
            let mut existing = dns_map
                .get(&y_str("fake-ip-filter"))
                .and_then(|v| v.as_sequence())
                .cloned()
                .unwrap_or_default();
            let mut seen: HashSet<String> = existing
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_ascii_lowercase()))
                .collect();
            for item in items {
                if let Some(s) = item.as_str() {
                    let norm = s.trim().to_ascii_lowercase();
                    if !norm.is_empty() && seen.insert(norm) {
                        existing.push(y_str(s.trim()));
                    }
                }
            }
            dns_map.insert(y_str("fake-ip-filter"), Value::Sequence(existing));
        }
    }

    for (k, orig) in protected_snapshots {
        if let Some(val) = orig {
            root.insert(y_str(k), val);
        } else {
            root.remove(&y_str(k));
        }
    }

    reconcile_override_group_providers(root, &mut report.warnings);

    Ok(report)
}

/// Reconciles `proxy-groups[].use` references after applying global overrides so that
/// disabling/deleting subscriptions or switching to single-subscription exclusive mode
/// (where nodes live in top-level `proxies:` instead of `proxy-providers:`) never causes
/// Mihomo reload/startup failures (`'sub-xxxx' not found`).
fn reconcile_override_group_providers(root: &mut Mapping, warnings: &mut Vec<String>) {
    let live_providers: HashSet<String> = root
        .get(&y_str("proxy-providers"))
        .and_then(|v| v.as_mapping())
        .map(|m| {
            m.keys()
                .filter_map(|k| k.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let top_proxies = collect_top_level_proxy_names(root);

    let Some(Value::Sequence(groups)) = root.get_mut(&y_str("proxy-groups")) else {
        return;
    };

    for g in groups.iter_mut() {
        let Some(gm) = g.as_mapping_mut() else {
            continue;
        };
        let Some(Value::Sequence(use_seq)) = gm.get(&y_str("use")).cloned() else {
            continue;
        };

        let mut valid_uses: Vec<Value> = Vec::new();
        let mut missing_uses: Vec<String> = Vec::new();
        for item in &use_seq {
            match item.as_str() {
                Some(name) if live_providers.contains(name) => valid_uses.push(item.clone()),
                Some(name) => missing_uses.push(name.to_string()),
                None => valid_uses.push(item.clone()),
            }
        }

        if missing_uses.is_empty() {
            continue;
        }

        let gname = gm
            .get(&y_str("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("未命名策略组")
            .to_string();

        if !valid_uses.is_empty() {
            gm.insert(y_str("use"), Value::Sequence(valid_uses));
            warnings.push(format!(
                "策略组「{}」引用的订阅源 [{}] 当前未启用或不存在，已自动忽略并保留其余有效订阅源",
                gname,
                missing_uses.join(", ")
            ));
            continue;
        }

        // All referenced providers are absent (e.g. single-sub exclusive mode or all subs disabled)
        gm.remove(&y_str("use"));

        let existing_proxies: Vec<Value> = gm
            .get(&y_str("proxies"))
            .and_then(|v| v.as_sequence())
            .cloned()
            .unwrap_or_default();

        let has_include_all = gm
            .get(&y_str("include-all"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || gm
                .get(&y_str("include-all-proxies"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            || gm
                .get(&y_str("include-all-providers"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

        if !top_proxies.is_empty() {
            let filter_raw = gm
                .get(&y_str("filter"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let filter_parsed = match filter_raw {
                Some(pat) => match regex::Regex::new(pat) {
                    Ok(re) => Ok(Some(re)),
                    Err(e) => {
                        warnings.push(format!(
                            "策略组「{}」的 filter 正则无效（{}），跳过顶层节点匹配",
                            gname, e
                        ));
                        Err(())
                    }
                },
                None => Ok(None),
            };
            let exclude_raw = gm
                .get(&y_str("exclude-filter"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let exclude_re = match exclude_raw {
                Some(pat) => match regex::Regex::new(pat) {
                    Ok(re) => Some(re),
                    Err(e) => {
                        warnings.push(format!(
                            "策略组「{}」的 exclude-filter 正则无效（{}），已忽略排除条件",
                            gname, e
                        ));
                        None
                    }
                },
                None => None,
            };

            let matched: Vec<Value> = match filter_parsed {
                Ok(filter_re) => top_proxies
                    .iter()
                    .filter(|name| {
                        filter_re
                            .as_ref()
                            .map(|re| re.is_match(name))
                            .unwrap_or(true)
                            && !exclude_re
                                .as_ref()
                                .map(|re| re.is_match(name))
                                .unwrap_or(false)
                    })
                    .map(|name| y_str(name))
                    .collect(),
                Err(()) => Vec::new(),
            };

            if !matched.is_empty() {
                let count = matched.len();
                let mut merged = existing_proxies.clone();
                let mut seen_names: HashSet<String> = merged
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect();
                for m in matched {
                    if let Some(s) = m.as_str() {
                        if seen_names.insert(s.to_string()) {
                            merged.push(m);
                        }
                    }
                }
                gm.insert(y_str("proxies"), Value::Sequence(merged));
                if !has_include_all {
                    gm.remove(&y_str("filter"));
                    gm.remove(&y_str("exclude-filter"));
                }
                warnings.push(format!(
                    "兼容模式：策略组「{}」引用的订阅源 [{}] 当前未加载，已按筛选条件自动匹配到 {} 个顶层节点",
                    gname,
                    missing_uses.join(", "),
                    count
                ));
                continue;
            }
        }

        if existing_proxies.is_empty() {
            gm.insert(y_str("proxies"), Value::Sequence(vec![y_str("DIRECT")]));
            if !has_include_all {
                gm.remove(&y_str("filter"));
                gm.remove(&y_str("exclude-filter"));
            }
            warnings.push(format!(
                "策略组「{}」引用的订阅源 [{}] 均未启用且无匹配节点，已自动兜底为 DIRECT 防止内核启动失败",
                gname,
                missing_uses.join(", ")
            ));
        } else {
            if !has_include_all {
                gm.remove(&y_str("filter"));
                gm.remove(&y_str("exclude-filter"));
            }
            warnings.push(format!(
                "策略组「{}」引用的订阅源 [{}] 当前未启用，已自动移除无效 use 引用并保留现有 proxies",
                gname,
                missing_uses.join(", ")
            ));
        }
    }
}

/// Collects names of top-level `proxies` entries in a Mihomo YAML mapping.
pub fn collect_top_level_proxy_names(root: &Mapping) -> Vec<String> {
    root.get(&y_str("proxies"))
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
        .unwrap_or_default()
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ('@'..='~').contains(&ch) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn summarize_mihomo_test_error(stdout: &str, stderr: &str) -> String {
    let combined = format!("{}\n{}", strip_ansi(stderr), strip_ansi(stdout));
    let mut err_lines: Vec<String> = combined
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            lower.contains("level=error")
                || lower.contains("level=fatal")
                || lower.contains("erro")
                || lower.contains("fata")
                || lower.contains("failed")
                || lower.contains("error")
        })
        .map(|l| l.to_string())
        .collect();
    if err_lines.is_empty() {
        err_lines = combined
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .take(8)
            .collect();
    }
    if err_lines.is_empty() {
        "mihomo -t 校验未通过，请检查覆写 YAML 字段与引用名称是否正确".to_string()
    } else {
        err_lines.into_iter().take(6).collect::<Vec<_>>().join("\n")
    }
}

/// Validates global override YAML (syntax + merge structure + real `mihomo -t` check when core binary exists).
pub async fn validate_override_with_core(
    cfg: &AppConfig,
    raw_yaml: &str,
    enabled: bool,
) -> GlobalOverrideValidationResult {
    let runtime_dir = store::runtime_dir();
    let _ = store::ensure_dirs();
    validate_override_with_core_in_dir(cfg, raw_yaml, enabled, &runtime_dir).await
}

pub async fn validate_override_with_core_in_dir(
    cfg: &AppConfig,
    raw_yaml: &str,
    _enabled: bool,
    runtime_dir: &Path,
) -> GlobalOverrideValidationResult {
    // 1. Basic YAML syntax & root mapping validation
    match parse_override_mapping(raw_yaml) {
        Err(e) => {
            return GlobalOverrideValidationResult {
                valid: false,
                core_checked: false,
                message: "YAML 语法或结构不合法".to_string(),
                warnings: Vec::new(),
                applied_keys: Vec::new(),
                error_detail: Some(e.to_string()),
            };
        }
        Ok(None) => {
            return GlobalOverrideValidationResult {
                valid: true,
                core_checked: false,
                message: "覆写内容为空（将按 Mio 默认配置生效）".to_string(),
                warnings: Vec::new(),
                applied_keys: Vec::new(),
                error_detail: None,
            };
        }
        Ok(Some(_)) => {}
    }

    // 2. Dry-run full Mio YAML generation with override enabled using isolated temporary derived
    // provider paths so live `providers/<id>.resolved.yaml` files are never mutated or deleted.
    let mut candidate = cfg.clone();
    candidate.global_override = GlobalOverrideConfig {
        enabled: true,
        yaml: raw_yaml.to_string(),
    };

    let _ = std::fs::create_dir_all(runtime_dir);

    let check_tag = Uuid::new_v4().simple().to_string();
    let (merged_yaml, mut report, temp_derived_paths) =
        match crate::config_gen::generate_mihomo_yaml_for_validation(
            &candidate,
            runtime_dir,
            &check_tag,
        ) {
            Ok(triple) => triple,
            Err(e) => {
                return GlobalOverrideValidationResult {
                    valid: false,
                    core_checked: false,
                    message: "合并覆写配置失败".to_string(),
                    warnings: Vec::new(),
                    applied_keys: Vec::new(),
                    error_detail: Some(e.to_string()),
                };
            }
        };
    let mut temp_guard = TempFilesGuard(temp_derived_paths);

    // 3. Real `mihomo -t` verification if Mihomo binary is installed
    let Some(bin) = MihomoManager::find_binary() else {
        report
            .warnings
            .push("当前未检测到 Mihomo 内核二进制文件，仅完成了 YAML 语法与合并结构校验".to_string());
        return GlobalOverrideValidationResult {
            valid: true,
            core_checked: false,
            message: format!(
                "YAML 语法与合并结构校验通过（生效 {} 项）",
                report.applied_keys.len()
            ),
            warnings: report.warnings,
            applied_keys: report.applied_keys,
            error_detail: None,
        };
    };

    let tmp_path = runtime_dir.join(format!(".override-check-{}.yaml", check_tag));
    if let Err(e) = std::fs::write(&tmp_path, &merged_yaml)
        .with_context(|| format!("写入临时校验文件失败: {}", tmp_path.display()))
    {
        return GlobalOverrideValidationResult {
            valid: false,
            core_checked: false,
            message: "写入内核预检临时文件失败".to_string(),
            warnings: report.warnings,
            applied_keys: report.applied_keys,
            error_detail: Some(e.to_string()),
        };
    }
    temp_guard.0.push(tmp_path.clone());

    match run_mihomo_test(&bin, runtime_dir, &tmp_path).await {
        Ok(()) => GlobalOverrideValidationResult {
            valid: true,
            core_checked: true,
            message: format!(
                "Mihomo 内核预检 (`mihomo -t`) 通过，生效 {} 个覆写字段",
                report.applied_keys.len()
            ),
            warnings: report.warnings,
            applied_keys: report.applied_keys,
            error_detail: None,
        },
        Err(detail) => GlobalOverrideValidationResult {
            valid: false,
            core_checked: true,
            message: "Mihomo 内核预检 (`mihomo -t`) 未通过，请修正后再保存".to_string(),
            warnings: report.warnings,
            applied_keys: report.applied_keys,
            error_detail: Some(detail),
        },
    }
}

pub(crate) async fn check_provider_nodes(nodes: &Value) -> Result<(), String> {
    let Some(bin) = MihomoManager::find_binary() else {
        return Ok(());
    };
    // Filter out non-routable airport info nodes (e.g. "剩余流量..." with port: 0) before mihomo -t
    let info_re = regex::Regex::new(
        "(?i)traffic|expire|到期|剩余|剩余流量|已用流量|总流量|流量剩余|流量重置|流量[:：]|官网|重置|过期|套餐|更新订阅|订阅地址|电报群|交流群|通知群|官方群|群组|通知|维护|失联|网址|邀请",
    )
    .ok();
    let filtered_nodes = match nodes {
        Value::Sequence(seq) => {
            let kept: Vec<Value> = seq
                .iter()
                .filter(|p| {
                    let name = p
                        .as_mapping()
                        .and_then(|m| m.get(&Value::String("name".into())))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    !info_re.as_ref().map(|re| re.is_match(name)).unwrap_or(false)
                })
                .cloned()
                .collect();
            if kept.is_empty() {
                nodes.clone()
            } else {
                Value::Sequence(kept)
            }
        }
        _ => nodes.clone(),
    };

    // Validate proxy definitions without fetching unrelated rules or providers.
    let dir = store::runtime_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!(".nodes-check-{}.yaml", Uuid::new_v4().simple()));
    let _guard = TempFileGuard(path.clone());
    let mut root = Mapping::new();
    root.insert(Value::String("proxies".into()), filtered_nodes);
    let yaml = serde_yaml::to_string(&root).map_err(|e| e.to_string())?;
    std::fs::write(&path, yaml).map_err(|e| e.to_string())?;
    run_mihomo_test(&bin, &dir, &path)
        .await
        .map_err(|detail| format!("Mihomo 节点校验失败：{}", detail))
}

async fn run_mihomo_test(bin: &Path, runtime_dir: &Path, config_path: &Path) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.arg("-t")
        .arg("-d")
        .arg(runtime_dir)
        .arg("-f")
        .arg(config_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 mihomo -t 进程失败: {}", e))?;

    match tokio::time::timeout(Duration::from_secs(8), child.wait_with_output()).await {
        Ok(Ok(out)) if out.status.success() => Ok(()),
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(summarize_mihomo_test_error(&stdout, &stderr))
        }
        Ok(Err(e)) => Err(format!("等待 mihomo -t 执行失败: {}", e)),
        Err(_) => Err("mihomo -t 校验超时（超过 8 秒），请检查是否存在死循环或无效远程引用".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_root() -> Mapping {
        let yaml = r#"
mixed-port: 7897
external-controller: 127.0.0.1:19097
secret: mio-secret-orig
dns:
  enable: true
  enhanced-mode: fake-ip
  fake-ip-filter:
    - "*.lan"
  nameserver:
    - 223.5.5.5
rules:
  - DOMAIN-SUFFIX,local.dev,DIRECT
  - MATCH,Proxy 节点选择
"#;
        serde_yaml::from_str::<Mapping>(yaml).unwrap()
    }

    #[test]
    fn deep_merge_and_null_deletion_preserve_unspecified_fields() {
        let mut root = base_root();
        let patch = r#"
dns:
  nameserver:
    - https://dns.alidns.com/dns-query
  default-nameserver:
    - 223.5.5.5
hosts:
  nas.home: 192.168.1.10
"#;
        let report = apply_global_override(&mut root, patch).unwrap();
        assert!(report.warnings.is_empty());
        assert!(report.applied_keys.contains(&"dns".to_string()));
        assert!(report.applied_keys.contains(&"hosts".to_string()));

        let dns = root.get(&y_str("dns")).unwrap().as_mapping().unwrap();
        // Existing sibling keys preserved
        assert_eq!(dns.get(&y_str("enable")).unwrap().as_bool(), Some(true));
        assert_eq!(
            dns.get(&y_str("enhanced-mode")).unwrap().as_str(),
            Some("fake-ip")
        );
        // Updated & added keys applied
        assert_eq!(
            dns.get(&y_str("nameserver")).unwrap().as_sequence().unwrap()[0].as_str(),
            Some("https://dns.alidns.com/dns-query")
        );
        assert_eq!(
            dns.get(&y_str("default-nameserver")).unwrap().as_sequence().unwrap()[0].as_str(),
            Some("223.5.5.5")
        );
    }

    #[test]
    fn prepend_and_append_rules_respect_match_and_deduplicate() {
        let mut root = base_root();
        let patch = r#"
prepend-rules:
  - DOMAIN-SUFFIX,corp.internal,DIRECT
append-rules:
  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT
  - DOMAIN-SUFFIX,local.dev,DIRECT
append-fake-ip-filter:
  - "+.corp.internal"
  - "*.lan"
"#;
        let report = apply_global_override(&mut root, patch).unwrap();
        assert!(report.applied_keys.contains(&"prepend-rules".to_string()));
        assert!(report.applied_keys.contains(&"append-rules".to_string()));
        assert!(report.applied_keys.contains(&"append-fake-ip-filter".to_string()));

        // Special operator keys must NOT leak into final Mihomo YAML
        assert!(root.get(&y_str("prepend-rules")).is_none());
        assert!(root.get(&y_str("append-rules")).is_none());
        assert!(root.get(&y_str("append-fake-ip-filter")).is_none());

        let rules: Vec<&str> = root
            .get(&y_str("rules"))
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(rules[0], "DOMAIN-SUFFIX,corp.internal,DIRECT");
        assert_eq!(rules[1], "DOMAIN-SUFFIX,local.dev,DIRECT");
        assert_eq!(rules[2], "AND,((NETWORK,UDP),(DST-PORT,443)),REJECT");
        assert_eq!(rules[3], "MATCH,Proxy 节点选择");
        assert_eq!(rules.len(), 4);

        let fip: Vec<&str> = root
            .get(&y_str("dns"))
            .unwrap()
            .as_mapping()
            .unwrap()
            .get(&y_str("fake-ip-filter"))
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(fip, vec!["*.lan", "+.corp.internal"]);
    }

    #[test]
    fn protects_external_controller_secret_and_probe_group() {
        let mut root = base_root();
        let patch = r#"
external-controller: 0.0.0.0:9090
secret: hacked
prepend-proxy-groups:
  - name: __MioProbe
    type: select
    proxies: [DIRECT]
  - name: 自定义组
    type: select
    proxies: [DIRECT]
"#;
        let report = apply_global_override(&mut root, patch).unwrap();
        assert_eq!(
            root.get(&y_str("external-controller")).unwrap().as_str(),
            Some("127.0.0.1:19097")
        );
        assert_eq!(
            root.get(&y_str("secret")).unwrap().as_str(),
            Some("mio-secret-orig")
        );
        assert!(report.warnings.len() >= 3);

        let groups = root.get(&y_str("proxy-groups")).unwrap().as_sequence().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(
            groups[0].as_mapping().unwrap().get(&y_str("name")).unwrap().as_str(),
            Some("自定义组")
        );
    }

    #[test]
    fn rejects_non_mapping_root_and_bad_operator_types() {
        assert!(parse_override_mapping("- a\n- b").is_err());
        assert!(parse_override_mapping("").unwrap().is_none());
        assert!(parse_override_mapping("# only comments").unwrap().is_none());

        let mut root = base_root();
        assert!(apply_global_override(&mut root, "prepend-rules: not-a-list").is_err());
        assert!(parse_override_mapping("a: &bomb [1, 2]\nb: [*bomb, *bomb]").is_err());
        assert!(apply_global_override(&mut root, "proxy-groups: {}").is_err());
    }

    #[tokio::test]
    async fn validate_override_runs_real_mihomo_check_when_binary_available() {
        let tmp = std::env::temp_dir().join(format!("kaze-ov-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();

        let mut cfg = AppConfig::default();
        cfg.proxy_groups = crate::models::default_proxy_groups();

        let valid_res = validate_override_with_core_in_dir(
            &cfg,
            "hosts:\n  nas.home: 192.168.1.10\nprepend-rules:\n  - DOMAIN-SUFFIX,corp.local,DIRECT\n",
            true,
            &tmp,
        )
        .await;
        assert!(valid_res.valid, "expected valid override: {:?}", valid_res);

        // Invalid syntax must fail even without binary
        let syntax_bad = validate_override_with_core_in_dir(&cfg, "dns: [unclosed", true, &tmp).await;
        assert!(!syntax_bad.valid);

        // If local mihomo binary exists, verify semantic error is caught by `mihomo -t`
        if MihomoManager::find_binary().is_some() {
            assert!(valid_res.core_checked);
            let bad_group = validate_override_with_core_in_dir(
                &cfg,
                "prepend-rules:\n  - DOMAIN-SUFFIX,example.com,不存在的分组XYZ\n",
                true,
                &tmp,
            )
            .await;
            assert!(
                !bad_group.valid && bad_group.core_checked,
                "mihomo -t must reject unknown target group: {:?}",
                bad_group
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn reconciles_dangling_override_provider_uses_across_modes() {
        let override_yaml = r#"
append-proxy-groups:
  - name: "订阅更新专线"
    type: fallback
    use:
      - sub-14383b85
      - sub-f3b47a3c
    filter: "(新加坡03$|台湾高级 IEPL 专线 1$)"
    url: https://www.gstatic.com/generate_204
    interval: 300
prepend-rules:
  - DOMAIN,api.example.com,订阅更新专线
"#;

        // Case 1: Only sub-f3b47a3c is live -> strips missing sub-14383b85 and keeps sub-f3b47a3c
        let mut root_partial = base_root();
        let mut provs = Mapping::new();
        provs.insert(y_str("sub-f3b47a3c"), Value::Mapping(Mapping::new()));
        root_partial.insert(y_str("proxy-providers"), Value::Mapping(provs));
        let rep1 = apply_global_override(&mut root_partial, override_yaml).unwrap();
        assert!(!rep1.warnings.is_empty());
        let g1 = root_partial
            .get(&y_str("proxy-groups"))
            .unwrap()
            .as_sequence()
            .unwrap()[0]
            .as_mapping()
            .unwrap();
        let u1: Vec<&str> = g1
            .get(&y_str("use"))
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(u1, vec!["sub-f3b47a3c"]);

        // Case 2: Single-sub mode (no proxy-providers, top-level proxies present) -> matches filter into proxies
        let mut root_single = base_root();
        root_single.insert(
            y_str("proxies"),
            Value::Sequence(vec![
                serde_yaml::from_str("name: 🇸🇬 新加坡03\ntype: ss\nserver: 1.1.1.1\nport: 443").unwrap(),
                serde_yaml::from_str("name: 🇭🇰 香港01\ntype: ss\nserver: 1.1.1.2\nport: 443").unwrap(),
            ]),
        );
        let rep2 = apply_global_override(&mut root_single, override_yaml).unwrap();
        assert!(!rep2.warnings.is_empty());
        let g2 = root_single
            .get(&y_str("proxy-groups"))
            .unwrap()
            .as_sequence()
            .unwrap()[0]
            .as_mapping()
            .unwrap();
        assert!(g2.get(&y_str("use")).is_none());
        let p2: Vec<&str> = g2
            .get(&y_str("proxies"))
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(p2, vec!["🇸🇬 新加坡03"]);

        // Case 3: No subscriptions enabled -> falls back to DIRECT and passes real `mihomo -t`
        let tmp = std::env::temp_dir().join(format!("kaze-ov-reconcile-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let cfg = AppConfig::default();
        let res = validate_override_with_core_in_dir(&cfg, override_yaml, true, &tmp).await;
        assert!(res.valid, "expected fallback to pass mihomo -t: {:?}", res);
        assert!(!res.warnings.is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
