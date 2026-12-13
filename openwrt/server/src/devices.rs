use kaze_core::models::{AppConfig, ConnectionsSnapshot, DevicePolicy, LanDeviceItem};
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
struct RawDevice {
    ip: String,
    mac: String,
    hostname: String,
    online: bool,
    active_connections: usize,
    download_bytes: u64,
    upload_bytes: u64,
}

#[derive(Clone)]
struct CachedHostEntry {
    hostname: Option<String>,
    expires_at: Instant,
}

static HOSTNAME_CACHE: OnceLock<Mutex<HashMap<String, CachedHostEntry>>> = OnceLock::new();

const POSITIVE_CACHE_TTL: Duration = Duration::from_secs(300);
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(120);
const MAX_CACHE_ENTRIES: usize = 512;
const MAX_ACTIVE_PROBES_PER_CALL: usize = 24;

fn is_valid_lan_ip(ip: &str) -> bool {
    let Ok(addr) = ip.trim().parse::<IpAddr>() else {
        return false;
    };
    !addr.is_loopback() && !addr.is_unspecified() && !addr.is_multicast()
}

fn canonical_policy_key(ip_or_cidr: &str) -> String {
    let trimmed = ip_or_cidr.trim();
    if let Some(bare) = trimmed.strip_suffix("/32") {
        if bare.parse::<Ipv4Addr>().is_ok() {
            return bare.to_string();
        }
    }
    if let Some(bare) = trimmed.strip_suffix("/128") {
        if bare.parse::<std::net::Ipv6Addr>().is_ok() {
            return bare.to_string();
        }
    }
    trimmed.to_string()
}

fn sanitize_hostname(raw: &str) -> Option<String> {
    let mut s = raw.trim().trim_matches('"').trim_matches('\'').trim_end_matches('.');
    for suffix in [".lan", ".local", ".home.arpa", ".home", ".localdomain"] {
        if s.len() > suffix.len()
            && s.as_bytes()[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
        {
            s = &s[..s.len() - suffix.len()];
            break;
        }
    }
    let cleaned = s.trim();
    if cleaned.is_empty()
        || cleaned == "*"
        || cleaned.len() > 96
        || cleaned.eq_ignore_ascii_case("localhost")
        || cleaned.to_ascii_lowercase().starts_with("ip6-")
        || cleaned.parse::<IpAddr>().is_ok()
        || cleaned.chars().any(|c| c.is_control())
    {
        return None;
    }
    Some(cleaned.to_string())
}

fn parse_dhcp_leases(content: &str, devices: &mut HashMap<String, RawDevice>) {
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let mac = parts[1].trim().to_ascii_lowercase();
        let ip = parts[2].trim();
        let raw_host = parts[3].trim();
        if !is_valid_lan_ip(ip) {
            continue;
        }
        let hostname = sanitize_hostname(raw_host).unwrap_or_default();
        let entry = devices
            .entry(ip.to_string())
            .or_insert_with(|| RawDevice {
                ip: ip.to_string(),
                ..Default::default()
            });
        if entry.mac.is_empty() && !mac.is_empty() && mac != "00:00:00:00:00:00" {
            entry.mac = mac;
        }
        if entry.hostname.is_empty() && !hostname.is_empty() {
            entry.hostname = hostname;
        }
        entry.online = true;
    }
}

/// Parses OpenWrt `/etc/config/dhcp` static `config host` entries (`option name`, `option ip`, `option mac`).
fn parse_uci_dhcp_hosts(
    content: &str,
    ip_names: &mut HashMap<String, String>,
    mac_names: &mut HashMap<String, String>,
) {
    let mut in_host = false;
    let mut cur_name: Option<String> = None;
    let mut cur_ip: Option<String> = None;
    let mut cur_macs: Vec<String> = Vec::new();

    let flush = |name: &mut Option<String>,
                 ip: &mut Option<String>,
                 macs: &mut Vec<String>,
                 ip_map: &mut HashMap<String, String>,
                 mac_map: &mut HashMap<String, String>| {
        if let Some(n) = name.take().and_then(|s| sanitize_hostname(&s)) {
            if let Some(addr) = ip.take().filter(|s| is_valid_lan_ip(s)) {
                ip_map.entry(addr).or_insert_with(|| n.clone());
            }
            for m in macs.drain(..) {
                let norm = m.trim().to_ascii_lowercase();
                if norm.len() == 17 && norm.contains(':') {
                    mac_map.entry(norm).or_insert_with(|| n.clone());
                }
            }
        } else {
            *ip = None;
            macs.clear();
        }
    };

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("config ") {
            if in_host {
                flush(&mut cur_name, &mut cur_ip, &mut cur_macs, ip_names, mac_names);
            }
            in_host = line.split_whitespace().nth(1) == Some("host");
            continue;
        }
        if !in_host {
            continue;
        }
        let mut parts = line.splitn(3, char::is_whitespace);
        let kw = parts.next().unwrap_or("");
        let key = parts.next().unwrap_or("").trim();
        let val = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('\'')
            .trim_matches('"')
            .to_string();
        if !matches!(kw, "option" | "list") || val.is_empty() {
            continue;
        }
        match key {
            "name" => cur_name = Some(val),
            "ip" => cur_ip = Some(val),
            "mac" => {
                for tok in val.split_whitespace() {
                    cur_macs.push(tok.to_string());
                }
            }
            _ => {}
        }
    }
    if in_host {
        flush(&mut cur_name, &mut cur_ip, &mut cur_macs, ip_names, mac_names);
    }
}

/// Parses `/etc/hosts` or `/tmp/hosts/odhcpd` (`<ip> <hostname> [alias...]`).
fn parse_hosts_file(content: &str, ip_names: &mut HashMap<String, String>) {
    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(ip) = parts.next() else { continue };
        if !is_valid_lan_ip(ip) {
            continue;
        }
        for cand in parts {
            if let Some(host) = sanitize_hostname(cand) {
                ip_names.entry(ip.to_string()).or_insert(host);
                break;
            }
        }
    }
}

/// Parses `/etc/ethers` (`<mac> <hostname_or_ip>`).
fn parse_ethers_file(content: &str, mac_names: &mut HashMap<String, String>) {
    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(mac) = parts.next() else { continue };
        let Some(val) = parts.next() else { continue };
        let norm_mac = mac.to_ascii_lowercase();
        if norm_mac.len() == 17 && norm_mac.contains(':') {
            if let Some(host) = sanitize_hostname(val) {
                mac_names.entry(norm_mac).or_insert(host);
            }
        }
    }
}

fn parse_proc_arp(content: &str, devices: &mut HashMap<String, RawDevice>) {
    for line in content.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 6 {
            continue;
        }
        let ip = parts[0].trim();
        let flags = parts[2].trim();
        let mac = parts[3].trim().to_ascii_lowercase();
        let dev = parts[5].trim();
        if dev == "lo" || dev == "kaze-tun" {
            continue;
        }
        // 0x0 = incomplete ARP entry
        if flags == "0x0" || mac == "00:00:00:00:00:00" || !is_valid_lan_ip(ip) {
            continue;
        }
        let entry = devices
            .entry(ip.to_string())
            .or_insert_with(|| RawDevice {
                ip: ip.to_string(),
                ..Default::default()
            });
        if entry.mac.is_empty() {
            entry.mac = mac;
        }
        entry.online = true;
    }
}

fn merge_connections(snap: &ConnectionsSnapshot, devices: &mut HashMap<String, RawDevice>) {
    for c in &snap.connections {
        let ip = c.source_ip.trim();
        if !is_valid_lan_ip(ip) {
            continue;
        }
        let entry = devices
            .entry(ip.to_string())
            .or_insert_with(|| RawDevice {
                ip: ip.to_string(),
                ..Default::default()
            });
        entry.online = true;
        entry.active_connections += 1;
        entry.download_bytes = entry.download_bytes.saturating_add(c.download);
        entry.upload_bytes = entry.upload_bytes.saturating_add(c.upload);
    }
}

// ---------- Active LAN Hostname Discovery (Side-Router Friendly) ----------

/// Parses default IPv4 gateway IP from `/proc/net/route` (Linux little-endian hex).
fn parse_default_gateway_v4(proc_route: &str) -> Option<Ipv4Addr> {
    for line in proc_route.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let iface = cols.next()?;
        let dest = cols.next()?;
        let gw_hex = cols.next()?;
        if iface == "kaze-tun" || dest != "00000000" {
            continue;
        }
        if let Ok(raw) = u32::from_str_radix(gw_hex, 16) {
            if raw == 0 {
                continue;
            }
            let bytes = raw.to_ne_bytes();
            let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
            if !ip.is_unspecified() && !ip.is_loopback() {
                return Some(ip);
            }
        }
    }
    None
}

fn build_dns_ptr_query(txid: u16, ip: Ipv4Addr, unicast_response_bit: bool) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&txid.to_be_bytes());
    // Standard query with RD=1 (or 0 for mDNS)
    let flags: u16 = if unicast_response_bit { 0x0000 } else { 0x0100 };
    pkt.extend_from_slice(&flags.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    pkt.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // AN/NS/AR = 0

    let octets = ip.octets();
    let labels = [
        octets[3].to_string(),
        octets[2].to_string(),
        octets[1].to_string(),
        octets[0].to_string(),
        "in-addr".to_string(),
        "arpa".to_string(),
    ];
    for lab in &labels {
        pkt.push(lab.len() as u8);
        pkt.extend_from_slice(lab.as_bytes());
    }
    pkt.push(0); // root label
    pkt.extend_from_slice(&12u16.to_be_bytes()); // QTYPE = PTR (12)
    // QCLASS = IN (1), with QU bit (0x8001) for unicast mDNS response
    let qclass: u16 = if unicast_response_bit { 0x8001 } else { 0x0001 };
    pkt.extend_from_slice(&qclass.to_be_bytes());
    pkt
}

fn decode_dns_name(buf: &[u8], mut offset: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut jumped = false;
    let mut end_offset = offset;
    let mut depth = 0usize;

    while offset < buf.len() && depth < 32 {
        depth += 1;
        let len = buf[offset];
        if len == 0 {
            if !jumped {
                end_offset = offset + 1;
            }
            break;
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= buf.len() {
                return None;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (buf[offset + 1] as usize);
            if ptr >= buf.len() {
                return None;
            }
            if !jumped {
                end_offset = offset + 2;
                jumped = true;
            }
            offset = ptr;
            continue;
        }
        let lab_len = len as usize;
        let start = offset + 1;
        let end = start + lab_len;
        if end > buf.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&buf[start..end]).into_owned());
        offset = end;
    }

    if labels.is_empty() {
        return None;
    }
    Some((labels.join("."), end_offset))
}

fn parse_dns_ptr_response(buf: &[u8], expected_txid: Option<u16>) -> Option<String> {
    if buf.len() < 12 {
        return None;
    }
    if let Some(txid) = expected_txid {
        let resp_id = u16::from_be_bytes([buf[0], buf[1]]);
        if resp_id != txid {
            return None;
        }
    }
    let flags = u16::from_be_bytes([buf[2], buf[3]]);
    if (flags & 0x8000) == 0 || (flags & 0x000F) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;
    if ancount == 0 {
        return None;
    }

    let mut pos = 12usize;
    for _ in 0..qdcount {
        let (_, next_pos) = decode_dns_name(buf, pos)?;
        if next_pos + 4 > buf.len() {
            return None;
        }
        pos = next_pos + 4;
    }

    for _ in 0..ancount {
        let (_, next_pos) = decode_dns_name(buf, pos)?;
        if next_pos + 10 > buf.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([buf[next_pos], buf[next_pos + 1]]);
        let rdlen = u16::from_be_bytes([buf[next_pos + 8], buf[next_pos + 9]]) as usize;
        let rdata_start = next_pos + 10;
        let rdata_end = rdata_start + rdlen;
        if rdata_end > buf.len() {
            return None;
        }
        if rtype == 12 {
            if let Some((raw_name, _)) = decode_dns_name(buf, rdata_start) {
                if let Some(clean) = sanitize_hostname(&raw_name) {
                    return Some(clean);
                }
            }
        }
        pos = rdata_end;
    }
    None
}

fn query_udp_ptr(server: SocketAddr, ip: Ipv4Addr, is_mdns: bool) -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(220))).ok()?;
    sock.set_write_timeout(Some(Duration::from_millis(120))).ok()?;
    let txid: u16 = if is_mdns {
        0
    } else {
        let o = ip.octets();
        u16::from_be_bytes([o[2] ^ 0x5A, o[3] ^ 0xA5])
    };
    let req = build_dns_ptr_query(txid, ip, is_mdns);
    sock.send_to(&req, server).ok()?;
    let mut buf = [0u8; 512];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    parse_dns_ptr_response(&buf[..n], if is_mdns { None } else { Some(txid) })
}

fn build_netbios_nbstat_query(txid: u16) -> [u8; 50] {
    let mut pkt = [0u8; 50];
    pkt[0..2].copy_from_slice(&txid.to_be_bytes());
    pkt[2] = 0x00;
    pkt[3] = 0x00;
    pkt[4] = 0x00;
    pkt[5] = 0x01; // QDCOUNT = 1
    pkt[12] = 0x20; // 32-byte NetBIOS encoded "*" ("CK" + 30*'A')
    pkt[13] = b'C';
    pkt[14] = b'K';
    for slot in &mut pkt[15..45] {
        *slot = b'A';
    }
    pkt[45] = 0x00;
    pkt[46] = 0x00;
    pkt[47] = 0x21; // QTYPE = NBSTAT (0x0021)
    pkt[48] = 0x00;
    pkt[49] = 0x01; // QCLASS = IN
    pkt
}

fn parse_netbios_nbstat_response(buf: &[u8]) -> Option<String> {
    // Header (12) + Name (34) + Type/Class/TTL/RDLEN (10) + NUM_NAMES (1) = 57 bytes min
    if buf.len() < 57 {
        return None;
    }
    let ancount = u16::from_be_bytes([buf[6], buf[7]]);
    if ancount == 0 {
        return None;
    }
    // Locate answer section right after the question/answer name
    let mut pos = 12usize;
    while pos < buf.len() && buf[pos] != 0 {
        let len = buf[pos];
        if (len & 0xC0) == 0xC0 {
            pos += 2;
            break;
        }
        pos += 1 + (len as usize);
    }
    if pos < buf.len() && buf[pos] == 0 {
        pos += 1;
    }
    // Skip TYPE(2) CLASS(2) TTL(4) RDLENGTH(2)
    if pos + 11 > buf.len() {
        return None;
    }
    pos += 10;
    let num_names = buf[pos] as usize;
    pos += 1;

    let mut fallback: Option<String> = None;
    for _ in 0..num_names {
        if pos + 18 > buf.len() {
            break;
        }
        let raw_bytes = &buf[pos..pos + 15];
        let suffix = buf[pos + 15];
        let flags = u16::from_be_bytes([buf[pos + 16], buf[pos + 17]]);
        pos += 18;

        let is_group = (flags & 0x8000) != 0;
        if is_group {
            continue;
        }
        let name = String::from_utf8_lossy(raw_bytes).trim().to_string();
        if let Some(clean) = sanitize_hostname(&name) {
            if suffix == 0x00 || suffix == 0x20 {
                return Some(clean);
            }
            if fallback.is_none() {
                fallback = Some(clean);
            }
        }
    }
    fallback
}

fn query_netbios_name(ip: Ipv4Addr) -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(180))).ok()?;
    sock.set_write_timeout(Some(Duration::from_millis(100))).ok()?;
    let o = ip.octets();
    let txid = u16::from_be_bytes([o[2] ^ 0x3C, o[3] ^ 0xC3]);
    let req = build_netbios_nbstat_query(txid);
    sock.send_to(&req, SocketAddr::new(IpAddr::V4(ip), 137)).ok()?;
    let mut buf = [0u8; 512];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    parse_netbios_nbstat_response(&buf[..n])
}

fn active_probe_hostname(ip: Ipv4Addr, gateway: Option<Ipv4Addr>) -> Option<String> {
    // 1. Ask LAN gateway / main router DNS (side-router DHCP server)
    if let Some(gw) = gateway {
        if let Some(name) = query_udp_ptr(SocketAddr::new(IpAddr::V4(gw), 53), ip, false) {
            return Some(name);
        }
    }
    // 2. Ask local OpenWrt dnsmasq if running on 127.0.0.1:53
    if let Some(name) = query_udp_ptr(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 53), ip, false)
    {
        return Some(name);
    }
    // 3. Unicast mDNS PTR (Apple / Linux Avahi / Android / printers)
    if let Some(name) = query_udp_ptr(SocketAddr::new(IpAddr::V4(ip), 5353), ip, true) {
        return Some(name);
    }
    // 4. NetBIOS NBSTAT (Windows / Synology / QNAP / Samba NAS)
    if let Some(name) = query_netbios_name(ip) {
        return Some(name);
    }
    None
}

fn lookup_mac_vendor_hint(mac: &str) -> Option<&'static str> {
    let norm = mac.trim().to_ascii_lowercase();
    if norm.len() < 8 {
        return None;
    }
    let oui = &norm[..8];
    match oui {
        "bc:24:11" => Some("Proxmox / QEMU"),
        "52:54:00" => Some("QEMU / KVM"),
        "00:0c:29" | "00:50:56" => Some("VMware 虚拟机"),
        "00:15:5d" => Some("Hyper-V 虚拟机"),
        "08:00:27" => Some("VirtualBox"),
        "00:11:32" | "90:09:d0" => Some("Synology NAS"),
        "24:5e:be" | "00:08:9b" => Some("QNAP NAS"),
        "b8:27:eb" | "dc:a6:32" | "e4:5f:01" | "28:cd:c1" | "d8:3a:dd" => Some("Raspberry Pi"),
        "28:cf:e9" | "3c:06:30" | "a4:83:e7" | "ac:bc:32" | "d0:81:7a" | "f0:18:98"
        | "f4:5c:89" | "70:56:81" | "88:66:5a" | "bc:92:6b" => Some("Apple 设备"),
        "28:6c:07" | "34:ce:00" | "64:09:80" | "7c:1d:d9" | "78:11:dc" | "50:64:2b"
        | "04:cf:8c" | "54:48:e6" | "64:cc:2e" => Some("小米 / 米家设备"),
        "00:e0:fc" | "48:46:fb" | "88:28:b3" | "c8:d1:5e" | "d4:6a:a8" | "e0:24:7f" => {
            Some("华为设备")
        }
        "24:0a:c4" | "30:ae:a4" | "a4:cf:12" | "ec:62:60" | "7c:9e:bd" => Some("ESP 智能家居"),
        "00:1b:21" | "3c:97:0e" | "a4:4c:c8" | "d8:bb:c1" | "48:21:0b" => Some("Intel 设备"),
        "1c:3b:f3" | "50:c7:bf" | "b0:be:76" | "d8:0d:17" | "f4:f2:6d" => Some("TP-Link 设备"),
        "04:d4:c4" | "10:7b:44" | "2c:fd:a1" | "b0:6e:bf" => Some("ASUS 设备"),
        "00:04:4b" | "48:b0:2d" => Some("NVIDIA 设备"),
        "7c:bb:8a" | "98:b6:e9" | "e0:0c:7f" => Some("Nintendo 设备"),
        "00:d9:d1" | "28:0d:fc" | "70:9e:29" | "f8:46:1c" => Some("Sony / PlayStation"),
        _ => None,
    }
}

fn enrich_side_router_hostnames(raw: &mut HashMap<String, RawDevice>, gateway: Option<Ipv4Addr>) {
    let cache = HOSTNAME_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    let mut to_probe: Vec<Ipv4Addr> = Vec::new();

    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() > MAX_CACHE_ENTRIES {
            guard.retain(|_, v| v.expires_at > now);
        }
        for dev in raw.values_mut() {
            if !dev.hostname.is_empty() || !dev.online {
                continue;
            }
            let Ok(IpAddr::V4(v4)) = dev.ip.parse::<IpAddr>() else {
                continue;
            };
            if let Some(hit) = guard.get(&dev.ip) {
                if hit.expires_at > now {
                    if let Some(ref h) = hit.hostname {
                        dev.hostname = h.clone();
                    }
                    continue;
                }
            }
            if to_probe.len() < MAX_ACTIVE_PROBES_PER_CALL {
                to_probe.push(v4);
            }
        }
    }

    if !to_probe.is_empty() {
        let mut handles = Vec::with_capacity(to_probe.len());
        for ip in to_probe {
            handles.push(std::thread::spawn(move || {
                let resolved = active_probe_hostname(ip, gateway);
                (ip.to_string(), resolved)
            }));
        }

        let done_at = Instant::now();
        let mut results: Vec<(String, Option<String>)> = Vec::with_capacity(handles.len());
        for h in handles {
            if let Ok(res) = h.join() {
                results.push(res);
            }
        }

        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        for (ip_str, resolved) in results {
            let ttl = if resolved.is_some() {
                POSITIVE_CACHE_TTL
            } else {
                NEGATIVE_CACHE_TTL
            };
            guard.insert(
                ip_str.clone(),
                CachedHostEntry {
                    hostname: resolved.clone(),
                    expires_at: done_at + ttl,
                },
            );
            if let Some(name) = resolved {
                if let Some(dev) = raw.get_mut(&ip_str) {
                    if dev.hostname.is_empty() {
                        dev.hostname = name;
                    }
                }
            }
        }
    }

    // Gentle MAC OUI vendor fallback so devices without DNS/mDNS/NetBIOS are still recognizable
    for dev in raw.values_mut() {
        if dev.hostname.is_empty() && !dev.mac.is_empty() {
            if let Some(vendor) = lookup_mac_vendor_hint(&dev.mac) {
                dev.hostname = vendor.to_string();
            }
        }
    }
}

fn match_policy<'a>(
    dev: &RawDevice,
    policies: &'a [DevicePolicy],
) -> Option<(usize, &'a DevicePolicy)> {
    // 1. Exact IP match first
    for (idx, p) in policies.iter().enumerate() {
        if canonical_policy_key(&p.ip) == dev.ip {
            return Some((idx, p));
        }
    }
    // 2. MAC match fallback (useful when DHCP lease IP changes)
    if !dev.mac.is_empty() {
        for (idx, p) in policies.iter().enumerate() {
            if !p.mac.is_empty() && p.mac.eq_ignore_ascii_case(&dev.mac) {
                return Some((idx, p));
            }
        }
    }
    None
}

fn ip_sort_key(ip: &str) -> (u8, u128, String) {
    let bare = ip.split('/').next().unwrap_or(ip).trim();
    match bare.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => (0, u32::from(v4) as u128, ip.to_string()),
        Ok(IpAddr::V6(v6)) => (1, u128::from(v6), ip.to_string()),
        Err(_) => (2, u128::MAX, ip.to_string()),
    }
}

fn apply_static_name_maps(
    raw: &mut HashMap<String, RawDevice>,
    ip_names: &HashMap<String, String>,
    mac_names: &HashMap<String, String>,
) {
    for dev in raw.values_mut() {
        if !dev.hostname.is_empty() {
            continue;
        }
        if let Some(name) = ip_names.get(&dev.ip) {
            dev.hostname = name.clone();
        } else if !dev.mac.is_empty() {
            if let Some(name) = mac_names.get(&dev.mac) {
                dev.hostname = name.clone();
            }
        }
    }
}

#[cfg(test)]
pub fn discover_lan_devices_from_sources(
    dhcp_leases: Option<&str>,
    proc_arp: Option<&str>,
    connections: &ConnectionsSnapshot,
    cfg: &AppConfig,
) -> Vec<LanDeviceItem> {
    discover_lan_devices_full(
        dhcp_leases.into_iter().collect::<Vec<_>>().as_slice(),
        proc_arp,
        None,
        &[],
        None,
        connections,
        cfg,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn discover_lan_devices_full(
    lease_blobs: &[&str],
    proc_arp: Option<&str>,
    uci_dhcp_cfg: Option<&str>,
    hosts_blobs: &[&str],
    ethers_blob: Option<&str>,
    connections: &ConnectionsSnapshot,
    cfg: &AppConfig,
    enable_active_probe: bool,
    gateway: Option<Ipv4Addr>,
) -> Vec<LanDeviceItem> {
    let mut raw: HashMap<String, RawDevice> = HashMap::new();
    for leases in lease_blobs {
        parse_dhcp_leases(leases, &mut raw);
    }
    if let Some(arp) = proc_arp {
        parse_proc_arp(arp, &mut raw);
    }
    merge_connections(connections, &mut raw);

    let mut ip_names: HashMap<String, String> = HashMap::new();
    let mut mac_names: HashMap<String, String> = HashMap::new();
    if let Some(uci_dhcp) = uci_dhcp_cfg {
        parse_uci_dhcp_hosts(uci_dhcp, &mut ip_names, &mut mac_names);
    }
    for hosts in hosts_blobs {
        parse_hosts_file(hosts, &mut ip_names);
    }
    if let Some(ethers) = ethers_blob {
        parse_ethers_file(ethers, &mut mac_names);
    }
    apply_static_name_maps(&mut raw, &ip_names, &mac_names);

    if enable_active_probe {
        enrich_side_router_hostnames(&mut raw, gateway);
    }

    let mut matched_policy_indices = vec![false; cfg.device_policies.len()];
    let mut items: Vec<LanDeviceItem> = Vec::new();

    for (_, dev) in raw {
        if let Some((idx, pol)) = match_policy(&dev, &cfg.device_policies) {
            matched_policy_indices[idx] = true;
            let action = if pol.enabled && !pol.action.trim().is_empty() {
                pol.action.clone()
            } else {
                "FOLLOW".to_string()
            };
            items.push(LanDeviceItem {
                ip: dev.ip,
                mac: if !dev.mac.is_empty() {
                    dev.mac
                } else {
                    pol.mac.clone()
                },
                hostname: dev.hostname,
                remark: pol.name.clone(),
                online: dev.online,
                active_connections: dev.active_connections,
                download_bytes: dev.download_bytes,
                upload_bytes: dev.upload_bytes,
                policy_id: Some(pol.id.clone()),
                action,
                enabled: pol.enabled,
                manual: false,
            });
        } else {
            items.push(LanDeviceItem {
                ip: dev.ip,
                mac: dev.mac,
                hostname: dev.hostname,
                remark: String::new(),
                online: dev.online,
                active_connections: dev.active_connections,
                download_bytes: dev.download_bytes,
                upload_bytes: dev.upload_bytes,
                policy_id: None,
                action: "FOLLOW".to_string(),
                enabled: false,
                manual: false,
            });
        }
    }

    // Append configured policies for offline devices or manual IP/CIDR entries
    for (idx, pol) in cfg.device_policies.iter().enumerate() {
        if matched_policy_indices[idx] {
            continue;
        }
        let action = if pol.enabled && !pol.action.trim().is_empty() {
            pol.action.clone()
        } else {
            "FOLLOW".to_string()
        };
        items.push(LanDeviceItem {
            ip: canonical_policy_key(&pol.ip),
            mac: pol.mac.clone(),
            hostname: String::new(),
            remark: pol.name.clone(),
            online: false,
            active_connections: 0,
            download_bytes: 0,
            upload_bytes: 0,
            policy_id: Some(pol.id.clone()),
            action,
            enabled: pol.enabled,
            manual: true,
        });
    }

    items.sort_by(|a, b| {
        let a_has_policy = a.action != "FOLLOW" && a.enabled;
        let b_has_policy = b.action != "FOLLOW" && b.enabled;
        b_has_policy
            .cmp(&a_has_policy)
            .then_with(|| b.online.cmp(&a.online))
            .then_with(|| b.active_connections.cmp(&a.active_connections))
            .then_with(|| ip_sort_key(&a.ip).cmp(&ip_sort_key(&b.ip)))
    });

    items
}

pub fn discover_lan_devices(
    connections: &ConnectionsSnapshot,
    cfg: &AppConfig,
) -> Vec<LanDeviceItem> {
    let mut lease_paths: Vec<String> = vec![
        "/tmp/dhcp.leases".to_string(),
        "/var/dhcp.leases".to_string(),
        "/tmp/dnsmasq.leases".to_string(),
    ];
    if let Ok(out) = Command::new("uci")
        .args(["-q", "get", "dhcp.@dnsmasq[0].leasefile"])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !p.is_empty() && !lease_paths.contains(&p) {
                lease_paths.push(p);
            }
        }
    }
    let lease_contents: Vec<String> = lease_paths
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .collect();
    let lease_refs: Vec<&str> = lease_contents.iter().map(String::as_str).collect();

    let arp = fs::read_to_string("/proc/net/arp").ok();
    let uci_dhcp = fs::read_to_string("/etc/config/dhcp").ok();
    let hosts_contents: Vec<String> = ["/tmp/hosts/odhcpd", "/etc/hosts"]
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .collect();
    let hosts_refs: Vec<&str> = hosts_contents.iter().map(String::as_str).collect();
    let ethers = fs::read_to_string("/etc/ethers").ok();

    let gateway = fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|txt| parse_default_gateway_v4(&txt));

    discover_lan_devices_full(
        &lease_refs,
        arp.as_deref(),
        uci_dhcp.as_deref(),
        &hosts_refs,
        ethers.as_deref(),
        connections,
        cfg,
        true,
        gateway,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kaze_core::models::ConnectionItem;

    #[test]
    fn merges_dhcp_arp_connections_and_policies_with_priority_sort() {
        let leases = "\
1797000000 aa:bb:cc:dd:ee:01 192.168.1.50 Apple-TV *
1797000000 aa:bb:cc:dd:ee:02 192.168.1.51 * *
";
        let arp = "\
IP address       HW type     Flags       HW address            Mask     Device
192.168.1.60     0x1         0x2         aa:bb:cc:dd:ee:03     *        br-lan
192.168.1.99     0x1         0x0         00:00:00:00:00:00     *        br-lan
198.18.0.5       0x1         0x2         aa:bb:cc:dd:ee:04     *        kaze-tun
";
        let conns = ConnectionsSnapshot {
            connections: vec![
                ConnectionItem {
                    id: "c1".into(),
                    host: "youtube.com".into(),
                    dst_port: "443".into(),
                    source_ip: "192.168.1.50".into(),
                    network: "TCP".into(),
                    conn_type: "Tun".into(),
                    process: String::new(),
                    process_path: String::new(),
                    rule: "SRC-IP-CIDR".into(),
                    rule_payload: "192.168.1.50/32".into(),
                    chains: vec!["Proxy 节点选择".into()],
                    upload: 100,
                    download: 5000,
                    start: String::new(),
                    closed_at: None,
                },
                ConnectionItem {
                    id: "c2".into(),
                    host: "github.com".into(),
                    dst_port: "443".into(),
                    source_ip: "192.168.1.60".into(),
                    network: "TCP".into(),
                    conn_type: "Tun".into(),
                    process: String::new(),
                    process_path: String::new(),
                    rule: "DIRECT".into(),
                    rule_payload: String::new(),
                    chains: vec!["DIRECT".into()],
                    upload: 200,
                    download: 300,
                    start: String::new(),
                    closed_at: None,
                },
            ],
            ..Default::default()
        };

        let mut cfg = AppConfig::default();
        cfg.device_policies = vec![
            DevicePolicy {
                id: "dev-nas".into(),
                ip: "192.168.1.60".into(),
                mac: "aa:bb:cc:dd:ee:03".into(),
                name: "群晖 NAS".into(),
                action: "DIRECT".into(),
                enabled: true,
            },
            DevicePolicy {
                id: "dev-subnet".into(),
                ip: "192.168.1.128/25".into(),
                mac: String::new(),
                name: "物联网网段".into(),
                action: "REJECT".into(),
                enabled: true,
            },
        ];

        let list = discover_lan_devices_from_sources(Some(leases), Some(arp), &conns, &cfg);
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].ip, "192.168.1.60");
        assert_eq!(list[0].remark, "群晖 NAS");
        assert_eq!(list[0].action, "DIRECT");
        assert_eq!(list[0].active_connections, 1);
        assert_eq!(list[1].ip, "192.168.1.128/25");
        assert!(list[1].manual);
        assert_eq!(list[1].action, "REJECT");
        assert_eq!(list[2].ip, "192.168.1.50");
        assert_eq!(list[2].hostname, "Apple-TV");
        assert_eq!(list[2].download_bytes, 5000);
        assert_eq!(list[3].ip, "192.168.1.51");
        assert_eq!(list[3].hostname, "");
    }

    #[test]
    fn parses_static_dhcp_hosts_ethers_ptr_and_netbios_packets() {
        let uci_dhcp = r#"
config host
	option name 'LivingRoom-TV'
	option ip '192.168.100.30'
	option mac 'AA:BB:CC:11:22:33'
"#;
        let hosts = "127.0.0.1 localhost\n192.168.100.40 NAS-Box.lan\n";
        let ethers = "bc:24:11:aa:bb:cc pve-node\n";
        let arp = "\
IP address       HW type     Flags       HW address            Mask     Device
192.168.100.30   0x1         0x2         aa:bb:cc:11:22:33     *        br-lan
192.168.100.40   0x1         0x2         aa:bb:cc:11:22:44     *        br-lan
192.168.100.50   0x1         0x2         bc:24:11:aa:bb:cc     *        br-lan
";
        let list = discover_lan_devices_full(
            &[],
            Some(arp),
            Some(uci_dhcp),
            &[hosts],
            Some(ethers),
            &ConnectionsSnapshot::default(),
            &AppConfig::default(),
            false,
            None,
        );
        let by_ip: HashMap<&str, &str> = list
            .iter()
            .map(|d| (d.ip.as_str(), d.hostname.as_str()))
            .collect();
        assert_eq!(by_ip.get("192.168.100.30"), Some(&"LivingRoom-TV"));
        assert_eq!(by_ip.get("192.168.100.40"), Some(&"NAS-Box"));
        assert_eq!(by_ip.get("192.168.100.50"), Some(&"pve-node"));

        // Verify DNS PTR wire response decoding (with name compression pointer)
        let mut pkt = build_dns_ptr_query(0x1234, Ipv4Addr::new(192, 168, 100, 50), false);
        pkt[2] = 0x81; // QR=1, RD=1
        pkt[3] = 0x80; // RA=1, RCODE=0
        pkt[7] = 0x01; // ANCOUNT=1
        pkt.extend_from_slice(&[0xC0, 0x0C]); // Name pointer to QNAME
        pkt.extend_from_slice(&12u16.to_be_bytes()); // PTR
        pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
        pkt.extend_from_slice(&60u32.to_be_bytes()); // TTL
        let target = b"\x0bMacBook-Pro\x05local\x00";
        pkt.extend_from_slice(&(target.len() as u16).to_be_bytes());
        pkt.extend_from_slice(target);
        assert_eq!(
            parse_dns_ptr_response(&pkt, Some(0x1234)).as_deref(),
            Some("MacBook-Pro")
        );

        // Verify NetBIOS NBSTAT response decoding
        let mut nb = vec![0u8; 12];
        nb[7] = 1; // ANCOUNT=1
        nb.push(0x20);
        nb.extend_from_slice(b"CKAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
        nb.push(0x00);
        nb.extend_from_slice(&[0x00, 0x21, 0x00, 0x01, 0, 0, 0, 0, 0x00, 0x13]);
        nb.push(1); // NUM_NAMES = 1
        nb.extend_from_slice(b"DESKTOP-WIN11  ");
        nb.push(0x00); // Workstation unique name
        nb.extend_from_slice(&0x0400u16.to_be_bytes()); // unique (bit 15 = 0)
        assert_eq!(
            parse_netbios_nbstat_response(&nb).as_deref(),
            Some("DESKTOP-WIN11")
        );

        // Verify default gateway parsing & OUI fallback
        let route = "Iface\tDestination\tGateway\tFlags\nbr-lan\t00000000\t0164A8C0\t0003\n";
        assert_eq!(
            parse_default_gateway_v4(route),
            Some(Ipv4Addr::new(192, 168, 100, 1))
        );
        assert_eq!(lookup_mac_vendor_hint("bc:24:11:68:14:68"), Some("Proxmox / QEMU"));
    }
}
