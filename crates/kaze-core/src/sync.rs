use crate::models::{
    AppConfig, BackupExportResult, BackupInspectResult, BackupScopeDiff, BackupScopes, CustomNode,
    CustomProxyGroup, CustomRule, DevicePolicy, GlobalOverrideConfig, Subscription,
    WebDavSyncConfig, WebDavSyncResult, WebDavTestResult,
};
use crate::store;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::Local;
use pbkdf2::pbkdf2_hmac;
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use uuid::Uuid;

pub const BACKUP_FORMAT_V1: &str = "mio-backup-v1";
const PBKDF2_ITERATIONS: u32 = 100_000;
const PBKDF2_MIN_ITERATIONS: u32 = 10_000;
const PBKDF2_MAX_ITERATIONS: u32 = 2_000_000;
const MAX_BACKUP_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncPayload {
    #[serde(default)]
    pub subscriptions: Option<Vec<Subscription>>,
    #[serde(default)]
    pub local_yamls: HashMap<String, String>,
    #[serde(default)]
    pub manual_rules: Option<Vec<CustomRule>>,
    #[serde(default)]
    pub proxy_groups: Option<Vec<CustomProxyGroup>>,
    #[serde(default)]
    pub custom_nodes: Option<Vec<CustomNode>>,
    #[serde(default)]
    pub device_policies: Option<Vec<DevicePolicy>>,
    #[serde(default)]
    pub global_override: Option<GlobalOverrideConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupEnvelope {
    format: String,
    encrypted: bool,
    exported_at: String,
    source_platform: String,
    source_app_version: String,
    scopes: BackupScopes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<SyncPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kdf: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    iterations: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    salt_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonce_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ciphertext_b64: Option<String>,
}

fn current_platform_label() -> String {
    if crate::config_gen::is_openwrt_mode() {
        format!("openwrt-{}", std::env::consts::ARCH)
    } else {
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
    }
}

fn derive_key(passphrase: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), salt, iterations.max(10_000), &mut key);
    key
}

fn encrypt_payload(payload: &SyncPayload, passphrase: &str) -> Result<(String, String, String)> {
    let plaintext = serde_json::to_vec(payload).context("序列化同步数据失败")?;
    let salt = Uuid::new_v4();
    let nonce_uuid = Uuid::new_v4();
    let nonce_bytes = &nonce_uuid.as_bytes()[..12];
    let key = derive_key(passphrase, salt.as_bytes(), PBKDF2_ITERATIONS);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow!("初始化加密器失败"))?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(nonce_bytes), plaintext.as_ref())
        .map_err(|_| anyhow!("加密备份内容失败"))?;
    Ok((
        STANDARD.encode(salt.as_bytes()),
        STANDARD.encode(nonce_bytes),
        STANDARD.encode(ciphertext),
    ))
}

fn decrypt_payload(env: &BackupEnvelope, passphrase: &str) -> Result<SyncPayload> {
    if passphrase.is_empty() {
        bail!("该备份文件已加密，请输入备份密码");
    }
    if env.kdf.as_deref() != Some("pbkdf2-hmac-sha256") {
        bail!("不支持的备份加密算法（KDF）");
    }
    let salt = STANDARD
        .decode(env.salt_b64.as_deref().unwrap_or(""))
        .context("备份加密盐值损坏")?;
    if salt.len() < 16 {
        bail!("备份加密盐值长度无效");
    }
    let nonce_bytes = STANDARD
        .decode(env.nonce_b64.as_deref().unwrap_or(""))
        .context("备份加密随机数损坏")?;
    if nonce_bytes.len() != 12 {
        bail!("备份加密随机数长度无效");
    }
    let ciphertext = STANDARD
        .decode(env.ciphertext_b64.as_deref().unwrap_or(""))
        .context("备份密文损坏")?;
    let iters = env.iterations.unwrap_or(PBKDF2_ITERATIONS);
    if !(PBKDF2_MIN_ITERATIONS..=PBKDF2_MAX_ITERATIONS).contains(&iters) {
        bail!("备份加密迭代次数超出安全允许范围");
    }
    let key = derive_key(passphrase, &salt, iters);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| anyhow!("初始化解密器失败"))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
        .map_err(|_| anyhow!("备份密码错误或文件已被篡改"))?;
    serde_json::from_slice::<SyncPayload>(&plaintext).context("解密后的备份数据格式无效")
}

pub fn export_backup(
    cfg: &AppConfig,
    scopes: &BackupScopes,
    passphrase: Option<&str>,
) -> Result<BackupExportResult> {
    let mut payload = SyncPayload::default();

    if scopes.subscriptions {
        payload.subscriptions = Some(cfg.subscriptions.clone());
        if scopes.include_local_yaml {
            for sub in &cfg.subscriptions {
                if sub.kind == "file" {
                    let raw = store::read_provider_content(&sub.id);
                    if !raw.trim().is_empty() {
                        payload.local_yamls.insert(sub.id.clone(), raw);
                    }
                }
            }
        }
    }
    if scopes.manual_rules {
        let manual: Vec<CustomRule> = cfg
            .rules
            .iter()
            .filter(|r| !r.id.starts_with("builtin-"))
            .cloned()
            .collect();
        payload.manual_rules = Some(manual);
    }
    if scopes.proxy_groups {
        payload.proxy_groups = Some(cfg.proxy_groups.clone());
    }
    if scopes.custom_nodes {
        payload.custom_nodes = Some(cfg.custom_nodes.clone());
    }
    if scopes.device_policies {
        payload.device_policies = Some(cfg.device_policies.clone());
    }
    if scopes.global_override {
        payload.global_override = Some(cfg.global_override.clone());
    }

    let pass = passphrase.map(|s| s.trim()).filter(|s| !s.is_empty());
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let file_stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();

    let env = if let Some(pw) = pass {
        let (salt_b64, nonce_b64, ciphertext_b64) = encrypt_payload(&payload, pw)?;
        BackupEnvelope {
            format: BACKUP_FORMAT_V1.to_string(),
            encrypted: true,
            exported_at: now_str,
            source_platform: current_platform_label(),
            source_app_version: env!("CARGO_PKG_VERSION").to_string(),
            scopes: scopes.clone(),
            payload: None,
            kdf: Some("pbkdf2-hmac-sha256".to_string()),
            iterations: Some(PBKDF2_ITERATIONS),
            salt_b64: Some(salt_b64),
            nonce_b64: Some(nonce_b64),
            ciphertext_b64: Some(ciphertext_b64),
        }
    } else {
        BackupEnvelope {
            format: BACKUP_FORMAT_V1.to_string(),
            encrypted: false,
            exported_at: now_str,
            source_platform: current_platform_label(),
            source_app_version: env!("CARGO_PKG_VERSION").to_string(),
            scopes: scopes.clone(),
            payload: Some(payload),
            kdf: None,
            iterations: None,
            salt_b64: None,
            nonce_b64: None,
            ciphertext_b64: None,
        }
    };

    let content = serde_json::to_string_pretty(&env).context("序列化备份 JSON 失败")?;
    let size_bytes = content.len();
    let file_name = if env.encrypted {
        format!("mio-backup-{}-enc.json", file_stamp)
    } else {
        format!("mio-backup-{}.json", file_stamp)
    };
    Ok(BackupExportResult {
        file_name,
        content,
        encrypted: env.encrypted,
        size_bytes,
    })
}

fn compute_diff<K: Eq + std::hash::Hash>(
    local_keys: &[K],
    incoming_keys: &[K],
) -> BackupScopeDiff {
    let local_set: HashSet<&K> = local_keys.iter().collect();
    let incoming_set: HashSet<&K> = incoming_keys.iter().collect();
    let mut added = 0usize;
    let mut updated = 0usize;
    for k in incoming_keys {
        if local_set.contains(k) {
            updated += 1;
        } else {
            added += 1;
        }
    }
    let local_only = local_keys
        .iter()
        .filter(|k| !incoming_set.contains(k))
        .count();
    BackupScopeDiff {
        incoming: incoming_keys.len(),
        added,
        updated,
        local_only,
    }
}

fn zero_diff(local_count: usize) -> BackupScopeDiff {
    BackupScopeDiff {
        incoming: 0,
        added: 0,
        updated: 0,
        local_only: local_count,
    }
}

fn parse_envelope(raw_json: &str) -> Result<BackupEnvelope> {
    if raw_json.len() > MAX_BACKUP_BYTES {
        bail!("备份文件过大（超过 16 MB 限制）");
    }
    let env: BackupEnvelope =
        serde_json::from_str(raw_json).context("无法解析备份文件：请确认是 Mio 导出的 JSON 备份")?;
    if env.format != BACKUP_FORMAT_V1 {
        bail!("不支持的备份格式版本：{}", env.format);
    }
    Ok(env)
}

pub fn inspect_backup(
    raw_json: &str,
    passphrase: Option<&str>,
    current_cfg: &AppConfig,
) -> Result<BackupInspectResult> {
    let env = parse_envelope(raw_json)?;
    let local_manual_count = current_cfg
        .rules
        .iter()
        .filter(|r| !r.id.starts_with("builtin-"))
        .count();

    if env.encrypted && passphrase.map(|s| s.trim()).unwrap_or("").is_empty() {
        return Ok(BackupInspectResult {
            format: env.format,
            encrypted: true,
            needs_passphrase: true,
            exported_at: env.exported_at,
            source_platform: env.source_platform,
            source_app_version: env.source_app_version,
            available_scopes: env.scopes,
            subscriptions: zero_diff(current_cfg.subscriptions.len()),
            manual_rules: zero_diff(local_manual_count),
            proxy_groups: zero_diff(current_cfg.proxy_groups.len()),
            custom_nodes: zero_diff(current_cfg.custom_nodes.len()),
            device_policies: zero_diff(current_cfg.device_policies.len()),
            local_yaml_count: 0,
            has_global_override: false,
            global_override_enabled: false,
            global_override_lines: 0,
        });
    }

    let payload = if env.encrypted {
        decrypt_payload(&env, passphrase.unwrap_or("").trim())?
    } else {
        env.payload
            .ok_or_else(|| anyhow!("备份文件缺少有效 payload 数据"))?
    };

    let available_scopes = BackupScopes {
        subscriptions: payload.subscriptions.is_some(),
        manual_rules: payload.manual_rules.is_some(),
        proxy_groups: payload.proxy_groups.is_some(),
        custom_nodes: payload.custom_nodes.is_some(),
        device_policies: payload.device_policies.is_some(),
        include_local_yaml: !payload.local_yamls.is_empty(),
        global_override: payload.global_override.is_some(),
    };

    let sub_diff = match &payload.subscriptions {
        Some(inc) => {
            let lk: Vec<String> = current_cfg
                .subscriptions
                .iter()
                .map(|s| if s.kind == "http" && !s.url.trim().is_empty() { s.url.trim().to_string() } else { s.id.clone() })
                .collect();
            let ik: Vec<String> = inc
                .iter()
                .map(|s| if s.kind == "http" && !s.url.trim().is_empty() { s.url.trim().to_string() } else { s.id.clone() })
                .collect();
            compute_diff(&lk, &ik)
        }
        None => zero_diff(current_cfg.subscriptions.len()),
    };

    let rule_diff = match &payload.manual_rules {
        Some(inc) => {
            let lk: Vec<String> = current_cfg
                .rules
                .iter()
                .filter(|r| !r.id.starts_with("builtin-"))
                .map(|r| format!("{}:{}", r.rule_type.to_ascii_uppercase(), r.payload.trim().to_ascii_lowercase()))
                .collect();
            let ik: Vec<String> = inc
                .iter()
                .filter(|r| !r.id.starts_with("builtin-"))
                .map(|r| format!("{}:{}", r.rule_type.to_ascii_uppercase(), r.payload.trim().to_ascii_lowercase()))
                .collect();
            compute_diff(&lk, &ik)
        }
        None => zero_diff(local_manual_count),
    };

    let grp_diff = match &payload.proxy_groups {
        Some(inc) => {
            let lk: Vec<String> = current_cfg.proxy_groups.iter().map(|g| g.name.clone()).collect();
            let ik: Vec<String> = inc.iter().map(|g| g.name.clone()).collect();
            compute_diff(&lk, &ik)
        }
        None => zero_diff(current_cfg.proxy_groups.len()),
    };

    let node_diff = match &payload.custom_nodes {
        Some(inc) => {
            let lk: Vec<String> = current_cfg.custom_nodes.iter().map(|n| n.name.clone()).collect();
            let ik: Vec<String> = inc.iter().map(|n| n.name.clone()).collect();
            compute_diff(&lk, &ik)
        }
        None => zero_diff(current_cfg.custom_nodes.len()),
    };

    let dev_diff = match &payload.device_policies {
        Some(inc) => {
            let lk: Vec<String> = current_cfg
                .device_policies
                .iter()
                .map(|d| d.ip.trim().to_string())
                .collect();
            let ik: Vec<String> = inc
                .iter()
                .map(|d| d.ip.trim().to_string())
                .collect();
            compute_diff(&lk, &ik)
        }
        None => zero_diff(current_cfg.device_policies.len()),
    };

    let (has_global_override, global_override_enabled, global_override_lines) =
        match &payload.global_override {
            Some(ov) => (
                true,
                ov.enabled,
                ov.yaml.lines().filter(|l| !l.trim().is_empty()).count(),
            ),
            None => (false, false, 0),
        };

    Ok(BackupInspectResult {
        format: env.format,
        encrypted: env.encrypted,
        needs_passphrase: false,
        exported_at: env.exported_at,
        source_platform: env.source_platform,
        source_app_version: env.source_app_version,
        available_scopes,
        subscriptions: sub_diff,
        manual_rules: rule_diff,
        proxy_groups: grp_diff,
        custom_nodes: node_diff,
        device_policies: dev_diff,
        local_yaml_count: payload.local_yamls.len(),
        has_global_override,
        global_override_enabled,
        global_override_lines,
    })
}

/// Applies selected scopes from a backup bundle onto `target_cfg` (NEVER touching machine-local `settings`).
/// Returns `(local_yamls_to_write, source_platform)` so the caller can persist local YAML files & reload.
pub fn apply_backup_to_config(
    raw_json: &str,
    passphrase: Option<&str>,
    mode: &str, // "merge" | "overwrite"
    scopes: &BackupScopes,
    target_cfg: &mut AppConfig,
) -> Result<(HashMap<String, String>, String)> {
    let env = parse_envelope(raw_json)?;
    let payload = if env.encrypted {
        decrypt_payload(&env, passphrase.unwrap_or("").trim())?
    } else {
        env.payload
            .ok_or_else(|| anyhow!("备份文件缺少有效 payload 数据"))?
    };
    let overwrite = matches!(
        mode.trim().to_ascii_lowercase().as_str(),
        "overwrite" | "replace"
    );
    let mut yamls_to_write: HashMap<String, String> = HashMap::new();

    if scopes.subscriptions {
        if let Some(inc_subs) = payload.subscriptions {
            let mut sanitized_subs = Vec::with_capacity(inc_subs.len());
            let mut allowed_file_ids: HashSet<String> = HashSet::new();
            for mut s in inc_subs {
                store::validate_sub_id(&s.id)
                    .with_context(|| format!("备份包含非法订阅 ID: {}", s.id))?;
                if s.kind == "file" {
                    s.url = crate::updater::sanitize_filename(s.url.trim());
                    allowed_file_ids.insert(s.id.clone());
                } else {
                    let trimmed = s.url.trim().to_string();
                    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
                        bail!("备份包含非法订阅链接（仅允许 http/https）: {}", s.name);
                    }
                    s.url = trimmed;
                }
                sanitized_subs.push(s);
            }
            if overwrite {
                target_cfg.subscriptions = sanitized_subs;
            } else {
                for s in sanitized_subs {
                    let key_match = |existing: &Subscription| {
                        existing.id == s.id
                            || (existing.kind == "http"
                                && s.kind == "http"
                                && !s.url.trim().is_empty()
                                && existing.url.trim() == s.url.trim())
                    };
                    if let Some(pos) = target_cfg.subscriptions.iter().position(key_match) {
                        target_cfg.subscriptions[pos] = s;
                    } else {
                        target_cfg.subscriptions.push(s);
                    }
                }
            }
            if scopes.include_local_yaml {
                for (sid, content) in payload.local_yamls {
                    if store::validate_sub_id(&sid).is_ok()
                        && (allowed_file_ids.contains(&sid)
                            || target_cfg
                                .subscriptions
                                .iter()
                                .any(|s| s.id == sid && s.kind == "file"))
                    {
                        yamls_to_write.insert(sid, content);
                    }
                }
            }
        }
    }

    if scopes.manual_rules {
        if let Some(inc_rules) = payload.manual_rules {
            let builtin: Vec<CustomRule> = target_cfg
                .rules
                .iter()
                .filter(|r| r.id.starts_with("builtin-"))
                .cloned()
                .collect();
            let incoming_clean: Vec<CustomRule> = inc_rules
                .into_iter()
                .filter(|r| !r.id.starts_with("builtin-"))
                .collect();

            let mut manual: Vec<CustomRule> = if overwrite {
                incoming_clean
            } else {
                let mut cur: Vec<CustomRule> = target_cfg
                    .rules
                    .iter()
                    .filter(|r| !r.id.starts_with("builtin-"))
                    .cloned()
                    .collect();
                for r in incoming_clean {
                    let key = format!(
                        "{}:{}",
                        r.rule_type.to_ascii_uppercase(),
                        r.payload.trim().to_ascii_lowercase()
                    );
                    if let Some(pos) = cur.iter().position(|x| {
                        x.id == r.id
                            || format!(
                                "{}:{}",
                                x.rule_type.to_ascii_uppercase(),
                                x.payload.trim().to_ascii_lowercase()
                            ) == key
                    }) {
                        cur[pos] = r;
                    } else {
                        cur.push(r);
                    }
                }
                cur
            };
            manual.extend(builtin);
            target_cfg.rules = manual;
        }
    }

    if scopes.proxy_groups {
        if let Some(inc_groups) = payload.proxy_groups {
            let clean_groups: Vec<CustomProxyGroup> = inc_groups
                .into_iter()
                .map(|mut g| {
                    g.subscription_ids
                        .retain(|sid| store::validate_sub_id(sid).is_ok());
                    g
                })
                .collect();
            if overwrite {
                target_cfg.proxy_groups = clean_groups;
            } else {
                for g in clean_groups {
                    if let Some(pos) = target_cfg
                        .proxy_groups
                        .iter()
                        .position(|x| x.id == g.id || x.name == g.name)
                    {
                        target_cfg.proxy_groups[pos] = g;
                    } else {
                        target_cfg.proxy_groups.push(g);
                    }
                }
            }
        }
    }

    if scopes.custom_nodes {
        if let Some(inc_nodes) = payload.custom_nodes {
            let mut clean_nodes = Vec::with_capacity(inc_nodes.len());
            for mut n in inc_nodes {
                if let Some(ref sid) = n.source_subscription_id {
                    if !sid.trim().is_empty() && store::validate_sub_id(sid).is_err() {
                        n.source_subscription_id = None;
                    }
                }
                clean_nodes.push(n);
            }
            if overwrite {
                target_cfg.custom_nodes = clean_nodes;
            } else {
                for n in clean_nodes {
                    if let Some(pos) = target_cfg
                        .custom_nodes
                        .iter()
                        .position(|x| x.id == n.id || x.name.trim() == n.name.trim())
                    {
                        target_cfg.custom_nodes[pos] = n;
                    } else {
                        target_cfg.custom_nodes.push(n);
                    }
                }
            }
        }
    }

    if scopes.device_policies {
        if let Some(inc_devs) = payload.device_policies {
            if overwrite {
                target_cfg.device_policies = inc_devs;
            } else {
                for d in inc_devs {
                    if let Some(pos) = target_cfg
                        .device_policies
                        .iter()
                        .position(|x| x.id == d.id || x.ip.trim() == d.ip.trim())
                    {
                        target_cfg.device_policies[pos] = d;
                    } else {
                        target_cfg.device_policies.push(d);
                    }
                }
            }
        }
    }

    if scopes.global_override {
        if let Some(inc_ov) = payload.global_override {
            if overwrite
                || !inc_ov.yaml.trim().is_empty()
                || target_cfg.global_override.yaml.trim().is_empty()
            {
                target_cfg.global_override = inc_ov;
            }
        }
    }

    Ok((yamls_to_write, env.source_platform))
}

fn resolve_webdav_urls(webdav: &WebDavSyncConfig) -> Result<(String, String)> {
    let base_raw = webdav.url.trim();
    if base_raw.is_empty() {
        bail!("请先填写 WebDAV 服务器地址");
    }
    let parsed = url::Url::parse(base_raw).context("WebDAV 地址格式无效，需以 http:// 或 https:// 开头")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("WebDAV 仅支持 http:// 或 https:// 协议");
    }
    let fname_raw = webdav.file_name.trim();
    let fname = if fname_raw.is_empty() {
        "mio-sync.json"
    } else {
        fname_raw
    };
    if fname.contains("..") || fname.contains('/') || fname.contains('\\') {
        bail!("同步文件名只能包含单个文件名，不能包含路径分隔符");
    }
    let dir_url = format!("{}/", base_raw.trim_end_matches('/'));
    let file_url = format!("{}{}", dir_url, urlencoding::encode(fname));
    Ok((dir_url, file_url))
}

fn build_dav_client(proxy_port: Option<u16>) -> Result<Client> {
    let mut b = Client::builder()
        .user_agent(format!("Mio/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15));
    if let Some(p) = proxy_port {
        b = b.proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{}", p))?);
    } else {
        b = b.no_proxy();
    }
    b.build().context("初始化 WebDAV 客户端失败")
}

async fn dav_request_with_fallback(
    cfg: &AppConfig,
    core_running: bool,
    webdav: &WebDavSyncConfig,
    method: Method,
    url: &str,
    extra_headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<(StatusCode, Vec<u8>)> {
    // Try direct first (NAS / 坚果云 are usually direct/LAN), fall back to local proxy if core is running
    let attempts: Vec<Option<u16>> = if core_running {
        vec![None, Some(cfg.settings.mixed_port)]
    } else {
        vec![None]
    };
    let mut last_err = None;
    for proxy_port in attempts {
        let client = build_dav_client(proxy_port)?;
        let mut req = client.request(method.clone(), url);
        if !webdav.username.trim().is_empty() {
            req = req.basic_auth(webdav.username.trim(), Some(webdav.password.as_str()));
        }
        for (k, v) in extra_headers {
            req = req.header(*k, *v);
        }
        if let Some(ref bytes) = body {
            req = req.body(bytes.clone());
        }
        match req.send().await {
            Ok(resp) => {
                let st = resp.status();
                let bytes = resp.bytes().await.unwrap_or_default().to_vec();
                if st == StatusCode::UNAUTHORIZED || st == StatusCode::FORBIDDEN {
                    return Ok((st, bytes));
                }
                if st.is_success() || st == StatusCode::NOT_FOUND || st == StatusCode::MULTI_STATUS || st == StatusCode::METHOD_NOT_ALLOWED {
                    return Ok((st, bytes));
                }
                last_err = Some(anyhow!("WebDAV 返回状态码 {}", st));
            }
            Err(e) => {
                last_err = Some(anyhow!("连接 WebDAV 失败: {}", e));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("连接 WebDAV 失败")))
}

pub async fn test_webdav(
    cfg: &AppConfig,
    core_running: bool,
    webdav: &WebDavSyncConfig,
) -> Result<WebDavTestResult> {
    let (dir_url, file_url) = resolve_webdav_urls(webdav)?;
    let propfind = Method::from_bytes(b"PROPFIND").unwrap();
    let (st, _) = dav_request_with_fallback(
        cfg,
        core_running,
        webdav,
        propfind.clone(),
        &dir_url,
        &[("Depth", "0")],
        None,
    )
    .await?;

    if st == StatusCode::UNAUTHORIZED || st == StatusCode::FORBIDDEN {
        return Ok(WebDavTestResult {
            ok: false,
            message: "认证失败（401/403），请检查 WebDAV 用户名与应用密码".to_string(),
            remote_exists: false,
            target_url: file_url,
        });
    }
    let dir_ok = st.is_success() || st == StatusCode::MULTI_STATUS;
    if !dir_ok && st != StatusCode::NOT_FOUND {
        return Ok(WebDavTestResult {
            ok: false,
            message: format!("服务器响应异常（HTTP {}），请检查地址是否正确", st.as_u16()),
            remote_exists: false,
            target_url: file_url,
        });
    }

    let remote_exists = if dir_ok {
        dav_request_with_fallback(
            cfg,
            core_running,
            webdav,
            Method::HEAD,
            &file_url,
            &[],
            None,
        )
        .await
        .map(|(s, _)| s.is_success())
        .unwrap_or(false)
    } else {
        false
    };

    Ok(WebDavTestResult {
        ok: true,
        message: if !dir_ok {
            "认证通过（目标目录尚不存在，首次推送时将自动创建）".to_string()
        } else if remote_exists {
            "连接成功，检测到云端已有 Mio 同步文件".to_string()
        } else {
            "连接成功，云端尚未上传同步文件".to_string()
        },
        remote_exists,
        target_url: file_url,
    })
}

pub async fn push_webdav(
    cfg: &AppConfig,
    core_running: bool,
    webdav: &WebDavSyncConfig,
    scopes: &BackupScopes,
    passphrase: Option<&str>,
) -> Result<WebDavSyncResult> {
    let (dir_url, file_url) = resolve_webdav_urls(webdav)?;
    let exported = export_backup(cfg, scopes, passphrase)?;

    // Ensure directory exists (ignore error if server already has it or disallows MKCOL on root)
    let mkcol = Method::from_bytes(b"MKCOL").unwrap();
    let _ = dav_request_with_fallback(cfg, core_running, webdav, mkcol, &dir_url, &[], None).await;

    let (st, _) = dav_request_with_fallback(
        cfg,
        core_running,
        webdav,
        Method::PUT,
        &file_url,
        &[("Content-Type", "application/json; charset=utf-8")],
        Some(exported.content.into_bytes()),
    )
    .await?;

    if st == StatusCode::UNAUTHORIZED || st == StatusCode::FORBIDDEN {
        bail!("WebDAV 认证失败（401/403），请检查账号与应用密码");
    }
    if !st.is_success() {
        bail!("上传到 WebDAV 失败（HTTP {}）", st.as_u16());
    }

    let synced_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    Ok(WebDavSyncResult {
        ok: true,
        message: format!(
            "已推送至云端（{}，{:.1} KB）",
            if exported.encrypted { "已加密" } else { "明文" },
            exported.size_bytes as f64 / 1024.0
        ),
        synced_at,
        inspect: None,
        raw_content: None,
    })
}

pub async fn pull_webdav_inspect(
    cfg: &AppConfig,
    core_running: bool,
    webdav: &WebDavSyncConfig,
    passphrase: Option<&str>,
) -> Result<WebDavSyncResult> {
    let (_, file_url) = resolve_webdav_urls(webdav)?;
    let (st, bytes) = dav_request_with_fallback(
        cfg,
        core_running,
        webdav,
        Method::GET,
        &file_url,
        &[],
        None,
    )
    .await?;

    if st == StatusCode::UNAUTHORIZED || st == StatusCode::FORBIDDEN {
        bail!("WebDAV 认证失败（401/403），请检查账号与应用密码");
    }
    if st == StatusCode::NOT_FOUND {
        bail!("云端尚未找到同步文件（请先在另一台设备点击「推送到云端」）");
    }
    if !st.is_success() {
        bail!("拉取云端备份失败（HTTP {}）", st.as_u16());
    }
    let raw_content = String::from_utf8(bytes).context("云端备份文件非有效 UTF-8 文本")?;
    let inspect = inspect_backup(&raw_content, passphrase, cfg)?;
    let synced_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    Ok(WebDavSyncResult {
        ok: true,
        message: if inspect.needs_passphrase {
            "云端备份已加密，请输入备份密码解锁预览".to_string()
        } else {
            format!("已拉取来自 {} 的云端备份，请确认差异后应用", inspect.source_platform)
        },
        synced_at,
        inspect: Some(inspect),
        raw_content: Some(raw_content),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_backup_roundtrip_preserves_machine_settings_and_detects_wrong_password() {
        let mut src = AppConfig::default();
        src.settings.enable_tun = true;
        src.settings.mixed_port = 9999;
        src.settings.local_api_enabled = true;
        src.settings.local_api_port = 19222;
        src.settings.local_api_token = "mio-src-secret".to_string();
        src.global_override = GlobalOverrideConfig {
            enabled: true,
            yaml: "hosts:\n  nas.home: 192.168.1.10\n".to_string(),
        };
        src.custom_nodes.push(CustomNode {
            id: "cn-1".to_string(),
            name: "🇺🇸 美国住宅落地".to_string(),
            source: "uri".to_string(),
            uri: "socks5://u:p@198.51.100.1:1080".to_string(),
            protocol: "socks5".to_string(),
            server: "198.51.100.1".to_string(),
            port: 1080,
            source_subscription_id: None,
            source_node_name: None,
            dialer_proxy: Some("Proxy 节点选择".to_string()),
            target_groups: vec!["AI 服务".to_string()],
            enabled: true,
            comment: "AI 专用".to_string(),
        });
        src.rules.insert(
            0,
            CustomRule {
                id: "manual-sync-1".to_string(),
                rule_type: "DOMAIN-SUFFIX".to_string(),
                payload: "claude.ai".to_string(),
                action: "AI 服务".to_string(),
                enabled: true,
                comment: "Claude".to_string(),
                no_resolve: false,
            },
        );

        let scopes = BackupScopes::default();
        let exported = export_backup(&src, &scopes, Some("MyStrongPass123")).unwrap();
        assert!(exported.encrypted);
        assert!(!exported.content.contains("198.51.100.1"));

        let mut dst = AppConfig::default();
        dst.settings.enable_tun = false;
        dst.settings.mixed_port = 7897;
        dst.settings.local_api_enabled = false;
        dst.settings.local_api_port = 19198;
        dst.settings.local_api_token = "mio-dst-secret".to_string();

        // Without passphrase -> needs_passphrase = true
        let locked = inspect_backup(&exported.content, None, &dst).unwrap();
        assert!(locked.encrypted && locked.needs_passphrase);

        // Wrong passphrase -> friendly error
        let wrong = inspect_backup(&exported.content, Some("wrong"), &dst);
        assert!(wrong.is_err());

        // Correct passphrase -> accurate diff & merge preserves machine-local settings
        let ok = inspect_backup(&exported.content, Some("MyStrongPass123"), &dst).unwrap();
        assert!(!ok.needs_passphrase);
        assert_eq!(ok.custom_nodes.added, 1);
        assert_eq!(ok.manual_rules.added, 1);
        assert!(ok.has_global_override);
        assert!(ok.global_override_enabled);
        assert_eq!(ok.global_override_lines, 2);

        apply_backup_to_config(
            &exported.content,
            Some("MyStrongPass123"),
            "merge",
            &scopes,
            &mut dst,
        )
        .unwrap();
        assert_eq!(dst.custom_nodes.len(), 1);
        assert!(dst.rules.iter().any(|r| r.payload == "claude.ai"));
        assert!(dst.global_override.enabled);
        assert!(dst.global_override.yaml.contains("nas.home"));
        // Machine-local settings untouched!
        assert!(!dst.settings.enable_tun);
        assert_eq!(dst.settings.mixed_port, 7897);
        assert!(!dst.settings.local_api_enabled);
        assert_eq!(dst.settings.local_api_port, 19198);
        assert_eq!(dst.settings.local_api_token, "mio-dst-secret");
    }
}
