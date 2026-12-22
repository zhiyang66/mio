use crate::config_gen;
use crate::mihomo::MihomoManager;
use crate::models::{
    self, AppConfig, DnsLeakServer, EnvironmentCheckItem, LeakTestResult, NodeExitProbeResult,
    NodeProbeServiceResult, RouteTestRequest, RouteTestResult,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::Local;
use reqwest::Client;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::time::{Duration, Instant};

#[cfg(windows)]
mod windows_tun;
pub mod network;

/// A running ICS service can also be used by WSL. Never infer hotspot state
/// from it or change the service, routing table or firewall here.
#[cfg(windows)]
pub fn tun_preflight() -> Option<String> {
    tun_warning(
        windows_tun::shared_access_running(),
        windows_tun::forwarding_interfaces().as_deref(),
    )
}

#[cfg(any(windows, test))]
fn tun_warning(shared: Option<bool>, forwarding: Option<&[String]>) -> Option<String> {
    let mut findings = Vec::new();
    if shared == Some(true) {
        findings.push("Windows 连接共享服务 (SharedAccess) 正在运行".to_string());
    }
    if let Some(names) = forwarding.filter(|names| !names.is_empty()) {
        findings.push(format!("{} 已开启 IPv4 转发", names.join("、")));
    }
    if !findings.is_empty() {
        findings.push("网络共享可能与 TUN 冲突。若移动热点已开启，请先关闭再试。WSL 等应用也可能使用共享服务".to_string());
    }
    if shared.is_none() || forwarding.is_none() {
        findings.push("未能完整读取 Windows 网络共享状态，请手动检查移动热点".to_string());
    }
    (!findings.is_empty()).then(|| findings.join("。") + "。")
}

#[cfg(any(windows, test))]
fn is_ignorable_forwarding_adapter(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "kaze-tun"
        || lower.starts_with("vethernet")
        || lower.contains("wsl")
        || lower.contains("hyper-v")
        || lower.contains("default switch")
        || lower.contains("docker")
        || lower.contains("tailscale")
        || lower.contains("wireguard")
        || lower.contains("zerotier")
        || lower.contains("vmware")
        || lower.contains("virtualbox")
        || lower.contains("loopback")
}

#[cfg(any(windows, test))]
pub(crate) fn check_hosts_file_exists(path: &std::path::Path) -> Option<EnvironmentCheckItem> {
    if path.is_file() {
        return None;
    }
    Some(EnvironmentCheckItem {
        id: "windows-hosts-missing".to_string(),
        severity: "warn".to_string(),
        title: "系统 hosts 文件缺失".to_string(),
        detail: format!(
            "未检测到 {}。Mihomo 默认启用 use-system-hosts，缺少该文件会触发 Windows DNS Client 1012 错误并影响域名解析稳定性。",
            path.display()
        ),
        fix_command: Some(
            "if (!(Test-Path \"$env:SystemRoot\\System32\\drivers\\etc\\hosts\")) { New-Item -ItemType File -Path \"$env:SystemRoot\\System32\\drivers\\etc\\hosts\" | Out-Null }"
                .to_string(),
        ),
    })
}

#[cfg(any(windows, test))]
pub(crate) fn build_env_checks_with_indices(
    shared: Option<bool>,
    forwarding: Option<&[(Option<u32>, String)]>,
    hosts_path: &std::path::Path,
) -> Vec<EnvironmentCheckItem> {
    let mut items = Vec::new();
    if shared == Some(true) {
        items.push(EnvironmentCheckItem {
            id: "windows-ics-running".to_string(),
            severity: "warn".to_string(),
            title: "连接共享服务 (SharedAccess) 正在运行".to_string(),
            detail: "Windows 移动热点或 ICS 网络共享可能与 TUN 虚拟网卡冲突导致断网。若未使用热点或 WSL 共享，建议关闭后再开启 TUN。".to_string(),
            fix_command: None,
        });
    }
    if let Some(entries) = forwarding {
        let non_virtual: Vec<&(Option<u32>, String)> = entries
            .iter()
            .filter(|(_, name)| !is_ignorable_forwarding_adapter(name))
            .collect();
        if !non_virtual.is_empty() {
            let names: Vec<&str> = non_virtual.iter().map(|(_, n)| n.as_str()).collect();
            let indices: Vec<String> = non_virtual
                .iter()
                .filter_map(|(idx, _)| idx.map(|i| i.to_string()))
                .collect();
            let fix_command = if indices.len() == non_virtual.len() && !indices.is_empty() {
                Some(format!(
                    "Set-NetIPInterface -InterfaceIndex {} -AddressFamily IPv4 -Forwarding Disabled",
                    indices.join(", ")
                ))
            } else {
                let sanitized_list = non_virtual
                    .iter()
                    .map(|(_, n)| {
                        let safe: String = n
                            .chars()
                            .filter(|c| !matches!(c, '\r' | '\n' | '\0' | '‘' | '’' | '‚' | '‛'))
                            .collect();
                        format!("'{}'", safe.replace('\'', "''"))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(format!(
                    "Set-NetIPInterface -InterfaceAlias {} -AddressFamily IPv4 -Forwarding Disabled",
                    sanitized_list
                ))
            };
            items.push(EnvironmentCheckItem {
                id: "windows-ipv4-forwarding".to_string(),
                severity: "warn".to_string(),
                title: "检测到残留 IPv4 转发网卡".to_string(),
                detail: format!(
                    "以下物理网卡开启了 IPv4 Forwarding：{}。可能是历史热点残留，可能干扰 TUN 路由接管。",
                    names.join("、")
                ),
                fix_command,
            });
        }
    }
    if let Some(hosts_item) = check_hosts_file_exists(hosts_path) {
        items.push(hosts_item);
    }
    if shared.is_none() || forwarding.is_none() {
        items.push(EnvironmentCheckItem {
            id: "windows-net-status-partial".to_string(),
            severity: "info".to_string(),
            title: "未能完整读取 Windows 网络共享状态".to_string(),
            detail: "部分系统服务或网卡表读取失败，请按需手动检查移动热点设置。".to_string(),
            fix_command: None,
        });
    }
    items
}

#[cfg(any(windows, test))]
pub(crate) fn build_env_checks(
    shared: Option<bool>,
    forwarding: Option<&[String]>,
    hosts_path: &std::path::Path,
) -> Vec<EnvironmentCheckItem> {
    let wrapped = forwarding.map(|list| {
        list.iter()
            .map(|n| (None, n.clone()))
            .collect::<Vec<(Option<u32>, String)>>()
    });
    build_env_checks_with_indices(shared, wrapped.as_deref(), hosts_path)
}

#[cfg(windows)]
pub fn environment_health_checks() -> Vec<EnvironmentCheckItem> {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let hosts_path = std::path::PathBuf::from(sys_root)
        .join("System32")
        .join("drivers")
        .join("etc")
        .join("hosts");
    let fwd = windows_tun::forwarding_interfaces_with_index().map(|items| {
        items
            .into_iter()
            .map(|(idx, name)| (Some(idx), name))
            .collect::<Vec<_>>()
    });
    build_env_checks_with_indices(
        windows_tun::shared_access_running(),
        fwd.as_deref(),
        &hosts_path,
    )
}

#[cfg(not(windows))]
pub fn environment_health_checks() -> Vec<EnvironmentCheckItem> {
    Vec::new()
}

const LAN_GUARD_CIDRS: &[&str] = &[
    "127.0.0.0/8",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "100.64.0.0/10",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];

fn normalize_target_host(raw: &str) -> Result<(String, String)> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        bail!("请输入要测试的域名、URL 或 IP 地址");
    }
    if s.contains("://") {
        if let Ok(parsed) = url::Url::parse(&s) {
            if let Some(host) = parsed.host_str() {
                s = host.to_string();
            }
        }
    } else {
        if let Some(pos) = s.find('/') {
            s = s[..pos].to_string();
        }
        if let Some(pos) = s.find('?') {
            s = s[..pos].to_string();
        }
        if let Some(pos) = s.find('#') {
            s = s[..pos].to_string();
        }
        // Strip :port for IPv4 or domain, or [ipv6]:port
        if s.starts_with('[') {
            if let Some(end) = s.find(']') {
                s = s[1..end].to_string();
            }
        } else if s.matches(':').count() == 1 {
            if let Some((host, port)) = s.rsplit_once(':') {
                if port.chars().all(|c| c.is_ascii_digit()) {
                    s = host.to_string();
                }
            }
        }
    }
    let clean = s
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty() {
        bail!("无法从输入中提取有效的域名或 IP");
    }
    let kind = match clean.parse::<IpAddr>() {
        Ok(IpAddr::V4(_)) => "ipv4".to_string(),
        Ok(IpAddr::V6(_)) => "ipv6".to_string(),
        Err(_) => "domain".to_string(),
    };
    Ok((clean, kind))
}

fn match_single_rule(
    rule_type: &str,
    payload: &str,
    target: &str,
    target_kind: &str,
    process_name: Option<&str>,
    source_ip: Option<&str>,
) -> Option<Option<String>> {
    let rt = rule_type.trim().to_ascii_uppercase();
    let p = payload.trim();
    if p.is_empty() {
        return None;
    }
    let is_ip = target_kind == "ipv4" || target_kind == "ipv6";
    match rt.as_str() {
        "DOMAIN" => {
            if !is_ip && target.eq_ignore_ascii_case(p) {
                Some(None)
            } else {
                None
            }
        }
        "DOMAIN-SUFFIX" => {
            if !is_ip {
                let suf = p.trim_start_matches('.').to_ascii_lowercase();
                if target == suf
                    || (target.len() > suf.len()
                        && target.ends_with(&suf)
                        && target.as_bytes()[target.len() - suf.len() - 1] == b'.')
                {
                    return Some(None);
                }
            }
            None
        }
        "DOMAIN-KEYWORD" => {
            if !is_ip && target.contains(&p.to_ascii_lowercase()) {
                Some(None)
            } else {
                None
            }
        }
        "IP-CIDR" | "IP-CIDR6" => {
            if is_ip && models::ip_matches_cidr(target, p) {
                Some(None)
            } else {
                None
            }
        }
        "SRC-IP-CIDR" => {
            if let Some(sip) = source_ip.map(|s| s.trim()).filter(|s| !s.is_empty()) {
                if models::ip_matches_cidr(sip, p) {
                    return Some(None);
                }
            }
            None
        }
        "PROCESS-NAME" => {
            if let Some(proc) = process_name.map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let p_base = p.rsplit(['/', '\\']).next().unwrap_or(p);
                let proc_base = proc.rsplit(['/', '\\']).next().unwrap_or(proc);
                if proc.eq_ignore_ascii_case(p) || proc_base.eq_ignore_ascii_case(p_base) {
                    return Some(None);
                }
            }
            None
        }
        "RULE-SET" => {
            #[cfg(feature = "desktop-tools")]
            {
                if let Some(entry) = crate::mrs::exact_match_in_ruleset(p, target, is_ip) {
                    return Some(Some(entry));
                }
            }
            None
        }
        _ => None,
    }
}

fn resolve_proxy_chain(
    action: &str,
    proxies_map: &serde_json::Map<String, Value>,
    cfg: &AppConfig,
) -> (Vec<String>, Option<String>, Option<u32>, Option<String>) {
    let mut chain = vec![action.to_string()];
    if action == "DIRECT" || action == "REJECT" {
        return (chain, Some(action.to_string()), None, None);
    }

    let mut visited: HashSet<String> = HashSet::from([action.to_string()]);
    let mut cur = action.to_string();
    for _ in 0..8 {
        let Some(obj) = proxies_map.get(&cur) else {
            break;
        };
        let Some(now) = obj
            .get("now")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        else {
            break;
        };
        if !visited.insert(now.to_string()) {
            break;
        }
        chain.push(now.to_string());
        cur = now.to_string();
    }

    let final_node = chain.last().cloned();
    let final_delay = final_node
        .as_deref()
        .and_then(|nm| proxies_map.get(nm))
        .and_then(|o| o.get("history"))
        .and_then(|h| h.as_array())
        .and_then(|arr| arr.last())
        .and_then(|item| item.get("delay"))
        .and_then(|d| d.as_u64())
        .filter(|&d| d > 0)
        .map(|d| d as u32);

    let dialer_proxy = final_node.as_deref().and_then(|nm| {
        cfg.custom_nodes
            .iter()
            .find(|c| c.enabled && c.name.trim() == nm)
            .and_then(|c| c.dialer_proxy.as_ref())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });

    (chain, final_node, final_delay, dialer_proxy)
}

/// Simulates Mio's exact rule precedence pipeline for a domain/IP (+ optional process / LAN source IP).
pub async fn test_route(
    cfg: &AppConfig,
    manager: &MihomoManager,
    req: &RouteTestRequest,
) -> Result<RouteTestResult> {
    let (target, target_kind) = normalize_target_host(&req.target)?;
    let is_ip = target_kind == "ipv4" || target_kind == "ipv6";
    let process_name = req
        .process_name
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let source_ip = req
        .source_ip
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    let proxies_map = manager.fetch_raw_proxies(cfg).await.unwrap_or_default();
    let mut notes: Vec<String> = Vec::new();
    let mode = cfg.settings.mode.trim().to_ascii_lowercase();

    let finalize = |stage: &str,
                    stage_label: &str,
                    rule_type: &str,
                    payload: &str,
                    ruleset: Option<String>,
                    entry: Option<String>,
                    comment: Option<String>,
                    action: &str,
                    extra_notes: Vec<String>|
     -> RouteTestResult {
        let (resolved_chain, final_node, final_delay, dialer_proxy) =
            resolve_proxy_chain(action, &proxies_map, cfg);
        RouteTestResult {
            normalized_target: target.clone(),
            target_kind: target_kind.clone(),
            proxy_mode: mode.clone(),
            matched_stage: stage.to_string(),
            matched_stage_label: stage_label.to_string(),
            matched_rule_type: rule_type.to_string(),
            matched_payload: payload.to_string(),
            matched_ruleset: ruleset,
            matched_entry: entry,
            matched_comment: comment,
            action: action.to_string(),
            resolved_chain,
            final_node,
            final_delay,
            dialer_proxy,
            notes: extra_notes,
        }
    };

    // Mode override check (direct / global)
    if mode == "direct" {
        notes.push("当前处于「直连 Direct」模式，所有流量均跳过分流规则直接连接。".to_string());
        return Ok(finalize(
            "mode",
            "代理模式直连",
            "MODE",
            "direct",
            None,
            None,
            Some("全局直连模式生效".to_string()),
            "DIRECT",
            notes,
        ));
    }
    if mode == "global" {
        notes.push("当前处于「全局 Global」模式，所有流量均直接走 GLOBAL 组。".to_string());
        return Ok(finalize(
            "mode",
            "代理模式全局",
            "MODE",
            "global",
            None,
            None,
            Some("全局代理模式生效".to_string()),
            "GLOBAL",
            notes,
        ));
    }

    // Check LAN-local protection guard when testing an internal IP
    if is_ip && LAN_GUARD_CIDRS.iter().any(|c| models::ip_matches_cidr(&target, c)) {
        return Ok(finalize(
            "lan_guard",
            "内网互访保护",
            "IP-CIDR",
            &target,
            None,
            None,
            Some("局域网/环回私有网段始终直连，确保路由器、NAS 与局域网设备互访正常".to_string()),
            "DIRECT",
            notes,
        ));
    }

    // ① OpenWrt LAN Device Policies (highest priority after LAN-local guard)
    if let Some(sip) = source_ip {
        for dp in cfg.device_policies.iter().filter(|p| p.enabled) {
            let cidr = dp.ip.trim();
            if cidr.is_empty() || dp.action.eq_ignore_ascii_case("FOLLOW") {
                continue;
            }
            if models::ip_matches_cidr(sip, cidr) {
                let label = if !dp.name.trim().is_empty() {
                    format!("设备策略（{}）", dp.name.trim())
                } else {
                    format!("设备策略（{}）", cidr)
                };
                return Ok(finalize(
                    "device_policy",
                    "① 局域网设备策略",
                    "SRC-IP-CIDR",
                    cidr,
                    None,
                    None,
                    Some(label),
                    dp.action.trim(),
                    notes,
                ));
            }
        }
    }

    // Compute default fallback target
    let effective_groups = if cfg.proxy_groups.is_empty() {
        models::default_proxy_groups()
    } else {
        cfg.proxy_groups.clone()
    };
    let has_any_source = cfg.subscriptions.iter().any(|s| s.enabled)
        || cfg.custom_nodes.iter().any(|n| n.enabled);
    let default_target = if !has_any_source {
        "DIRECT".to_string()
    } else if cfg.settings.use_client_rules {
        models::resolve_fallback_target_name(&effective_groups)
            .unwrap_or("DIRECT")
            .to_string()
    } else {
        let active_sub_id = cfg
            .settings
            .active_single_sub_id
            .as_deref()
            .or_else(|| cfg.subscriptions.iter().find(|s| s.enabled).map(|s| s.id.as_str()))
            .or_else(|| cfg.subscriptions.first().map(|s| s.id.as_str()));
        active_sub_id
            .and_then(|sid| {
                let insp = config_gen::inspect_subscription_yaml(sid);
                insp.groups
                    .into_iter()
                    .find(|g| g.name != "DIRECT" && g.name != "REJECT" && g.name != "广告拦截")
                    .map(|g| g.name)
            })
            .unwrap_or_else(|| {
                models::resolve_fallback_target_name(&cfg.proxy_groups)
                    .unwrap_or("Proxy 节点选择")
                    .to_string()
            })
    };

    // ② User's manual rules (always evaluated before builtin / subscription rules in both modes)
    for r in cfg
        .rules
        .iter()
        .filter(|r| r.enabled && !r.id.starts_with("builtin-"))
    {
        if let Some(entry_opt) = match_single_rule(
            &r.rule_type,
            &r.payload,
            &target,
            &target_kind,
            process_name,
            source_ip,
        ) {
            let rs = if r.rule_type.eq_ignore_ascii_case("RULE-SET") {
                Some(r.payload.clone())
            } else {
                None
            };
            return Ok(finalize(
                "manual",
                "② 我的手动规则",
                &r.rule_type,
                &r.payload,
                rs,
                entry_opt,
                if r.comment.trim().is_empty() {
                    None
                } else {
                    Some(r.comment.clone())
                },
                &r.action,
                notes,
            ));
        }
    }

    // ③ Builtin scene rules (Mode A) or Subscription rules (Mode B)
    if cfg.settings.use_client_rules {
        #[cfg(not(feature = "desktop-tools"))]
        let mut skipped_mrs = false;

        for r in cfg
            .rules
            .iter()
            .filter(|r| r.enabled && r.id.starts_with("builtin-"))
        {
            #[cfg(not(feature = "desktop-tools"))]
            if r.rule_type.eq_ignore_ascii_case("RULE-SET") {
                skipped_mrs = true;
                continue;
            }
            if let Some(entry_opt) = match_single_rule(
                &r.rule_type,
                &r.payload,
                &target,
                &target_kind,
                process_name,
                source_ip,
            ) {
                let rs = if r.rule_type.eq_ignore_ascii_case("RULE-SET") {
                    Some(r.payload.clone())
                } else {
                    None
                };
                return Ok(finalize(
                    "builtin",
                    "③ 内置场景规则",
                    &r.rule_type,
                    &r.payload,
                    rs,
                    entry_opt,
                    if r.comment.trim().is_empty() {
                        None
                    } else {
                        Some(r.comment.clone())
                    },
                    &r.action,
                    notes,
                ));
            }
        }
        #[cfg(not(feature = "desktop-tools"))]
        if skipped_mrs {
            notes.push("OpenWrt 轻量版不解码大型 .mrs 词库到内存，以上仅模拟设备策略、手动规则与显式域名规则；实际运行由 Mihomo 内核原生匹配内置规则集。".to_string());
        }
    } else if let Some(sid) = cfg
        .settings
        .active_single_sub_id
        .as_deref()
        .or_else(|| cfg.subscriptions.iter().find(|s| s.enabled).map(|s| s.id.as_str()))
        .or_else(|| cfg.subscriptions.first().map(|s| s.id.as_str()))
    {
        let raw = crate::store::read_provider_content(sid);
        if let Ok(serde_yaml::Value::Mapping(doc)) = serde_yaml::from_str::<serde_yaml::Value>(&raw)
        {
            if let Some(serde_yaml::Value::Sequence(rules)) =
                doc.get(&serde_yaml::Value::String("rules".to_string()))
            {
                for item in rules {
                    let Some(line) = item.as_str() else {
                        continue;
                    };
                    let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
                    if parts.len() >= 3 {
                        let (rt, payload, action) = (parts[0], parts[1], parts[2]);
                        if match_single_rule(rt, payload, &target, &target_kind, process_name, source_ip)
                            .is_some()
                        {
                            return Ok(finalize(
                                "subscription",
                                "③ 订阅自带规则",
                                rt,
                                payload,
                                None,
                                None,
                                Some("来自当前激活的单订阅原始规则".to_string()),
                                action,
                                notes,
                            ));
                        }
                    } else if parts.len() == 2 && parts[0].eq_ignore_ascii_case("MATCH") {
                        return Ok(finalize(
                            "fallback",
                            "④ 订阅兜底策略",
                            "MATCH",
                            "*",
                            None,
                            None,
                            Some("未命中前置规则，由订阅 MATCH 兜底".to_string()),
                            parts[1],
                            notes,
                        ));
                    }
                }
            }
        }
    }

    // ④ Fallback MATCH
    let cn_ip_resolves_domains = cfg.settings.use_client_rules
        && cfg.rules.iter().any(|r| {
            let effective_no_resolve = if r.id == "builtin-cn-ip" {
                !cfg.settings.resolve_cn_ip_for_direct
            } else {
                r.no_resolve
            };
            r.enabled
                && r.rule_type == "RULE-SET"
                && r.payload == "geoip-cn"
                && !effective_no_resolve
        });
    if !is_ip && cn_ip_resolves_domains {
        notes.push("注：当前已开启国内 DNS 解析判定大陆 IP（geoip-cn 未启用 no-resolve），实际连接经阿里/腾讯 DoH 解析后若命中大陆 IP 会直接走 DIRECT。".to_string());
    }
    Ok(finalize(
        "fallback",
        "④ 兜底策略",
        "MATCH",
        "*",
        None,
        None,
        Some("未命中以上所有规则，按默认兜底策略出站".to_string()),
        &default_target,
        notes,
    ))
}

async fn probe_exit_ip(client: &Client) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u32>,
) {
    // Primary: ipwho.is (HTTPS, clean JSON with connection/ASN/type info)
    let t0 = Instant::now();
    if let Ok(resp) = client
        .get("https://ipwho.is/?lang=zh-CN")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        if resp.status().is_success() {
            let ms = t0.elapsed().as_millis() as u32;
            if let Ok(v) = resp.json::<Value>().await {
                if v.get("success").and_then(|b| b.as_bool()).unwrap_or(false) {
                    let ip = v.get("ip").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let country = v.get("country").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let cc = v.get("country_code").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let region = v.get("region").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let city = v.get("city").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let conn = v.get("connection");
                    let asn = conn
                        .and_then(|c| c.get("asn"))
                        .and_then(|x| x.as_u64())
                        .map(|n| format!("AS{}", n));
                    let isp = conn
                        .and_then(|c| c.get("isp").or_else(|| c.get("org")))
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    let ip_type = classify_ip_type(isp.as_deref(), None);
                    return (ip, country, cc, region, city, asn, isp, Some(ip_type), Some(ms));
                }
            }
        }
    }

    // Secondary: ip-api.com (includes explicit `hosting` boolean!)
    let t1 = Instant::now();
    if let Ok(resp) = client
        .get("http://ip-api.com/json/?lang=zh-CN&fields=status,country,countryCode,regionName,city,isp,org,as,hosting,query")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        if resp.status().is_success() {
            let ms = t1.elapsed().as_millis() as u32;
            if let Ok(v) = resp.json::<Value>().await {
                if v.get("status").and_then(|s| s.as_str()) == Some("success") {
                    let ip = v.get("query").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let country = v.get("country").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let cc = v.get("countryCode").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let region = v.get("regionName").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let city = v.get("city").and_then(|x| x.as_str()).map(|s| s.to_string());
                    let asn = v
                        .get("as")
                        .and_then(|x| x.as_str())
                        .and_then(|s| s.split_whitespace().next())
                        .map(|s| s.to_string());
                    let isp = v
                        .get("isp")
                        .or_else(|| v.get("org"))
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    let hosting = v.get("hosting").and_then(|b| b.as_bool());
                    let ip_type = classify_ip_type(isp.as_deref(), hosting);
                    return (ip, country, cc, region, city, asn, isp, Some(ip_type), Some(ms));
                }
            }
        }
    }

    // Tertiary: Cloudflare trace (minimal IP + country fallback)
    let t2 = Instant::now();
    if let Ok(resp) = client
        .get("https://www.cloudflare.com/cdn-cgi/trace")
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        if resp.status().is_success() {
            let ms = t2.elapsed().as_millis() as u32;
            if let Ok(txt) = resp.text().await {
                let mut ip = None;
                let mut cc = None;
                for line in txt.lines() {
                    if let Some(v) = line.strip_prefix("ip=") {
                        ip = Some(v.trim().to_string());
                    } else if let Some(v) = line.strip_prefix("loc=") {
                        cc = Some(v.trim().to_string());
                    }
                }
                if ip.is_some() {
                    return (ip, cc.clone(), cc, None, None, None, None, Some("unknown".to_string()), Some(ms));
                }
            }
        }
    }

    (None, None, None, None, None, None, None, None, None)
}

fn classify_ip_type(isp: Option<&str>, hosting_flag: Option<bool>) -> String {
    if let Some(is_hosting) = hosting_flag {
        return if is_hosting {
            "datacenter".to_string()
        } else {
            "residential".to_string()
        };
    }
    let Some(s) = isp else {
        return "unknown".to_string();
    };
    let lower = s.to_ascii_lowercase();
    let dc_keywords = [
        "amazon", "aws", "google cloud", "microsoft", "azure", "digitalocean",
        "vultr", "linode", "akamai connected", "ovh", "hetzner", "oracle",
        "alibaba", "tencent", "cloudflare", "datacamp", "m247", "choopa",
        "zenlayer", "colocrossing", "hostinger", "racknerd", "server", "hosting",
        "cloud", "vps", "datacenter", "data center",
    ];
    if dc_keywords.iter().any(|kw| lower.contains(kw)) {
        "datacenter".to_string()
    } else {
        "residential".to_string()
    }
}

async fn probe_openai(client: &Client) -> NodeProbeServiceResult {
    let t0 = Instant::now();
    match client
        .get("https://api.openai.com/v1/models")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        Ok(resp) => {
            let ms = t0.elapsed().as_millis() as u32;
            let code = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default().to_ascii_lowercase();
            if code == 401 || code == 200 {
                NodeProbeServiceResult {
                    id: "openai".to_string(),
                    name: "OpenAI / ChatGPT".to_string(),
                    status: "ok".to_string(),
                    detail: "地区支持（API 可用）".to_string(),
                    latency_ms: Some(ms),
                }
            } else if body.contains("unsupported_country") || code == 403 {
                NodeProbeServiceResult {
                    id: "openai".to_string(),
                    name: "OpenAI / ChatGPT".to_string(),
                    status: "blocked".to_string(),
                    detail: if body.contains("unsupported_country") {
                        "地区不支持".to_string()
                    } else {
                        "IP 被 Cloudflare/风控拦截 (403)".to_string()
                    },
                    latency_ms: Some(ms),
                }
            } else {
                NodeProbeServiceResult {
                    id: "openai".to_string(),
                    name: "OpenAI / ChatGPT".to_string(),
                    status: "partial".to_string(),
                    detail: format!("HTTP {}", code),
                    latency_ms: Some(ms),
                }
            }
        }
        Err(_) => NodeProbeServiceResult {
            id: "openai".to_string(),
            name: "OpenAI / ChatGPT".to_string(),
            status: "error".to_string(),
            detail: "连接超时或不可达".to_string(),
            latency_ms: None,
        },
    }
}

async fn probe_claude(client: &Client) -> NodeProbeServiceResult {
    let t0 = Instant::now();
    match client
        .get("https://claude.ai/login")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        Ok(resp) => {
            let ms = t0.elapsed().as_millis() as u32;
            let code = resp.status().as_u16();
            let final_url = resp.url().to_string().to_ascii_lowercase();
            let body = resp.text().await.unwrap_or_default().to_ascii_lowercase();
            if final_url.contains("app-unavailable")
                || body.contains("app-unavailable-in-region")
                || body.contains("not available in your")
            {
                NodeProbeServiceResult {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    status: "blocked".to_string(),
                    detail: "当前地区不受支持".to_string(),
                    latency_ms: Some(ms),
                }
            } else if code < 400 {
                NodeProbeServiceResult {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    status: "ok".to_string(),
                    detail: "可正常访问".to_string(),
                    latency_ms: Some(ms),
                }
            } else if code == 403 {
                NodeProbeServiceResult {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    status: "partial".to_string(),
                    detail: "触发人机验证 (403)".to_string(),
                    latency_ms: Some(ms),
                }
            } else {
                NodeProbeServiceResult {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    status: "partial".to_string(),
                    detail: format!("HTTP {}", code),
                    latency_ms: Some(ms),
                }
            }
        }
        Err(_) => NodeProbeServiceResult {
            id: "claude".to_string(),
            name: "Claude".to_string(),
            status: "error".to_string(),
            detail: "连接超时或不可达".to_string(),
            latency_ms: None,
        },
    }
}

async fn probe_gemini(client: &Client) -> NodeProbeServiceResult {
    let t0 = Instant::now();
    match client
        .get("https://gemini.google.com/")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        Ok(resp) => {
            let ms = t0.elapsed().as_millis() as u32;
            let code = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            if body.contains("45631641") || body.contains("isn't currently supported in your country") {
                NodeProbeServiceResult {
                    id: "gemini".to_string(),
                    name: "Google / Gemini".to_string(),
                    status: "blocked".to_string(),
                    detail: "地区暂不支持 Gemini".to_string(),
                    latency_ms: Some(ms),
                }
            } else if code < 400 {
                NodeProbeServiceResult {
                    id: "gemini".to_string(),
                    name: "Google / Gemini".to_string(),
                    status: "ok".to_string(),
                    detail: "支持访问".to_string(),
                    latency_ms: Some(ms),
                }
            } else {
                NodeProbeServiceResult {
                    id: "gemini".to_string(),
                    name: "Google / Gemini".to_string(),
                    status: "blocked".to_string(),
                    detail: format!("受限 (HTTP {})", code),
                    latency_ms: Some(ms),
                }
            }
        }
        Err(_) => NodeProbeServiceResult {
            id: "gemini".to_string(),
            name: "Google / Gemini".to_string(),
            status: "error".to_string(),
            detail: "连接超时或不可达".to_string(),
            latency_ms: None,
        },
    }
}

async fn probe_youtube(client: &Client) -> NodeProbeServiceResult {
    let t0 = Instant::now();
    match client
        .get("https://www.youtube.com/premium")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        Ok(resp) => {
            let ms = t0.elapsed().as_millis() as u32;
            let code = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            if code >= 400 {
                NodeProbeServiceResult {
                    id: "youtube".to_string(),
                    name: "YouTube".to_string(),
                    status: "blocked".to_string(),
                    detail: format!("不可用 (HTTP {})", code),
                    latency_ms: Some(ms),
                }
            } else if body.contains("Premium is not available in your country") {
                NodeProbeServiceResult {
                    id: "youtube".to_string(),
                    name: "YouTube".to_string(),
                    status: "partial".to_string(),
                    detail: "视频可用（不含 Premium）".to_string(),
                    latency_ms: Some(ms),
                }
            } else {
                NodeProbeServiceResult {
                    id: "youtube".to_string(),
                    name: "YouTube".to_string(),
                    status: "ok".to_string(),
                    detail: "完整可用".to_string(),
                    latency_ms: Some(ms),
                }
            }
        }
        Err(_) => NodeProbeServiceResult {
            id: "youtube".to_string(),
            name: "YouTube".to_string(),
            status: "error".to_string(),
            detail: "连接超时或不可达".to_string(),
            latency_ms: None,
        },
    }
}

async fn probe_netflix(client: &Client) -> NodeProbeServiceResult {
    let t0 = Instant::now();
    // 70143836 = Breaking Bad (non-original full catalog test), 80018499 = Netflix Original
    let full_res = client
        .get("https://www.netflix.com/title/70143836")
        .timeout(Duration::from_secs(6))
        .send()
        .await;
    match full_res {
        Ok(resp) => {
            let ms = t0.elapsed().as_millis() as u32;
            let code = resp.status().as_u16();
            if code == 200 {
                return NodeProbeServiceResult {
                    id: "netflix".to_string(),
                    name: "Netflix".to_string(),
                    status: "ok".to_string(),
                    detail: "完整解锁（含非自制剧）".to_string(),
                    latency_ms: Some(ms),
                };
            }
            if code == 404 {
                if let Ok(orig) = client
                    .get("https://www.netflix.com/title/80018499")
                    .timeout(Duration::from_secs(5))
                    .send()
                    .await
                {
                    if orig.status().as_u16() == 200 {
                        return NodeProbeServiceResult {
                            id: "netflix".to_string(),
                            name: "Netflix".to_string(),
                            status: "partial".to_string(),
                            detail: "仅解锁自制剧".to_string(),
                            latency_ms: Some(ms),
                        };
                    }
                }
            }
            NodeProbeServiceResult {
                id: "netflix".to_string(),
                name: "Netflix".to_string(),
                status: "blocked".to_string(),
                detail: format!("未解锁 (HTTP {})", code),
                latency_ms: Some(ms),
            }
        }
        Err(_) => NodeProbeServiceResult {
            id: "netflix".to_string(),
            name: "Netflix".to_string(),
            status: "error".to_string(),
            detail: "连接超时或不可达".to_string(),
            latency_ms: None,
        },
    }
}

async fn probe_disney(client: &Client) -> NodeProbeServiceResult {
    let t0 = Instant::now();
    match client
        .get("https://www.disneyplus.com/")
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        Ok(resp) => {
            let ms = t0.elapsed().as_millis() as u32;
            let code = resp.status().as_u16();
            let final_url = resp.url().to_string().to_ascii_lowercase();
            if final_url.contains("unavailable") || code == 403 || code == 451 {
                NodeProbeServiceResult {
                    id: "disney".to_string(),
                    name: "Disney+".to_string(),
                    status: "blocked".to_string(),
                    detail: "地区不可用".to_string(),
                    latency_ms: Some(ms),
                }
            } else if code < 400 {
                NodeProbeServiceResult {
                    id: "disney".to_string(),
                    name: "Disney+".to_string(),
                    status: "ok".to_string(),
                    detail: "可正常访问".to_string(),
                    latency_ms: Some(ms),
                }
            } else {
                NodeProbeServiceResult {
                    id: "disney".to_string(),
                    name: "Disney+".to_string(),
                    status: "partial".to_string(),
                    detail: format!("HTTP {}", code),
                    latency_ms: Some(ms),
                }
            }
        }
        Err(_) => NodeProbeServiceResult {
            id: "disney".to_string(),
            name: "Disney+".to_string(),
            status: "error".to_string(),
            detail: "连接超时或不可达".to_string(),
            latency_ms: None,
        },
    }
}

/// Home checks the current outbound. Node details explicitly target an isolated physical node.
pub async fn probe_outbound(cfg: &AppConfig, manager: &MihomoManager, node: &str, specific: bool) -> Result<Value> {
    static LAST: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Instant>>> =
        std::sync::LazyLock::new(Default::default);
    let target = node.trim();
    if target.is_empty() || !manager.is_running().await.0 {
        bail!("内核或出站节点尚未就绪");
    }
    let _guard = manager.acquire_probe_lock().await;
    let direct = target == "DIRECT";
    let pool = manager.get_proxies(cfg).await?;
    let active = pool.groups.first().and_then(|g| g.resolved_now.as_deref().or(g.now.as_deref()));
    let idle_direct = pool.groups.is_empty() && pool.all_nodes.is_empty();
    if specific {
        if direct || cfg.settings.mode == "direct" || !pool.all_nodes.iter().any(|n| n.name == target) {
            bail!("请确认节点已加载且未启用直连模式");
        }
    } else if cfg.settings.mode == "direct" || idle_direct {
        if !direct { bail!("当前出站已切换为直连，请刷新后重试"); }
    } else if active != Some(target) {
        bail!("当前策略组出站已变化，请刷新后重新检测");
    }
    let port = if direct && (cfg.settings.mode == "direct" || idle_direct) {
        cfg.settings.mixed_port
    } else {
        manager.select_probe_node(cfg, target).await.context("无法确认指定出口，请检查节点是否已加载")?;
        config_gen::probe_port(cfg)
    };
    // Enforce per-node cooldown only AFTER validation succeeds so stale UI errors never lock out retries
    // and checking Node A in NodeDetailModal does not block checking Node B.
    {
        let mut map = LAST.lock().map_err(|_| anyhow!("探测状态不可用"))?;
        map.retain(|_, at| at.elapsed() < Duration::from_secs(60));
        if map.get(target).is_some_and(|at| at.elapsed() < Duration::from_secs(15)) {
            bail!("同一出口 15 秒内已检测过，请稍后再试");
        }
        map.insert(target.to_string(), Instant::now());
    }
    let client = Client::builder()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))?)
        .timeout(Duration::from_secs(5))
        .build()?;
    let quality = async {
        let mut samples = Vec::new();
        for _ in 0..3 {
            let start = Instant::now();
            if let Ok(resp) = client.get("https://www.gstatic.com/generate_204").timeout(Duration::from_secs(3)).send().await {
                if resp.status().as_u16() == 204 { samples.push(start.elapsed().as_millis() as u64); }
            }
        }
        samples
    };
    let ((ip,country,code,region,city,asn,isp,_,_),samples) = tokio::join!(probe_exit_ip(&client),quality);
    let exit = ip.filter(|s| s.parse::<IpAddr>().is_ok()).context("未取得有效出口 IP")?;
    Ok(serde_json::json!({"node":target,"direct":direct,"ip":exit,"country":country.or(code),"region":region,
        "city":city,"asn":asn,"isp":isp,"samples":samples,"checkedAt":Local::now().format("%H:%M:%S").to_string()}))
}

/// Use the isolated loopback listener for the full AI and streaming check.
pub async fn probe_node_exit(
    cfg: &AppConfig,
    manager: &MihomoManager,
    node_name: &str,
) -> Result<NodeExitProbeResult> {
    let target = node_name.trim();
    if target.is_empty() {
        bail!("节点名称不能为空");
    }
    let (running, _) = manager.is_running().await;
    if !running {
        bail!("Mihomo 内核未运行，请先启动内核后再检测节点出口");
    }

    let _guard = manager.acquire_probe_lock().await;
    manager
        .select_probe_node(cfg, target)
        .await
        .with_context(|| {
            format!(
                "无法切换探测通道至节点「{}」（请先重载配置或确认节点仍在列表中）",
                target
            )
        })?;

    let port = config_gen::probe_port(cfg);
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{}", port))
        .map_err(|e| anyhow!("构建探测代理失败: {}", e))?;
    let client = Client::builder()
        .proxy(proxy)
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .timeout(Duration::from_secs(7))
        .build()
        .context("初始化探测 HTTP 客户端失败")?;

    let (ip_info, openai, claude, gemini, youtube, netflix, disney) = tokio::join!(
        probe_exit_ip(&client),
        probe_openai(&client),
        probe_claude(&client),
        probe_gemini(&client),
        probe_youtube(&client),
        probe_netflix(&client),
        probe_disney(&client),
    );

    let dialer_proxy = cfg
        .custom_nodes
        .iter()
        .find(|n| n.enabled && n.name.trim() == target)
        .and_then(|n| n.dialer_proxy.as_ref())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (exit_ip, country, country_code, region, city, asn, isp, ip_type, latency_ms) = ip_info;
    Ok(NodeExitProbeResult {
        node_name: target.to_string(),
        dialer_proxy,
        exit_ip,
        country,
        country_code,
        region,
        city,
        asn,
        isp,
        ip_type,
        latency_ms,
        services: vec![openai, claude, gemini, youtube, netflix, disney],
        checked_at: Local::now().format("%H:%M:%S").to_string(),
    })
}

// ---------- DNS / IPv6 / WebRTC (STUN) Leak Check ----------

fn parse_cf_trace(body: &str) -> (Option<String>, Option<String>) {
    let mut ip = None;
    let mut loc = None;
    for line in body.lines() {
        if let Some(val) = line.strip_prefix("ip=") {
            let t = val.trim();
            if !t.is_empty() {
                ip = Some(t.to_string());
            }
        } else if let Some(val) = line.strip_prefix("loc=") {
            let t = val.trim();
            if !t.is_empty() {
                loc = Some(t.to_uppercase());
            }
        }
    }
    (ip, loc)
}

const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;

fn build_stun_binding_request(txn_id: &[u8; 12]) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    pkt[0..2].copy_from_slice(&0x0001u16.to_be_bytes()); // Binding Request
    pkt[2..4].copy_from_slice(&0x0000u16.to_be_bytes()); // Length = 0
    pkt[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    pkt[8..20].copy_from_slice(txn_id);
    pkt
}

fn parse_stun_binding_response(buf: &[u8], expected_txn: &[u8; 12]) -> Option<IpAddr> {
    if buf.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([buf[0], buf[1]]);
    let msg_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let cookie = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if msg_type != 0x0101 || cookie != STUN_MAGIC_COOKIE || &buf[8..20] != expected_txn {
        return None;
    }
    let end = (20 + msg_len).min(buf.len());
    let mut pos = 20;
    let mut mapped_fallback = None;
    while pos + 4 <= end {
        let attr_type = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let attr_len = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) as usize;
        pos += 4;
        if pos + attr_len > end {
            break;
        }
        let val = &buf[pos..pos + attr_len];
        if attr_type == 0x0020 && attr_len >= 8 {
            // XOR-MAPPED-ADDRESS
            let family = val[1];
            if family == 0x01 {
                let cookie_bytes = STUN_MAGIC_COOKIE.to_be_bytes();
                let ip = std::net::Ipv4Addr::new(
                    val[4] ^ cookie_bytes[0],
                    val[5] ^ cookie_bytes[1],
                    val[6] ^ cookie_bytes[2],
                    val[7] ^ cookie_bytes[3],
                );
                return Some(IpAddr::V4(ip));
            } else if family == 0x02 && attr_len >= 20 {
                let mut mask = [0u8; 16];
                mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
                mask[4..16].copy_from_slice(expected_txn);
                let mut ip_bytes = [0u8; 16];
                for i in 0..16 {
                    ip_bytes[i] = val[4 + i] ^ mask[i];
                }
                return Some(IpAddr::V6(std::net::Ipv6Addr::from(ip_bytes)));
            }
        } else if attr_type == 0x0001 && attr_len >= 8 {
            // MAPPED-ADDRESS fallback
            let family = val[1];
            if family == 0x01 {
                mapped_fallback = Some(IpAddr::V4(std::net::Ipv4Addr::new(
                    val[4], val[5], val[6], val[7],
                )));
            } else if family == 0x02 && attr_len >= 20 {
                let mut ip_bytes = [0u8; 16];
                ip_bytes.copy_from_slice(&val[4..20]);
                mapped_fallback = Some(IpAddr::V6(std::net::Ipv6Addr::from(ip_bytes)));
            }
        }
        // Attributes are padded to 4-byte boundaries
        let padded = (attr_len + 3) & !3;
        pos += padded;
    }
    mapped_fallback
}

async fn run_stun_udp_probe() -> Result<IpAddr, String> {
    let servers = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];
    let uid = uuid::Uuid::new_v4();
    let mut txn = [0u8; 12];
    txn.copy_from_slice(&uid.as_bytes()[..12]);
    let req = build_stun_binding_request(&txn);

    let mut last_err = "STUN 服务无响应".to_string();
    for srv in servers {
        let Ok(addr_iter) = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::lookup_host(srv),
        )
        .await
        else {
            last_err = format!("解析 {} 超时", srv);
            continue;
        };
        let Ok(addrs_iter) = addr_iter else {
            last_err = format!("无法解析 {}", srv);
            continue;
        };
        let addrs: Vec<std::net::SocketAddr> = addrs_iter.collect();
        let Some(&target) = addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
        else {
            continue;
        };
        let bind_addr = if target.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
        let Ok(sock) = tokio::net::UdpSocket::bind(bind_addr).await else {
            last_err = "创建 UDP 套接字失败".to_string();
            continue;
        };
        if sock.connect(target).await.is_err() || sock.send(&req).await.is_err() {
            last_err = format!("发送 STUN 请求至 {} 失败", srv);
            continue;
        }
        let mut buf = [0u8; 512];
        match tokio::time::timeout(Duration::from_millis(2500), sock.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                if let Some(ip) = parse_stun_binding_response(&buf[..n], &txn) {
                    return Ok(ip);
                }
                last_err = format!("{} 返回的 STUN 响应无法解析", srv);
            }
            _ => {
                last_err = format!("{} UDP 响应超时（可能被防火墙拦截）", srv);
            }
        }
    }
    Err(last_err)
}

async fn fetch_cf_trace(client: &Client) -> (Option<String>, Option<String>) {
    let Ok(resp) = client
        .get("https://www.cloudflare.com/cdn-cgi/trace")
        .timeout(Duration::from_secs(5))
        .send()
        .await
    else {
        return (None, None);
    };
    if !resp.status().is_success() {
        return (None, None);
    }
    let Ok(body) = resp.text().await else {
        return (None, None);
    };
    parse_cf_trace(&body)
}

async fn fetch_ipv6(client: &Client) -> Option<String> {
    let resp = client
        .get("https://v6.ident.me")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    let trimmed = text.trim();
    match trimmed.parse::<IpAddr>() {
        Ok(IpAddr::V6(addr)) => Some(addr.to_string()),
        _ => None,
    }
}

async fn fetch_edns_resolver(client: &Client) -> Result<DnsLeakServer, String> {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    // Note: ip-api.com free EDNS endpoint only serves HTTP (TLS handshakes fail).
    let urls = [
        format!("http://{}.edns.ip-api.com/json", &nonce[..12]),
        "http://edns.ip-api.com/json".to_string(),
    ];
    let mut last_err = "DNS 解析器探测超时".to_string();
    for url in urls {
        match client.get(&url).timeout(Duration::from_secs(5)).send().await {
            Ok(resp) if resp.status().is_success() => {
                let Ok(bytes) = resp.bytes().await else {
                    last_err = "读取 DNS 探测响应失败".to_string();
                    continue;
                };
                if bytes.len() > 32 * 1024 {
                    last_err = "DNS 探测响应体异常过大".to_string();
                    continue;
                }
                if let Ok(json) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(dns) = json.get("dns") {
                        let ip = dns
                            .get("ip")
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| s.parse::<IpAddr>().is_ok());
                        if let Some(ip) = ip {
                            let geo = dns
                                .get("geo")
                                .and_then(|v| v.as_str())
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            return Ok(DnsLeakServer {
                                ip,
                                country: geo,
                                isp: None,
                            });
                        }
                    }
                }
            }
            Ok(resp) => {
                last_err = format!("edns.ip-api.com 返回 HTTP {}", resp.status().as_u16());
            }
            Err(e) => {
                last_err = format!("DNS 探测请求失败: {}", e);
            }
        }
    }
    Err(last_err)
}

fn classify_leak_risk(
    dns_leak: Option<bool>,
    ipv6_leak: Option<bool>,
    webrtc_leak: Option<bool>,
    has_any_signal: bool,
) -> (String, String) {
    let mut warnings = Vec::new();
    if dns_leak == Some(true) {
        warnings.push("DNS 解析出口位于境内");
    }
    if ipv6_leak == Some(true) {
        warnings.push("IPv6 流量疑似绕过代理");
    }
    if webrtc_leak == Some(true) {
        warnings.push("WebRTC UDP 暴露直连公网 IP");
    }
    if !warnings.is_empty() {
        return (
            "warn".to_string(),
            format!("发现潜在泄露风险：{}。", warnings.join("、")),
        );
    }
    if !has_any_signal {
        return (
            "unknown".to_string(),
            "探测结果不完整，请检查网络连接与内核运行状态后重试。".to_string(),
        );
    }
    (
        "safe".to_string(),
        "未发现明显的 DNS / IPv6 / WebRTC 泄露。".to_string(),
    )
}

pub async fn run_leak_test(cfg: &AppConfig, manager: &MihomoManager) -> Result<LeakTestResult> {
    let (running, _) = manager.is_running().await;
    let blocking_port_conflict = manager.has_blocking_port_conflict().await;
    let os_client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(6))
        .build()
        .context("创建系统路径探测客户端失败")?;

    let proxy_client = if running && cfg.settings.mixed_port > 0 && !blocking_port_conflict {
        reqwest::Proxy::all(format!("http://127.0.0.1:{}", cfg.settings.mixed_port))
            .ok()
            .and_then(|p| {
                Client::builder()
                    .proxy(p)
                    .timeout(Duration::from_secs(6))
                    .build()
                    .ok()
            })
    } else {
        None
    };

    // Under TUN mode, raw `.no_proxy()` sockets still route into `kaze-tun`, so direct-vs-proxy
    // comparison needs an explicit DIRECT reference via the isolated `__MioProbe` listener.
    let _probe_guard = if running && cfg.settings.enable_tun {
        Some(manager.acquire_probe_lock().await)
    } else {
        None
    };
    let true_direct_client = if running
        && cfg.settings.enable_tun
        && manager.select_probe_node(cfg, "DIRECT").await.is_ok()
    {
        reqwest::Proxy::all(format!("http://127.0.0.1:{}", config_gen::probe_port(cfg)))
            .ok()
            .and_then(|p| {
                Client::builder()
                    .proxy(p)
                    .timeout(Duration::from_secs(6))
                    .build()
                    .ok()
            })
    } else {
        None
    };
    let direct_ref_client = true_direct_client.as_ref().unwrap_or(&os_client);

    let proxy_trace_fut = async {
        match proxy_client.as_ref() {
            Some(c) => fetch_cf_trace(c).await,
            None => (None, None),
        }
    };
    let proxy_v6_fut = async {
        match proxy_client.as_ref() {
            Some(c) => fetch_ipv6(c).await,
            None => None,
        }
    };
    let os_v6_fut = async {
        if true_direct_client.is_some() {
            fetch_ipv6(&os_client).await
        } else {
            None
        }
    };

    let (
        (proxy_exit_ip, proxy_exit_country),
        (direct_exit_ip, direct_exit_country),
        ipv6_address_direct,
        ipv6_address_proxy,
        ipv6_address_os,
        edns_res,
        stun_res,
    ) = tokio::join!(
        proxy_trace_fut,
        fetch_cf_trace(direct_ref_client),
        fetch_ipv6(direct_ref_client),
        proxy_v6_fut,
        os_v6_fut,
        fetch_edns_resolver(&os_client),
        run_stun_udp_probe(),
    );
    drop(_probe_guard);

    let (dns_servers, dns_leak, dns_note) = match edns_res {
        Ok(server) => {
            let geo_lower = server.country.as_deref().unwrap_or("").to_lowercase();
            let is_cn_dns = geo_lower.contains("china") || geo_lower.contains("中国");
            let proxy_is_foreign = proxy_exit_country
                .as_deref()
                .map(|c| !c.eq_ignore_ascii_case("CN"))
                .unwrap_or(false);
            if !cfg.settings.enable_tun {
                // Without TUN, raw OS DNS naturally hits the local ISP resolver while browsers
                // using HTTP/SOCKS system proxy send hostnames directly to Mihomo.
                let note = "当前未开启 TUN，系统原生 DNS 默认直连本地解析器；浏览器经系统代理时域名由代理远程解析。如需接管全系统 DNS 请开启 TUN。".to_string();
                (vec![server], None, Some(note))
            } else {
                let leak = if proxy_is_foreign && is_cn_dns {
                    Some(true)
                } else if proxy_exit_country.is_some() {
                    Some(false)
                } else {
                    None
                };
                let note = if leak == Some(true) {
                    if cfg.settings.resolve_cn_ip_for_direct {
                        Some(
                            "检测到 TUN 模式下系统 DNS 递归解析位于中国大陆。当前已开启「使用国内 DNS 解析判定大陆 IP」，未收录域名经阿里/腾讯 DoH 解析属正常预期；如需严格防泄露，可在设置中关闭该开关。"
                                .to_string(),
                        )
                    } else {
                        Some(
                            "检测到 TUN 模式下系统 DNS 递归解析位于中国大陆，而代理出口在境外；请检查 Fake-IP 与 geoip-cn no-resolve 或覆写配置。"
                                .to_string(),
                        )
                    }
                } else {
                    Some("已通过当前 TUN 网络路径探测递归 DNS 出口。".to_string())
                };
                (vec![server], leak, note)
            }
        }
        Err(e) => (Vec::new(), None, Some(e)),
    };

    let ipv6_leak = if !cfg.settings.enable_tun {
        // Without TUN, raw OS IPv6 sockets naturally use ISP IPv6; treat as informational.
        None
    } else {
        let observed_os_v6 = ipv6_address_os.as_ref();
        match (observed_os_v6, ipv6_address_direct.as_ref(), ipv6_address_proxy.as_ref()) {
            (None, _, _) if proxy_exit_ip.is_some() || direct_exit_ip.is_some() => Some(false),
            (Some(os_v6), _, Some(p_v6)) if os_v6 == p_v6 => Some(false),
            (Some(os_v6), Some(d_v6), Some(p_v6)) if os_v6 == d_v6 && d_v6 != p_v6 => Some(true),
            (Some(_), _, None) if proxy_exit_ip.is_some() && !cfg.settings.ipv6 => Some(true),
            (Some(os_v6), Some(d_v6), None) if os_v6 == d_v6 && proxy_exit_ip.is_some() => {
                Some(true)
            }
            _ => None,
        }
    };

    let (webrtc_mapped_ip, webrtc_leak, webrtc_note) = match stun_res {
        Ok(ip) => {
            let ip_s = ip.to_string();
            let leak = if proxy_exit_ip.as_deref() == Some(ip_s.as_str()) {
                Some(false)
            } else if direct_exit_ip.as_deref() == Some(ip_s.as_str())
                && proxy_exit_ip.is_some()
                && proxy_exit_ip != direct_exit_ip
            {
                Some(true)
            } else if !cfg.settings.enable_tun
                && proxy_exit_ip.is_some()
                && direct_exit_ip.is_none()
            {
                Some(true)
            } else {
                None
            };
            let note = if leak == Some(true) && !cfg.settings.enable_tun {
                Some(
                    "当前仅开启系统代理（未开启 TUN），UDP STUN 流量绕过 HTTP 代理直连暴露公网 IP。开启 TUN 可接管 UDP。"
                        .to_string(),
                )
            } else if leak == Some(true) {
                Some("UDP STUN 映射地址与直连公网 IP 一致，未经过代理，请检查规则或 UDP 转发策略。".to_string())
            } else if leak == Some(false) {
                Some("UDP STUN 映射地址与代理出口一致，未暴露真实公网 IP。".to_string())
            } else {
                Some("已获取 UDP STUN 映射地址（部分节点 TCP/UDP 出口 IP 可能不同）。".to_string())
            };
            (Some(ip_s), leak, note)
        }
        Err(e) => (None, None, Some(e)),
    };

    let has_any_signal = proxy_exit_ip.is_some()
        || direct_exit_ip.is_some()
        || !dns_servers.is_empty()
        || webrtc_mapped_ip.is_some();
    let (risk_level, summary) = classify_leak_risk(dns_leak, ipv6_leak, webrtc_leak, has_any_signal);

    Ok(LeakTestResult {
        tested_at: Local::now().timestamp(),
        proxy_exit_ip,
        proxy_exit_country,
        direct_exit_ip,
        direct_exit_country,
        dns_servers,
        dns_leak,
        dns_note,
        ipv6_address_direct,
        ipv6_address_proxy,
        ipv6_leak,
        webrtc_mapped_ip,
        webrtc_leak,
        webrtc_note,
        risk_level,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CustomRule, DevicePolicy};

    #[test]
    fn tun_preflight_reports_independent_signals_and_partial_failures() {
        assert!(tun_warning(Some(false), Some(&[])).is_none());
        let ics = tun_warning(Some(true), Some(&[])).unwrap();
        assert!(ics.contains("SharedAccess") && !ics.contains("IPv4"));
        let names = ["以太网".into(), "kaze-tun".into()];
        let forwarding = tun_warning(Some(false), Some(&names)).unwrap();
        assert!(forwarding.contains("以太网、kaze-tun") && !forwarding.contains("SharedAccess"));
        let both = tun_warning(Some(true), Some(&names)).unwrap();
        assert!(both.contains("SharedAccess") && both.contains("IPv4"));
        let partial = tun_warning(None, Some(&names)).unwrap();
        assert!(partial.contains("未能完整") && partial.contains("IPv4"));
        assert!(tun_warning(None, None).unwrap().contains("未能完整"));
    }

    #[tokio::test]
    async fn route_simulation_follows_exact_priority_order() {
        let mut cfg = AppConfig::default();
        cfg.subscriptions.push(crate::models::Subscription {
            id: "sub-1".to_string(),
            name: "Test".to_string(),
            kind: "http".to_string(),
            url: "https://example.com/sub.yaml".to_string(),
            role: "primary".to_string(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });
        cfg.device_policies.push(DevicePolicy {
            id: "dp-1".to_string(),
            ip: "192.168.1.88/32".to_string(),
            mac: String::new(),
            name: "客厅电视".to_string(),
            action: "Streaming 流媒体".to_string(),
            enabled: true,
        });
        cfg.rules.insert(
            0,
            CustomRule {
                id: "manual-1".to_string(),
                rule_type: "DOMAIN-SUFFIX".to_string(),
                payload: "mycorp.internal".to_string(),
                action: "DIRECT".to_string(),
                enabled: true,
                comment: "公司内网直连".to_string(),
                no_resolve: false,
            },
        );
        let mgr = MihomoManager::new();

        // ① LAN Device Policy beats manual & builtin rules
        let r1 = test_route(
            &cfg,
            &mgr,
            &RouteTestRequest {
                target: "https://api.openai.com/v1/chat".to_string(),
                process_name: None,
                source_ip: Some("192.168.1.88".to_string()),
            },
        )
        .await
        .unwrap();
        assert_eq!(r1.normalized_target, "api.openai.com");
        assert_eq!(r1.matched_stage, "device_policy");
        assert_eq!(r1.action, "Streaming 流媒体");

        // ② Manual rule beats builtin & fallback
        let r2 = test_route(
            &cfg,
            &mgr,
            &RouteTestRequest {
                target: "git.mycorp.internal:8443".to_string(),
                process_name: None,
                source_ip: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(r2.normalized_target, "git.mycorp.internal");
        assert_eq!(r2.matched_stage, "manual");
        assert_eq!(r2.action, "DIRECT");

        // ③ Builtin .mrs AI ruleset hit (desktop-tools feature)
        #[cfg(feature = "desktop-tools")]
        {
            let r3 = test_route(
                &cfg,
                &mgr,
                &RouteTestRequest {
                    target: "api.openai.com".to_string(),
                    process_name: None,
                    source_ip: None,
                },
            )
            .await
            .unwrap();
            assert_eq!(r3.matched_stage, "builtin");
            assert_eq!(r3.matched_ruleset.as_deref(), Some("ai-intl"));
            assert_eq!(r3.action, "AI 服务");
        }

        // LAN-local IP guard beats device policy
        let r4 = test_route(
            &cfg,
            &mgr,
            &RouteTestRequest {
                target: "192.168.1.1".to_string(),
                process_name: None,
                source_ip: Some("192.168.1.88".to_string()),
            },
        )
        .await
        .unwrap();
        assert_eq!(r4.matched_stage, "lan_guard");
        assert_eq!(r4.action, "DIRECT");
    }

    #[test]
    fn env_health_checks_detect_missing_hosts_and_filter_virtual_adapters() {
        let tmp = std::env::temp_dir().join(format!("kaze_hosts_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let missing = tmp.join("hosts");
        let checks = build_env_checks_with_indices(
            Some(true),
            Some(&[
                (Some(12), "以太网".to_string()),
                (Some(19), "kaze-tun".to_string()),
                (Some(22), "vEthernet (WSL (Hyper-V firewall))".to_string()),
                (Some(25), "Tailscale".to_string()),
            ]),
            &missing,
        );
        let hosts = checks.iter().find(|c| c.id == "windows-hosts-missing").unwrap();
        let hosts_cmd = hosts.fix_command.as_deref().unwrap();
        assert!(hosts_cmd.contains("Test-Path") && !hosts_cmd.contains("-Force"));
        assert!(checks.iter().any(|c| c.id == "windows-ics-running"));
        let fwd = checks.iter().find(|c| c.id == "windows-ipv4-forwarding").unwrap();
        assert!(fwd.detail.contains("以太网"));
        assert!(!fwd.detail.contains("kaze-tun") && !fwd.detail.contains("WSL") && !fwd.detail.contains("Tailscale"));
        assert_eq!(
            fwd.fix_command.as_deref(),
            Some("Set-NetIPInterface -InterfaceIndex 12 -AddressFamily IPv4 -Forwarding Disabled")
        );

        std::fs::write(&missing, "127.0.0.1 localhost\n").unwrap();
        let clean = build_env_checks(
            Some(false),
            Some(&["kaze-tun".to_string(), "vEthernet (Default Switch)".to_string()]),
            &missing,
        );
        assert!(clean.is_empty(), "expected clean env checks, got {:?}", clean);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn stun_and_leak_helpers_work_offline() {
        let txn = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let req = build_stun_binding_request(&txn);
        assert_eq!(req.len(), 20);
        assert_eq!(&req[8..20], &txn);

        // Build synthetic STUN Binding Success response with XOR-MAPPED-ADDRESS 203.0.113.42
        let mut resp = vec![0u8; 32];
        resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
        resp[2..4].copy_from_slice(&12u16.to_be_bytes());
        resp[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        resp[8..20].copy_from_slice(&txn);
        resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
        resp[22..24].copy_from_slice(&8u16.to_be_bytes());
        resp[25] = 0x01; // IPv4
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        let ip = [203u8, 0, 113, 42];
        for i in 0..4 {
            resp[28 + i] = ip[i] ^ cookie[i];
        }
        assert_eq!(
            parse_stun_binding_response(&resp, &txn),
            Some(IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 42)))
        );

        let (cip, cloc) = parse_cf_trace("ip=1.2.3.4\nloc=jp\n");
        assert_eq!(cip.as_deref(), Some("1.2.3.4"));
        assert_eq!(cloc.as_deref(), Some("JP"));

        assert_eq!(classify_leak_risk(Some(false), Some(false), Some(false), true).0, "safe");
        assert_eq!(classify_leak_risk(Some(true), None, None, true).0, "warn");
        assert_eq!(classify_leak_risk(None, None, None, false).0, "unknown");
    }
}
