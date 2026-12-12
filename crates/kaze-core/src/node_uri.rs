use crate::config_gen;
use crate::models::{AppConfig, CustomNode, ParsedNodePreview};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_yaml::{Mapping, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use url::Url;

fn y_str(s: &str) -> Value {
    Value::String(s.to_string())
}

fn y_bool(b: bool) -> Value {
    Value::Bool(b)
}

fn y_u64(n: u64) -> Value {
    Value::Number(n.into())
}

fn insert(map: &mut Mapping, k: &str, v: Value) {
    map.insert(y_str(k), v);
}

fn decode_b64_flexible(input: &str) -> Result<Vec<u8>> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(bytes) = engine.decode(&cleaned) {
            return Ok(bytes);
        }
    }
    let rem = cleaned.len() % 4;
    if rem != 0 {
        let padded = format!("{}{}", cleaned, "=".repeat(4 - rem));
        if let Ok(bytes) = STANDARD.decode(&padded) {
            return Ok(bytes);
        }
        if let Ok(bytes) = URL_SAFE.decode(&padded) {
            return Ok(bytes);
        }
    }
    bail!("Base64 解码失败")
}

fn percent_decode(s: &str) -> String {
    urlencoding::decode(s)
        .map(|v| v.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

fn query_map(url: &Url) -> HashMap<String, String> {
    url.query_pairs()
        .map(|(k, v)| (k.to_lowercase(), v.into_owned()))
        .collect()
}

fn query_truthy(q: &HashMap<String, String>, key: &str) -> bool {
    q.get(key)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn strip_ipv6_brackets(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_string()
}

fn default_node_name(proto: &str, server: &str, port: u16) -> String {
    format!("{} ({}:{})", proto.to_uppercase(), server, port)
}

fn extract_fragment_name(url: &Url, proto: &str, server: &str, port: u16) -> String {
    url.fragment()
        .map(percent_decode)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_node_name(proto, server, port))
}

fn apply_transport_options(map: &mut Mapping, q: &HashMap<String, String>, server: &str) {
    let net = q
        .get("type")
        .or_else(|| q.get("net"))
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    match net.as_str() {
        "ws" | "websocket" => {
            insert(map, "network", y_str("ws"));
            let mut ws = Mapping::new();
            let path = q
                .get("path")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/".to_string());
            insert(&mut ws, "path", y_str(&path));
            if let Some(host) = q.get("host").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let mut headers = Mapping::new();
                insert(&mut headers, "Host", y_str(host));
                insert(&mut ws, "headers", Value::Mapping(headers));
            }
            insert(map, "ws-opts", Value::Mapping(ws));
        }
        "grpc" => {
            insert(map, "network", y_str("grpc"));
            let mut grpc = Mapping::new();
            let svc = q
                .get("servicename")
                .or_else(|| q.get("service_name"))
                .or_else(|| q.get("path"))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "grpc".to_string());
            insert(&mut grpc, "grpc-service-name", y_str(&svc));
            insert(map, "grpc-opts", Value::Mapping(grpc));
        }
        "h2" | "http" => {
            insert(map, "network", y_str("h2"));
            let mut h2 = Mapping::new();
            let host = q
                .get("host")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(server);
            insert(&mut h2, "host", Value::Sequence(vec![y_str(host)]));
            if let Some(path) = q.get("path").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                insert(&mut h2, "path", y_str(path));
            }
            insert(map, "h2-opts", Value::Mapping(h2));
        }
        "httpupgrade" => {
            insert(map, "network", y_str("ws"));
            let mut ws = Mapping::new();
            let path = q
                .get("path")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/".to_string());
            insert(&mut ws, "path", y_str(&path));
            insert(&mut ws, "v2ray-http-upgrade", y_bool(true));
            if let Some(host) = q.get("host").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let mut headers = Mapping::new();
                insert(&mut headers, "Host", y_str(host));
                insert(&mut ws, "headers", Value::Mapping(headers));
            }
            insert(map, "ws-opts", Value::Mapping(ws));
        }
        _ => {}
    }
}

fn parse_vless(raw: &str) -> Result<(String, String, String, u16, Mapping, String)> {
    let url = Url::parse(raw).context("VLESS 链接格式无效")?;
    let uuid = percent_decode(url.username()).trim().to_string();
    if uuid.is_empty() {
        bail!("VLESS 缺少 UUID");
    }
    let server = strip_ipv6_brackets(url.host_str().ok_or_else(|| anyhow!("VLESS 缺少服务器地址"))?);
    let port = url.port().unwrap_or(443);
    let q = query_map(&url);
    let name = extract_fragment_name(&url, "vless", &server, port);

    let mut m = Mapping::new();
    insert(&mut m, "name", y_str(&name));
    insert(&mut m, "type", y_str("vless"));
    insert(&mut m, "server", y_str(&server));
    insert(&mut m, "port", y_u64(port as u64));
    insert(&mut m, "uuid", y_str(&uuid));
    insert(&mut m, "udp", y_bool(true));

    if let Some(flow) = q.get("flow").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        insert(&mut m, "flow", y_str(flow));
    }

    let security = q
        .get("security")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let sni = q
        .get("sni")
        .or_else(|| q.get("servername"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    if security == "tls" || security == "reality" {
        insert(&mut m, "tls", y_bool(true));
        if let Some(s) = sni {
            insert(&mut m, "servername", y_str(s));
        }
        if let Some(fp) = q.get("fp").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            insert(&mut m, "client-fingerprint", y_str(fp));
        } else if security == "reality" {
            insert(&mut m, "client-fingerprint", y_str("chrome"));
        }
        if let Some(alpn) = q.get("alpn").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let list: Vec<Value> = alpn
                .split(',')
                .map(|x| x.trim())
                .filter(|x| !x.is_empty())
                .map(y_str)
                .collect();
            if !list.is_empty() {
                insert(&mut m, "alpn", Value::Sequence(list));
            }
        }
        if security == "reality" {
            let pbk = q
                .get("pbk")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("VLESS Reality 缺少公钥参数 pbk"))?;
            let mut ro = Mapping::new();
            insert(&mut ro, "public-key", y_str(pbk));
            if let Some(sid) = q.get("sid").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                insert(&mut ro, "short-id", y_str(sid));
            }
            insert(&mut m, "reality-opts", Value::Mapping(ro));
        }
    }
    if query_truthy(&q, "allowinsecure") || query_truthy(&q, "insecure") {
        insert(&mut m, "skip-cert-verify", y_bool(true));
    }

    apply_transport_options(&mut m, &q, &server);
    let summary = if security == "reality" {
        "VLESS · Reality".to_string()
    } else if security == "tls" {
        "VLESS · TLS".to_string()
    } else {
        "VLESS".to_string()
    };
    Ok((name, "vless".to_string(), server, port, m, summary))
}

fn parse_vmess(raw: &str) -> Result<(String, String, String, u16, Mapping, String)> {
    let encoded = raw
        .strip_prefix("vmess://")
        .or_else(|| raw.strip_prefix("VMESS://"))
        .ok_or_else(|| anyhow!("VMess 链接格式无效"))?
        .trim();
    let decoded = decode_b64_flexible(encoded).context("VMess Base64 解析失败")?;
    let json_str = String::from_utf8(decoded).context("VMess 内容非有效 UTF-8")?;
    let val: serde_json::Value =
        serde_json::from_str(&json_str).context("VMess JSON 格式无效")?;
    let obj = val
        .as_object()
        .ok_or_else(|| anyhow!("VMess 内容不是 JSON 对象"))?;

    let get_str = |k: &str| -> String {
        obj.get(k)
            .and_then(|v| match v {
                serde_json::Value::String(s) => Some(s.trim().to_string()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .unwrap_or_default()
    };

    let server = strip_ipv6_brackets(&get_str("add"));
    if server.is_empty() {
        bail!("VMess 缺少服务器地址 (add)");
    }
    let port: u16 = get_str("port")
        .parse()
        .context("VMess 端口无效")?;
    let uuid = get_str("id");
    if uuid.is_empty() {
        bail!("VMess 缺少 UUID (id)");
    }
    let aid: u64 = get_str("aid").parse().unwrap_or(0);
    let cipher = {
        let scy = get_str("scy");
        if !scy.is_empty() {
            scy
        } else {
            let c = get_str("cipher");
            if !c.is_empty() { c } else { "auto".to_string() }
        }
    };
    let name = {
        let ps = get_str("ps");
        if !ps.is_empty() {
            ps
        } else {
            default_node_name("vmess", &server, port)
        }
    };

    let mut m = Mapping::new();
    insert(&mut m, "name", y_str(&name));
    insert(&mut m, "type", y_str("vmess"));
    insert(&mut m, "server", y_str(&server));
    insert(&mut m, "port", y_u64(port as u64));
    insert(&mut m, "uuid", y_str(&uuid));
    insert(&mut m, "alterId", y_u64(aid));
    insert(&mut m, "cipher", y_str(&cipher));
    insert(&mut m, "udp", y_bool(true));

    let tls = get_str("tls").to_ascii_lowercase();
    if tls == "tls" || tls == "1" || tls == "true" {
        insert(&mut m, "tls", y_bool(true));
        let sni = get_str("sni");
        let host = get_str("host");
        if !sni.is_empty() {
            insert(&mut m, "servername", y_str(&sni));
        } else if !host.is_empty() {
            insert(&mut m, "servername", y_str(&host));
        }
        let fp = get_str("fp");
        if !fp.is_empty() {
            insert(&mut m, "client-fingerprint", y_str(&fp));
        }
    }

    let mut q = HashMap::new();
    let net = get_str("net");
    if !net.is_empty() {
        q.insert("type".to_string(), net.clone());
    }
    let host = get_str("host");
    if !host.is_empty() {
        q.insert("host".to_string(), host);
    }
    let path = get_str("path");
    if !path.is_empty() {
        q.insert("path".to_string(), path);
    }
    apply_transport_options(&mut m, &q, &server);

    let summary = if !net.is_empty() && net != "tcp" {
        format!("VMess · {}", net.to_uppercase())
    } else {
        "VMess".to_string()
    };
    Ok((name, "vmess".to_string(), server, port, m, summary))
}

fn parse_trojan(raw: &str) -> Result<(String, String, String, u16, Mapping, String)> {
    let url = Url::parse(raw).context("Trojan 链接格式无效")?;
    let password = percent_decode(url.username()).trim().to_string();
    if password.is_empty() {
        bail!("Trojan 缺少密码");
    }
    let server = strip_ipv6_brackets(url.host_str().ok_or_else(|| anyhow!("Trojan 缺少服务器地址"))?);
    let port = url.port().unwrap_or(443);
    let q = query_map(&url);
    let name = extract_fragment_name(&url, "trojan", &server, port);

    let mut m = Mapping::new();
    insert(&mut m, "name", y_str(&name));
    insert(&mut m, "type", y_str("trojan"));
    insert(&mut m, "server", y_str(&server));
    insert(&mut m, "port", y_u64(port as u64));
    insert(&mut m, "password", y_str(&password));
    insert(&mut m, "udp", y_bool(true));

    if let Some(sni) = q.get("sni").or_else(|| q.get("peer")).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        insert(&mut m, "sni", y_str(sni));
    }
    if query_truthy(&q, "allowinsecure") || query_truthy(&q, "insecure") {
        insert(&mut m, "skip-cert-verify", y_bool(true));
    }
    if let Some(fp) = q.get("fp").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        insert(&mut m, "client-fingerprint", y_str(fp));
    }
    apply_transport_options(&mut m, &q, &server);
    Ok((name, "trojan".to_string(), server, port, m, "Trojan · TLS".to_string()))
}

fn parse_shadowsocks(raw: &str) -> Result<(String, String, String, u16, Mapping, String)> {
    let body = raw
        .strip_prefix("ss://")
        .or_else(|| raw.strip_prefix("SS://"))
        .ok_or_else(|| anyhow!("Shadowsocks 链接格式无效"))?
        .trim();

    let (before_frag, frag) = match body.split_once('#') {
        Some((a, b)) => (a, Some(percent_decode(b).trim().to_string())),
        None => (body, None),
    };
    let (main_part, query_part) = match before_frag.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (before_frag, None),
    };

    let (method, password, server, port) = if let Some((userinfo, hostport)) = main_part.rsplit_once('@') {
        let cred = if userinfo.contains(':') {
            percent_decode(userinfo)
        } else {
            let decoded = decode_b64_flexible(userinfo).context("Shadowsocks 凭据 Base64 无效")?;
            String::from_utf8(decoded).context("Shadowsocks 凭据非 UTF-8")?
        };
        let (meth, pass) = cred
            .split_once(':')
            .ok_or_else(|| anyhow!("Shadowsocks 缺少加密方式或密码"))?;
        let dummy = Url::parse(&format!("ss://{}", hostport)).context("Shadowsocks 服务器地址或端口无效")?;
        let srv = strip_ipv6_brackets(dummy.host_str().ok_or_else(|| anyhow!("Shadowsocks 缺少服务器"))?);
        let pt = dummy.port().ok_or_else(|| anyhow!("Shadowsocks 缺少端口"))?;
        (meth.trim().to_string(), pass.to_string(), srv, pt)
    } else {
        // Legacy format: ss://base64(method:password@host:port)#name
        let decoded = decode_b64_flexible(main_part).context("Shadowsocks Legacy Base64 无效")?;
        let text = String::from_utf8(decoded).context("Shadowsocks Legacy 非 UTF-8")?;
        let (cred, hostport) = text
            .rsplit_once('@')
            .ok_or_else(|| anyhow!("Shadowsocks 缺少 @ 服务器分隔符"))?;
        let (meth, pass) = cred
            .split_once(':')
            .ok_or_else(|| anyhow!("Shadowsocks 缺少加密方式或密码"))?;
        let dummy = Url::parse(&format!("ss://{}", hostport)).context("Shadowsocks 服务器或端口无效")?;
        let srv = strip_ipv6_brackets(dummy.host_str().ok_or_else(|| anyhow!("Shadowsocks 缺少服务器"))?);
        let pt = dummy.port().ok_or_else(|| anyhow!("Shadowsocks 缺少端口"))?;
        (meth.trim().to_string(), pass.to_string(), srv, pt)
    };

    if method.is_empty() || server.is_empty() {
        bail!("Shadowsocks 参数不完整");
    }
    let name = frag
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_node_name("ss", &server, port));

    let mut m = Mapping::new();
    insert(&mut m, "name", y_str(&name));
    insert(&mut m, "type", y_str("ss"));
    insert(&mut m, "server", y_str(&server));
    insert(&mut m, "port", y_u64(port as u64));
    insert(&mut m, "cipher", y_str(&method));
    insert(&mut m, "password", y_str(&password));
    insert(&mut m, "udp", y_bool(true));

    if let Some(qs) = query_part {
        if let Ok(dummy) = Url::parse(&format!("http://x/?{}", qs)) {
            let q = query_map(&dummy);
            if let Some(plugin) = q.get("plugin") {
                let parts: Vec<&str> = plugin.split(';').collect();
                if let Some(pname) = parts.first().map(|s| s.trim()) {
                    if pname == "obfs-local" || pname == "simple-obfs" {
                        insert(&mut m, "plugin", y_str("obfs"));
                        let mut opts = Mapping::new();
                        for kv in parts.iter().skip(1) {
                            if let Some((k, v)) = kv.split_once('=') {
                                match k.trim() {
                                    "obfs" => insert(&mut opts, "mode", y_str(v.trim())),
                                    "obfs-host" => insert(&mut opts, "host", y_str(v.trim())),
                                    _ => {}
                                }
                            }
                        }
                        if !opts.is_empty() {
                            insert(&mut m, "plugin-opts", Value::Mapping(opts));
                        }
                    }
                }
            }
        }
    }

    let summary = format!("Shadowsocks · {}", method);
    Ok((name, "ss".to_string(), server, port, m, summary))
}

fn parse_hysteria2(raw: &str) -> Result<(String, String, String, u16, Mapping, String)> {
    let normalized = if raw.to_ascii_lowercase().starts_with("hy2://") {
        format!("hysteria2://{}", &raw[6..])
    } else {
        raw.to_string()
    };
    let url = Url::parse(&normalized).context("Hysteria2 链接格式无效")?;
    let auth = if let Some(pass) = url.password() {
        format!("{}:{}", percent_decode(url.username()), percent_decode(pass))
    } else {
        percent_decode(url.username())
    };
    if auth.trim().is_empty() {
        bail!("Hysteria2 缺少认证密码");
    }
    let server = strip_ipv6_brackets(url.host_str().ok_or_else(|| anyhow!("Hysteria2 缺少服务器地址"))?);
    let port = url.port().unwrap_or(443);
    let q = query_map(&url);
    let name = extract_fragment_name(&url, "hy2", &server, port);

    let mut m = Mapping::new();
    insert(&mut m, "name", y_str(&name));
    insert(&mut m, "type", y_str("hysteria2"));
    insert(&mut m, "server", y_str(&server));
    insert(&mut m, "port", y_u64(port as u64));
    insert(&mut m, "password", y_str(auth.trim()));

    if let Some(mport) = q.get("mport").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        insert(&mut m, "ports", y_str(mport));
    }
    if let Some(sni) = q.get("sni").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        insert(&mut m, "sni", y_str(sni));
    }
    if query_truthy(&q, "insecure") || query_truthy(&q, "allowinsecure") {
        insert(&mut m, "skip-cert-verify", y_bool(true));
    }
    if let Some(obfs) = q.get("obfs").map(|s| s.trim()).filter(|s| !s.is_empty() && *s != "none") {
        insert(&mut m, "obfs", y_str(obfs));
        if let Some(op) = q.get("obfs-password").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            insert(&mut m, "obfs-password", y_str(op));
        }
    }
    Ok((name, "hysteria2".to_string(), server, port, m, "Hysteria2 · QUIC".to_string()))
}

fn parse_socks_or_http(raw: &str, proto: &str) -> Result<(String, String, String, u16, Mapping, String)> {
    let url = Url::parse(raw).context("SOCKS5 / HTTP 代理链接格式无效")?;
    let server = strip_ipv6_brackets(url.host_str().ok_or_else(|| anyhow!("缺少代理服务器地址"))?);
    let authority = raw
        .split_once("://")
        .map(|(_, rest)| rest.split(&['/', '?', '#'][..]).next().unwrap_or(""))
        .unwrap_or("");
    let hostport = authority.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(authority);
    let has_explicit_port = if hostport.starts_with('[') {
        hostport.contains("]:")
    } else {
        hostport.contains(':')
    };
    let default_port = if proto == "https" {
        443
    } else if proto == "http" {
        if has_explicit_port {
            80
        } else {
            8080
        }
    } else {
        1080
    };
    let port = url.port().unwrap_or(default_port);
    let is_socks = proto == "socks5" || proto == "socks";
    let mihomo_type = if is_socks { "socks5" } else { "http" };
    let name = extract_fragment_name(&url, mihomo_type, &server, port);

    let mut m = Mapping::new();
    insert(&mut m, "name", y_str(&name));
    insert(&mut m, "type", y_str(mihomo_type));
    insert(&mut m, "server", y_str(&server));
    insert(&mut m, "port", y_u64(port as u64));

    let user = percent_decode(url.username());
    if !user.is_empty() {
        insert(&mut m, "username", y_str(&user));
    }
    if let Some(pass) = url.password() {
        insert(&mut m, "password", y_str(&percent_decode(pass)));
    }
    if is_socks {
        insert(&mut m, "udp", y_bool(true));
    }
    if proto == "https" {
        insert(&mut m, "tls", y_bool(true));
    }
    let summary = if is_socks {
        if !user.is_empty() { "SOCKS5 住宅/认证代理" } else { "SOCKS5 代理" }.to_string()
    } else {
        if proto == "https" { "HTTPS 代理" } else { "HTTP 代理" }.to_string()
    };
    Ok((name, mihomo_type.to_string(), server, port, m, summary))
}

/// Supports common residential proxy formats:
/// - `host:port:username:password`
/// - `username:password@host:port`
/// - `host:port`
fn try_normalize_shorthand(line: &str) -> Option<String> {
    if line.contains("://") {
        return Some(line.to_string());
    }
    // `user:pass@host:port`
    if let Some((cred, hp)) = line.rsplit_once('@') {
        if !cred.is_empty() && hp.contains(':') {
            return Some(format!("socks5://{}@{}", cred, hp));
        }
    }
    // `host:port:user:pass` (IPv4 or domain)
    let parts: Vec<&str> = line.split(':').collect();
    if parts.len() == 4 {
        let host = parts[0].trim();
        let port: u16 = parts[1].trim().parse().ok()?;
        let user = parts[2].trim();
        let pass = parts[3].trim();
        if !host.is_empty() && port > 0 && !user.is_empty() {
            return Some(format!(
                "socks5://{}:{}@{}:{}",
                urlencoding::encode(user),
                urlencoding::encode(pass),
                host,
                port
            ));
        }
    } else if parts.len() == 2 {
        let host = parts[0].trim();
        let port: u16 = parts[1].trim().parse().ok()?;
        if !host.is_empty() && port > 0 {
            return Some(format!("socks5://{}:{}", host, port));
        }
    }
    None
}

pub fn parse_single_uri_to_yaml(raw_line: &str) -> Result<(String, String, String, u16, String, Mapping, String)> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        bail!("节点链接不能为空");
    }
    let normalized = try_normalize_shorthand(trimmed)
        .ok_or_else(|| anyhow!("无法识别节点格式，支持 vless/vmess/trojan/ss/hy2/socks5/http 或 IP:端口:账号:密码"))?;
    let lower = normalized.to_ascii_lowercase();

    let (name, protocol, server, port, map, summary) = if lower.starts_with("vless://") {
        parse_vless(&normalized)?
    } else if lower.starts_with("vmess://") {
        parse_vmess(&normalized)?
    } else if lower.starts_with("trojan://") {
        parse_trojan(&normalized)?
    } else if lower.starts_with("ss://") {
        parse_shadowsocks(&normalized)?
    } else if lower.starts_with("hysteria2://") || lower.starts_with("hy2://") {
        parse_hysteria2(&normalized)?
    } else if lower.starts_with("socks5://") || lower.starts_with("socks5h://") {
        let fixed = if lower.starts_with("socks5h://") {
            format!("socks5://{}", &normalized[10..])
        } else {
            normalized.clone()
        };
        parse_socks_or_http(&fixed, "socks5")?
    } else if lower.starts_with("socks://") {
        parse_socks_or_http(&normalized, "socks")?
    } else if lower.starts_with("https://") {
        parse_socks_or_http(&normalized, "https")?
    } else if lower.starts_with("http://") {
        parse_socks_or_http(&normalized, "http")?
    } else {
        bail!("暂不支持该协议链接，支持 vless / vmess / trojan / ss / hysteria2 / socks5 / http");
    };

    Ok((name, protocol, server, port, normalized, map, summary))
}

/// Parses multi-line user input (supports raw share links, base64 subscription paste, and IP:port:user:pass lines).
pub fn parse_node_uris_preview(input: &str) -> Vec<ParsedNodePreview> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // If user pasted a single base64 blob containing multiple lines of links, decode it gracefully.
    let expanded = if !trimmed.contains("://") && !trimmed.contains(':') && !trimmed.contains('\n') {
        decode_b64_flexible(trimmed)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|s| s.contains("://"))
            .unwrap_or_else(|| trimmed.to_string())
    } else {
        trimmed.to_string()
    };

    expanded
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| match parse_single_uri_to_yaml(line) {
            Ok((name, protocol, server, port, normalized_uri, _, summary)) => ParsedNodePreview {
                ok: true,
                raw_line: line.to_string(),
                name,
                protocol,
                server,
                port,
                normalized_uri,
                summary,
                error: None,
            },
            Err(e) => ParsedNodePreview {
                ok: false,
                raw_line: line.to_string(),
                name: String::new(),
                protocol: String::new(),
                server: String::new(),
                port: 0,
                normalized_uri: String::new(),
                summary: String::new(),
                error: Some(e.to_string()),
            },
        })
        .collect()
}

/// Strips optional `[SubName] ` prefix if present so existing subscription nodes survive single/multi-sub prefix shifts.
fn strip_sub_prefix(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix('[') {
        if let Some(idx) = rest.find("] ") {
            return rest[idx + 2..].trim();
        }
    }
    name.trim()
}

/// Clones a proxy entry from a locally cached subscription YAML (`runtime/providers/<sub_id>.yaml`).
pub fn clone_existing_subscription_proxy(
    runtime_dir: &Path,
    cfg: &AppConfig,
    source_sub_id: Option<&str>,
    source_node_name: &str,
) -> Option<(Mapping, String, String, u16)> {
    let target_exact = source_node_name.trim();
    if target_exact.is_empty() {
        return None;
    }
    let target_bare = strip_sub_prefix(target_exact);

    // Search specified subscription first, then fall back to all subscriptions in case ID changed.
    let mut sub_ids: Vec<&str> = Vec::new();
    if let Some(sid) = source_sub_id.filter(|s| !s.trim().is_empty()) {
        sub_ids.push(sid);
    }
    for s in &cfg.subscriptions {
        if !sub_ids.contains(&s.id.as_str()) {
            sub_ids.push(s.id.as_str());
        }
    }

    let enabled_subs: Vec<_> = cfg
        .subscriptions
        .iter()
        .filter(|s| s.enabled && !s.url.trim().is_empty())
        .collect();

    for sid in sub_ids {
        if crate::store::validate_sub_id(sid).is_err() {
            continue;
        }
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
        let prefix = cfg
            .subscriptions
            .iter()
            .find(|s| s.id == sid)
            .map(|sub| config_gen::compute_provider_prefix(sub, enabled_subs.len().max(1)))
            .unwrap_or_default();

        for item in proxies {
            let Some(m) = item.as_mapping() else {
                continue;
            };
            let Some(raw_name) = m.get(&y_str("name")).and_then(|v| v.as_str()).map(|s| s.trim()) else {
                continue;
            };
            let prefixed = format!("{}{}", prefix, raw_name);
            if raw_name == target_exact || prefixed == target_exact || raw_name == target_bare {
                let cloned = m.clone();
                let proto = cloned
                    .get(&y_str("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("proxy")
                    .to_string();
                let server = cloned
                    .get(&y_str("server"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let port = cloned
                    .get(&y_str("port"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u16;
                return Some((cloned, proto, server, port));
            }
        }
    }
    None
}

/// Builds a Mihomo-compatible proxy Mapping for a `CustomNode`, injecting `name` and optional `dialer-proxy`.
pub fn build_custom_node_yaml(
    node: &CustomNode,
    runtime_dir: &Path,
    cfg: &AppConfig,
    resolved_dialer: Option<&str>,
) -> Option<Mapping> {
    let mut map = if node.source == "existing" {
        let src_name = node.source_node_name.as_deref()?.trim();
        let (m, _, _, _) = clone_existing_subscription_proxy(
            runtime_dir,
            cfg,
            node.source_subscription_id.as_deref(),
            src_name,
        )?;
        m
    } else {
        let (_, _, _, _, _, m, _) = parse_single_uri_to_yaml(&node.uri).ok()?;
        m
    };

    insert(&mut map, "name", y_str(node.name.trim()));
    if let Some(dialer) = resolved_dialer.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        insert(&mut map, "dialer-proxy", y_str(dialer));
    } else {
        map.remove(&y_str("dialer-proxy"));
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_protocols_and_residential_shorthand() {
        // VLESS Reality
        let (_, proto, srv, port, _, map, _) = parse_single_uri_to_yaml(
            "vless://11111111-2222-3333-4444-555555555555@us.example.com:443?encryption=none&flow=xtls-rprx-vision&security=reality&sni=www.microsoft.com&fp=chrome&pbk=AbCdEf123456&sid=a1b2&type=tcp#%F0%9F%87%BA%F0%9F%87%B8%20US%20Reality",
        )
        .unwrap();
        assert_eq!(proto, "vless");
        assert_eq!(srv, "us.example.com");
        assert_eq!(port, 443);
        assert_eq!(map.get(&y_str("flow")).and_then(|v| v.as_str()), Some("xtls-rprx-vision"));
        assert!(map.get(&y_str("reality-opts")).is_some());

        // VMess JSON
        let vmess_json = r#"{"v":"2","ps":"JP Home","add":"jp.example.com","port":"443","id":"11111111-2222-3333-4444-555555555555","aid":"0","net":"ws","host":"cdn.example.com","path":"/ws","tls":"tls"}"#;
        let vmess_uri = format!("vmess://{}", STANDARD.encode(vmess_json));
        let (name, proto, _, port, _, map, _) = parse_single_uri_to_yaml(&vmess_uri).unwrap();
        assert_eq!(name, "JP Home");
        assert_eq!(proto, "vmess");
        assert_eq!(port, 443);
        assert_eq!(map.get(&y_str("network")).and_then(|v| v.as_str()), Some("ws"));

        // Trojan
        let (name, proto, _, port, _, map, _) = parse_single_uri_to_yaml(
            "trojan://secretpass@tr.example.com:8443?sni=tr.example.com&allowInsecure=1#TW%20Node",
        )
        .unwrap();
        assert_eq!(name, "TW Node");
        assert_eq!(proto, "trojan");
        assert_eq!(port, 8443);
        assert_eq!(map.get(&y_str("skip-cert-verify")).and_then(|v| v.as_bool()), Some(true));

        // Shadowsocks SIP002
        let ss_cred = STANDARD.encode("aes-256-gcm:my-secret");
        let (_, proto, srv, port, _, map, _) =
            parse_single_uri_to_yaml(&format!("ss://{}@ss.example.com:8388#SG%20SS", ss_cred)).unwrap();
        assert_eq!(proto, "ss");
        assert_eq!(srv, "ss.example.com");
        assert_eq!(port, 8388);
        assert_eq!(map.get(&y_str("cipher")).and_then(|v| v.as_str()), Some("aes-256-gcm"));

        // Hysteria2
        let (_, proto, _, port, _, map, _) = parse_single_uri_to_yaml(
            "hy2://my-auth@hy2.example.com:443?sni=hy2.example.com&obfs=salamander&obfs-password=opass#US%20HY2",
        )
        .unwrap();
        assert_eq!(proto, "hysteria2");
        assert_eq!(port, 443);
        assert_eq!(map.get(&y_str("obfs")).and_then(|v| v.as_str()), Some("salamander"));

        // Residential IP:Port:User:Pass shorthand
        let (_, proto, srv, port, normalized, map, _) =
            parse_single_uri_to_yaml("198.51.100.24:10808:resuser:respass").unwrap();
        assert_eq!(proto, "socks5");
        assert_eq!(srv, "198.51.100.24");
        assert_eq!(port, 10808);
        assert!(normalized.starts_with("socks5://"));
        assert_eq!(map.get(&y_str("username")).and_then(|v| v.as_str()), Some("resuser"));
        assert_eq!(map.get(&y_str("password")).and_then(|v| v.as_str()), Some("respass"));
    }
}
