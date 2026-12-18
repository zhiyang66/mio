use std::time::Duration;

pub fn route() -> Option<String> {
    #[cfg(windows)]
    return super::windows_tun::route();
    #[cfg(target_os = "linux")]
    {
        let table = std::fs::read_to_string("/proc/net/route").ok()?;
        return table
            .lines()
            .filter_map(|line| {
                let v: Vec<_> = line.split_whitespace().collect();
                if v.len() < 8 || v[1] != "00000000" || v[7] != "00000000" || v[0] == "kaze-tun" {
                    return None;
                }
                let gateway =
                    std::net::Ipv4Addr::from(u32::from_str_radix(v[2], 16).ok()?.to_ne_bytes());
                Some((v[6].parse::<u32>().ok()?, format!("{} ({gateway})", v[0])))
            })
            .min()
            .map(|(_, s)| s);
    }
    #[cfg(target_os = "macos")]
    {
        // Prefer `netstat -rn -f inet` so we find the physical default gateway even when
        // Mihomo's auto-allocated `utunN` currently owns the highest-priority default route.
        if let Ok(out) = std::process::Command::new("/usr/sbin/netstat")
            .args(["-rn", "-f", "inet"])
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let cols: Vec<_> = line.split_whitespace().collect();
                    if cols.len() >= 4 && cols[0] == "default" {
                        let gw = cols[1];
                        let iface = cols[3];
                        if !iface.starts_with("utun") && !gw.starts_with("link#") {
                            return Some(format!("gateway: {gw} · interface: {iface}"));
                        }
                    }
                }
            }
        }
        let route = std::process::Command::new("/sbin/route")
            .args(["-n", "get", "default"])
            .output()
            .ok()?;
        if !route.status.success() {
            return None;
        }
        let output = String::from_utf8_lossy(&route.stdout);
        let iface = output
            .lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix("interface:").map(str::trim))
            .unwrap_or("");
        if iface.starts_with("utun") {
            return None;
        }
        let parts: Vec<_> = output
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("gateway:") || l.starts_with("interface:"))
            .collect();
        return (!parts.is_empty()).then(|| parts.join(" · "));
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    None
}

pub(crate) async fn reachable() -> [bool; 2] {
    // Exclude WinINET / environment proxies. A live TUN still captures these requests.
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(4))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return [false; 2];
    };
    let client = &client;
    let check = |url: &'static str| async move {
        client
            .get(url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success() || r.status().is_redirection())
    };
    let (a, b) = tokio::join!(
        check("https://www.baidu.com/"),
        check("https://www.microsoft.com/")
    );
    [a, b]
}

pub(crate) async fn baseline(enable: bool) -> Option<String> {
    if !enable {
        return None;
    }
    let before = tokio::task::spawn_blocking(route).await.ok()??;
    (reachable().await == [true, true]).then_some(before)
}

pub(crate) async fn lost_connectivity(before: Option<String>) -> bool {
    verify_loss(
        before,
        reachable,
        || async { tokio::task::spawn_blocking(route).await.ok().flatten() },
        [1500, 2500],
    )
    .await
}

async fn verify_loss<F, R>(
    before: Option<String>,
    mut check: impl FnMut() -> F,
    current: impl FnOnce() -> R,
    waits: [u64; 2],
) -> bool
where
    F: std::future::Future<Output = [bool; 2]>,
    R: std::future::Future<Output = Option<String>>,
{
    let Some(before) = before else { return false };
    for wait_ms in waits {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        if check().await != [false, false] {
            return false;
        }
    }
    current().await == Some(before)
}

#[tokio::test]
async fn rollback_requires_a_known_route_and_two_failed_rounds() {
    use std::future::ready;
    let route = || ready(Some("eth0".to_string()));
    let offline = || ready([false, false]);
    let before = Some("eth0".to_string());
    assert!(!verify_loss(None, offline, route, [0; 2]).await);
    assert!(!verify_loss(before.clone(), offline, || ready(None), [0; 2]).await);
    assert!(
        !verify_loss(
            before.clone(),
            offline,
            || ready(Some("wifi".into())),
            [0; 2]
        )
        .await
    );
    let mut rounds = [[false, false], [true, false]].into_iter();
    assert!(
        !verify_loss(
            before.clone(),
            || ready(rounds.next().unwrap()),
            route,
            [0; 2]
        )
        .await
    );
    assert!(verify_loss(before, offline, route, [0; 2]).await);
}
