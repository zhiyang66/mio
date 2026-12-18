use crate::config_gen;
use crate::mihomo::MihomoManager;
use crate::models::{
    self, AppConfig, NodeExitProbeResult, NodeProbeServiceResult, RouteTestRequest, RouteTestResult,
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
        effective_groups
            .iter()
            .find(|g| g.id != "grp-reject" && g.name != "广告拦截")
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "DIRECT".to_string())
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
            .unwrap_or_else(|| "Proxy 节点选择".to_string())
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
    if !is_ip {
        notes.push("注：若实际连接经 DNS 解析后目标 IP 属于中国大陆段，Mihomo 仍会由 geoip-cn 规则直连。".to_string());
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
}
