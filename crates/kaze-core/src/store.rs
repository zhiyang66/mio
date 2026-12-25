use crate::models::{
    default_proxy_groups, default_rules, is_builtin_group_id, AppConfig,
    CURRENT_CONFIG_SCHEMA_VERSION,
};
use anyhow::{anyhow, Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub fn app_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("KAZE_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("kaze")
}

pub fn config_json_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn traffic_stats_path() -> PathBuf {
    app_data_dir().join("traffic_stats.json")
}

pub fn runtime_dir() -> PathBuf {
    app_data_dir().join("runtime")
}

pub fn providers_dir() -> PathBuf {
    runtime_dir().join("providers")
}

pub fn validate_sub_id(sub_id: &str) -> Result<()> {
    let trimmed = sub_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(anyhow!("无效的订阅标识: {}", sub_id));
    }
    Ok(())
}

pub fn provider_file_path(sub_id: &str) -> PathBuf {
    providers_dir().join(format!("{}.yaml", sub_id))
}

pub fn resolved_provider_file_path(sub_id: &str) -> PathBuf {
    providers_dir().join(format!("{}.resolved.yaml", sub_id))
}

pub fn mihomo_config_path() -> PathBuf {
    runtime_dir().join("config.yaml")
}

pub fn ensure_dirs() -> Result<()> {
    fs::create_dir_all(app_data_dir()).context("failed to create app data dir")?;
    fs::create_dir_all(runtime_dir()).context("failed to create runtime dir")?;
    fs::create_dir_all(providers_dir()).context("failed to create providers dir")?;
    Ok(())
}

/// Applies idempotent one-time migrations for older `config.json` files.
/// Returns `true` if `cfg` was modified and should be persisted.
pub fn migrate_config_in_place(cfg: &mut AppConfig) -> bool {
    let mut migrated = false;

    if cfg.subscriptions.is_empty()
        && cfg.proxy_groups.iter().all(|g| is_builtin_group_id(&g.id))
    {
        if !cfg.proxy_groups.is_empty() {
            cfg.proxy_groups.clear();
            migrated = true;
        }
    } else if !cfg.subscriptions.is_empty()
        && !cfg.rules.iter().any(|r| r.id.starts_with("builtin-"))
    {
        // Legacy pre-builtin-ruleset upgrade
        let existing_ids: HashSet<String> =
            cfg.proxy_groups.iter().map(|g| g.id.clone()).collect();
        for dg in default_proxy_groups() {
            if !existing_ids.contains(&dg.id) {
                cfg.proxy_groups.push(dg);
            }
        }
        let custom_rules: Vec<_> = cfg
            .rules
            .iter()
            .filter(|r| !r.id.starts_with("builtin-"))
            .cloned()
            .collect();
        let mut next_rules = default_rules();
        for (i, cr) in custom_rules.into_iter().enumerate() {
            next_rules.insert(i, cr);
        }
        cfg.rules = next_rules;
        migrated = true;
    }

    // Schema v2 migration: unify Google & Antigravity / Cloud Code / Vertex AI into AI 服务
    // so Google OAuth & AI traffic never split onto Hong Kong nodes on existing installations.
    if cfg.config_schema_version < 2 {
        let has_builtin = cfg.rules.iter().any(|r| r.id.starts_with("builtin-"));
        let has_ai_group = cfg.proxy_groups.is_empty()
            || cfg.proxy_groups.iter().any(|g| g.name == "AI 服务");

        if has_builtin && has_ai_group {
            // 1. Move builtin-google from "Proxy 节点选择" -> "AI 服务"
            if let Some(google_rule) = cfg.rules.iter_mut().find(|r| r.id == "builtin-google") {
                if google_rule.action == "Proxy 节点选择" {
                    google_rule.action = "AI 服务".to_string();
                    google_rule.comment =
                        "Google 搜索、账号认证与云端全家桶（与 AI 共享非港原生线路防地区不一致）"
                            .to_string();
                }
            }

            // 2. Insert missing critical Antigravity / Cloud Code / Vertex AI builtin rules
            let defaults = default_rules();
            let required_ai_ids = [
                "builtin-antigravity-daily-sandbox",
                "builtin-antigravity-autopush-sandbox",
                "builtin-cloudcode-pa",
                "builtin-vertex-ai",
            ];
            let existing_rule_ids: HashSet<String> =
                cfg.rules.iter().map(|r| r.id.clone()).collect();
            let missing: Vec<_> = required_ai_ids
                .iter()
                .filter(|id| !existing_rule_ids.contains(**id))
                .filter_map(|id| defaults.iter().find(|r| r.id == *id).cloned())
                .collect();

            if !missing.is_empty() {
                let anchor = cfg
                    .rules
                    .iter()
                    .position(|r| r.id == "builtin-claude")
                    .or_else(|| cfg.rules.iter().position(|r| r.id == "builtin-openai"))
                    .or_else(|| cfg.rules.iter().position(|r| r.id == "builtin-ai-set"))
                    .map(|idx| idx + 1)
                    .unwrap_or(0);
                for (offset, rule) in missing.into_iter().enumerate() {
                    cfg.rules.insert(anchor + offset, rule);
                }
            }

            // 3. Refresh grp-ai comment if outdated
            if let Some(ai_grp) = cfg.proxy_groups.iter_mut().find(|g| g.id == "grp-ai") {
                if !ai_grp.comment.contains("Google") {
                    ai_grp.comment =
                        "Antigravity / ChatGPT / Claude / Gemini / Google 全家桶海外原生线路（已过滤香港及冷门地区）"
                            .to_string();
                }
            }
        }
    }

    if cfg.config_schema_version < 3 {
        // Only the legacy built-in default follows the new global interval.
        for group in &mut cfg.proxy_groups {
            if group.id == "grp-auto" && group.group_type == "url-test" {
                if group.interval == 300 {
                    group.interval = 0;
                }
                if group.comment == "合并全部已启用订阅节点池，每 300s 自动优选最低延迟节点" {
                    group.comment = "合并全部已启用订阅节点池，定时优选最低延迟节点".into();
                }
            }
        }
    }

    // Schema v4 migration:
    // 1. Add dedicated "Final 兜底" group so MATCH is decoupled from GFW and immune to drag-reordering.
    // 2. Keep `no_resolve: true` on `builtin-cn-ip` (geoip-cn) so unlisted foreign domains do not trigger
    //    local CN DoH resolution in Fake-IP mode (preventing DNS leaks & GFW poisoning).
    // 3. Add common GPU/driver update CDN direct rules so Akamai/CDN geo-routing picks domestic mirrors.
    if cfg.config_schema_version < 4 {
        let has_builtin_rules = cfg.rules.iter().any(|r| r.id.starts_with("builtin-"));
        if has_builtin_rules {
            let defaults = default_rules();
            let driver_rule_ids = [
                "builtin-nvidia-download-com",
                "builtin-nvidia-download-cn",
                "builtin-nvidia-ota-downloads",
                "builtin-amd-drivers",
                "builtin-intel-downloadmirror",
            ];
            let existing_rule_ids: HashSet<String> =
                cfg.rules.iter().map(|r| r.id.clone()).collect();
            let missing_driver_rules: Vec<_> = driver_rule_ids
                .iter()
                .filter(|id| !existing_rule_ids.contains(**id))
                .filter_map(|id| defaults.iter().find(|r| r.id == *id).cloned())
                .collect();
            if !missing_driver_rules.is_empty() {
                let anchor = cfg
                    .rules
                    .iter()
                    .position(|r| r.id == "builtin-steam-cn")
                    .map(|idx| idx + 1)
                    .or_else(|| cfg.rules.iter().position(|r| r.id == "builtin-cn-domain"))
                    .or_else(|| cfg.rules.iter().position(|r| r.id == "builtin-gfw"))
                    .unwrap_or(cfg.rules.len());
                for (offset, rule) in missing_driver_rules.into_iter().enumerate() {
                    cfg.rules.insert(anchor + offset, rule);
                }
            }
        }

        let has_final = cfg
            .proxy_groups
            .iter()
            .any(|g| g.id == "grp-final" || g.name == "Final 兜底");
        let has_proxy_group = cfg
            .proxy_groups
            .iter()
            .any(|g| g.id == "grp-proxy" || g.name == "Proxy 节点选择");
        if !cfg.proxy_groups.is_empty() && has_proxy_group && !has_final {
            if let Some(final_group) = default_proxy_groups()
                .into_iter()
                .find(|g| g.id == "grp-final")
            {
                let insert_pos = cfg
                    .proxy_groups
                    .iter()
                    .position(|g| g.id == "grp-reject" || g.name == "广告拦截")
                    .or_else(|| {
                        cfg.proxy_groups
                            .iter()
                            .position(|g| g.id == "grp-failover" || g.name == "自动容灾")
                    })
                    .unwrap_or(cfg.proxy_groups.len());
                cfg.proxy_groups.insert(insert_pos, final_group);
            }
        }

        cfg.config_schema_version = CURRENT_CONFIG_SCHEMA_VERSION;
        migrated = true;
    }

    // Repair configs that ran pre-release schema v4 when `builtin-cn-ip` had `no_resolve` cleared
    // automatically, restoring Fake-IP DNS leak safety without touching user-customized rules.
    if let Some(cn_ip) = cfg.rules.iter_mut().find(|r| r.id == "builtin-cn-ip") {
        if cn_ip.rule_type == "RULE-SET"
            && cn_ip.payload == "geoip-cn"
            && !cn_ip.no_resolve
            && cn_ip.comment == "中国大陆 IP 段默认直连（允许域名解析以兜底大陆 CDN）"
        {
            cn_ip.no_resolve = true;
            cn_ip.comment = "中国大陆 IP 段默认直连（跳过 DNS，避免 Fake-IP 泄露）".to_string();
            migrated = true;
        }
    }

    migrated
}

pub fn load_config() -> Result<AppConfig> {
    ensure_dirs()?;
    let path = config_json_path();
    if !path.exists() {
        let cfg = AppConfig::default();
        save_config(&cfg)?;
        return Ok(cfg);
    }
    let raw = fs::read_to_string(&path).context("failed to read config.json")?;
    let mut cfg: AppConfig = serde_json::from_str(&raw).unwrap_or_else(|_| AppConfig::default());
    if migrate_config_in_place(&mut cfg) {
        let _ = save_config(&cfg);
    }
    Ok(cfg)
}

pub fn save_config(cfg: &AppConfig) -> Result<()> {
    ensure_dirs()?;
    let path = config_json_path();
    let tmp = app_data_dir().join(format!("config.{}.tmp", uuid::Uuid::new_v4().simple()));
    let data = serde_json::to_string_pretty(cfg).context("failed to serialize config")?;
    fs::write(&tmp, data).context("failed to write temp config")?;
    if let Err(err) = fs::rename(&tmp, &path) {
        #[cfg(windows)]
        {
            let _ = fs::remove_file(&path);
            if fs::rename(&tmp, &path).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(err).context("failed to replace config.json");
    }
    Ok(())
}

pub fn copy_local_provider_file(source: &Path, sub_id: &str) -> Result<PathBuf> {
    validate_sub_id(sub_id)?;
    ensure_dirs()?;
    let dest = provider_file_path(sub_id);
    let same_file = dest.exists() && fs::canonicalize(source).ok() == fs::canonicalize(&dest).ok();
    if !same_file {
        fs::copy(source, &dest)
            .with_context(|| format!("failed to copy local yaml from {}", source.display()))?;
    }
    Ok(dest)
}

pub fn write_uploaded_provider_content(sub_id: &str, content: &str) -> Result<PathBuf> {
    validate_sub_id(sub_id)?;
    ensure_dirs()?;
    let dest = provider_file_path(sub_id);
    let tmp = dest.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    if let Err(e) = fs::write(&tmp, content).and_then(|_| fs::rename(&tmp, &dest)) {
        let _ = fs::remove_file(tmp);
        return Err(e).with_context(|| format!("failed to save provider {}", dest.display()));
    }
    Ok(dest)
}

pub fn read_provider_content(sub_id: &str) -> String {
    if validate_sub_id(sub_id).is_err() {
        return String::new();
    }
    let path = provider_file_path(sub_id);
    fs::read_to_string(path).unwrap_or_default()
}

pub fn clear_runtime_cache() -> Result<()> {
    let rdir = runtime_dir();
    for name in ["cache.db", "cache.db-shm", "cache.db-wal"] {
        let p = rdir.join(name);
        if p.exists() {
            let _ = fs::remove_file(p);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) static TEST_DATA_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CustomRule, Subscription};

    #[test]
    fn legacy_auto_interval_follows_global_unless_customized() {
        let mut cfg = AppConfig::default();
        cfg.config_schema_version = 2;
        let mut auto = default_proxy_groups().into_iter().find(|g| g.id == "grp-auto").unwrap();
        auto.interval = 300;
        let mut manual = auto.clone();
        manual.id = "custom".into();
        cfg.proxy_groups = vec![auto, manual];
        let mut legacy = serde_json::to_value(&cfg).unwrap();
        legacy["settings"].as_object_mut().unwrap().remove("urlTestInterval");
        let mut restored: AppConfig = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.settings.url_test_interval, 3600);
        assert!(migrate_config_in_place(&mut restored));
        assert_eq!(restored.proxy_groups[0].interval, 0);
        assert_eq!(restored.proxy_groups[1].interval, 300);
        assert!(!migrate_config_in_place(&mut restored));
        cfg.proxy_groups[0].interval = 120;
        migrate_config_in_place(&mut cfg);
        assert_eq!(cfg.proxy_groups[0].interval, 120);
    }

    #[test]
    fn schema_v2_migrates_legacy_google_and_missing_antigravity_rules() {
        let mut cfg = AppConfig {
            subscription_changes: Default::default(),
            config_schema_version: 0,
            settings: Default::default(),
            subscriptions: vec![Subscription {
                id: "sub-1".into(),
                name: "Test".into(),
                kind: "http".into(),
                url: "https://example.com/sub".into(),
                role: "primary".into(),
                enabled: true,
                interval: 86400,
                prefix: String::new(),
                updated_at: None,
                traffic_info: None,
                update_proxy: None,
            }],
            proxy_groups: default_proxy_groups(),
            rules: vec![
                CustomRule {
                    id: "builtin-claude".into(),
                    rule_type: "DOMAIN-SUFFIX".into(),
                    payload: "claude.ai".into(),
                    action: "AI 服务".into(),
                    enabled: true,
                    comment: String::new(),
                    no_resolve: false,
                },
                CustomRule {
                    id: "builtin-google".into(),
                    rule_type: "RULE-SET".into(),
                    payload: "google".into(),
                    action: "Proxy 节点选择".into(),
                    enabled: true,
                    comment: "Google 搜索".into(),
                    no_resolve: false,
                },
            ],
            device_policies: Vec::new(),
            custom_nodes: Vec::new(),
            webdav: Default::default(),
            global_override: Default::default(),
        };

        assert!(migrate_config_in_place(&mut cfg));
        assert_eq!(cfg.config_schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        let g = cfg.rules.iter().find(|r| r.id == "builtin-google").unwrap();
        assert_eq!(g.action, "AI 服务");
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-antigravity-daily-sandbox"));
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-cloudcode-pa"));
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-vertex-ai"));

        // Running again is a no-op and respects subsequent user manual edits
        cfg.rules
            .iter_mut()
            .find(|r| r.id == "builtin-google")
            .unwrap()
            .action = "Proxy 节点选择".to_string();
        assert!(!migrate_config_in_place(&mut cfg));
        assert_eq!(
            cfg.rules.iter().find(|r| r.id == "builtin-google").unwrap().action,
            "Proxy 节点选择"
        );
    }

    #[test]
    fn schema_v4_migrates_final_group_geoip_cn_and_driver_rules() {
        let mut legacy_groups = default_proxy_groups();
        legacy_groups.retain(|g| g.id != "grp-final");
        let mut legacy_rules = default_rules();
        legacy_rules.retain(|r| {
            !matches!(
                r.id.as_str(),
                "builtin-nvidia-download-com"
                    | "builtin-nvidia-download-cn"
                    | "builtin-nvidia-ota-downloads"
                    | "builtin-amd-drivers"
                    | "builtin-intel-downloadmirror"
            )
        });
        legacy_rules
            .iter_mut()
            .find(|r| r.id == "builtin-cn-ip")
            .unwrap()
            .no_resolve = true;

        let mut cfg = AppConfig {
            subscription_changes: Default::default(),
            config_schema_version: 3,
            settings: Default::default(),
            subscriptions: vec![Subscription {
                id: "sub-1".into(),
                name: "Test".into(),
                kind: "http".into(),
                url: "https://example.com/sub".into(),
                role: "primary".into(),
                enabled: true,
                interval: 86400,
                prefix: String::new(),
                updated_at: None,
                traffic_info: None,
                update_proxy: None,
            }],
            proxy_groups: legacy_groups,
            rules: legacy_rules,
            device_policies: Vec::new(),
            custom_nodes: Vec::new(),
            webdav: Default::default(),
            global_override: Default::default(),
        };

        assert!(migrate_config_in_place(&mut cfg));
        assert_eq!(cfg.config_schema_version, CURRENT_CONFIG_SCHEMA_VERSION);
        assert!(cfg.settings.avoid_high_rate_in_auto);

        let final_idx = cfg
            .proxy_groups
            .iter()
            .position(|g| g.id == "grp-final")
            .expect("grp-final should be added");
        let reject_idx = cfg
            .proxy_groups
            .iter()
            .position(|g| g.id == "grp-reject")
            .expect("grp-reject should exist");
        assert!(final_idx < reject_idx);
        assert_eq!(cfg.proxy_groups[final_idx].name, "Final 兜底");

        let cn_ip = cfg.rules.iter().find(|r| r.id == "builtin-cn-ip").unwrap();
        assert!(
            cn_ip.no_resolve,
            "geoip-cn must keep no-resolve so unlisted overseas domains do not leak DNS in Fake-IP mode"
        );

        let idx_nv = cfg
            .rules
            .iter()
            .position(|r| r.id == "builtin-nvidia-download-com")
            .expect("nvidia direct rule missing");
        let idx_cn_dom = cfg
            .rules
            .iter()
            .position(|r| r.id == "builtin-cn-domain")
            .unwrap();
        assert!(idx_nv < idx_cn_dom);
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-nvidia-download-cn"));
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-nvidia-ota-downloads"));
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-amd-drivers"));
        assert!(cfg.rules.iter().any(|r| r.id == "builtin-intel-downloadmirror"));

        // Re-running migration is idempotent and preserves user manual edits
        cfg.rules
            .iter_mut()
            .find(|r| r.id == "builtin-cn-ip")
            .unwrap()
            .no_resolve = false;
        assert!(!migrate_config_in_place(&mut cfg));
        assert!(!cfg.rules.iter().find(|r| r.id == "builtin-cn-ip").unwrap().no_resolve);
    }
}
