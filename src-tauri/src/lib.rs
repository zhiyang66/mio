mod autostart;
mod desktop_updater;
mod local_api;
mod sysproxy;

mod app_icons;
use kaze_core::mihomo::MihomoManager;
use kaze_core::models::{
    AppConfig, AppSettings, AppStateSnapshot, AppUpdateInfo, BackupExportResult,
    BackupInspectResult, BackupScopes, ConnectionsSnapshot, CoreUpdateInfo, CoreUpgradeResult,
    CustomNode, CustomProxyGroup, CustomRule, DownloadedUpdateResult, EnvironmentCheckItem,
    GlobalOverrideConfig, GlobalOverrideValidationResult, LeakTestResult, LocalApiStatus,
    LogEntry, NodeExitProbeResult,
    ParsedNodePreview, ProxiesOverview, RouteTestRequest, RouteTestResult, RuleProviderItem,
    RuleSetEntriesPage, RuleSetGlobalMatch, Subscription, SubscriptionInspection,
    SubscriptionYamlPayload, SystemAppProcess, TrafficSnapshot, WebDavSyncConfig,
    WebDavSyncResult, WebDavTestResult,
};
use kaze_core::service::AppService;
use kaze_core::traffic_stats::TrafficStatsSnapshot;
use kaze_core::{config_gen, store};
use local_api::LocalApiManager;
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, RunEvent, State, WebviewWindowBuilder, WindowEvent, Wry};
use tokio::sync::Mutex;

pub struct TrayControls {
    pub tray: TrayIcon<Wry>,
    pub mode_rule: CheckMenuItem<Wry>,
    pub mode_global: CheckMenuItem<Wry>,
    pub mode_direct: CheckMenuItem<Wry>,
    pub sys_proxy: CheckMenuItem<Wry>,
    pub tun_mode: CheckMenuItem<Wry>,
}

pub struct AppState {
    pub service: AppService,
    pub local_api: LocalApiManager,
    pub tray: Arc<Mutex<Option<TrayControls>>>,
    pub skip_exit_cleanup: Arc<AtomicBool>,
    pub hide_generation: Arc<AtomicU64>,
    pub tray_sleeping: Arc<AtomicBool>,
}

async fn sync_tray_menu(state: &AppState, cfg: &AppConfig) {
    let guard = state.tray.lock().await;
    if let Some(t) = guard.as_ref() {
        let mode = cfg.settings.mode.as_str();
        let _ = t.mode_rule.set_checked(mode == "rule");
        let _ = t.mode_global.set_checked(mode == "global");
        let _ = t.mode_direct.set_checked(mode == "direct");
        let _ = t.sys_proxy.set_checked(cfg.settings.system_proxy);
        let _ = t.tun_mode.set_checked(cfg.settings.enable_tun);

        let mode_cn = match mode {
            "global" => "全局模式",
            "direct" => "直连模式",
            _ => "规则模式",
        };
        let mut flags = Vec::new();
        if cfg.settings.system_proxy {
            flags.push("系统代理");
        }
        if cfg.settings.enable_tun {
            flags.push("TUN");
        }
        let tip = if flags.is_empty() {
            format!("Mio · {}", mode_cn)
        } else {
            format!("Mio · {} · {}", mode_cn, flags.join(" + "))
        };
        let _ = t.tray.set_tooltip(Some(&tip));
    }
}

async fn snapshot(state: &AppState) -> AppStateSnapshot {
    let bin = MihomoManager::find_binary();
    let tun_perm = sysproxy::check_tun_permission(bin.as_deref());
    let snap = state.service.snapshot(tun_perm).await;
    sync_tray_menu(state, &snap.config).await;
    snap
}

#[tauri::command]
async fn get_app_state(state: State<'_, AppState>) -> Result<AppStateSnapshot, String> {
    Ok(snapshot(&state).await)
}

async fn monitor_network(app: tauri::AppHandle) {
    use std::time::{SystemTime, Duration, Instant};
    let mut last = SystemTime::now();
    let mut previous = None;
    let mut pending = false;
    let mut recovery: Option<Instant> = None;
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let st = app.state::<AppState>();
        if st.skip_exit_cleanup.load(Ordering::SeqCst) { break; }
        let resumed = last.elapsed().is_ok_and(|d| d.as_secs() > 35);
        last = SystemTime::now();
        let Some(pid) = st.service.core.is_running().await.1 else { pending = false; continue };
        let route = tokio::task::spawn_blocking(kaze_core::diagnostics::network::route).await.ok().flatten();
        if resumed || route != previous {
            pending |= resumed || previous.is_some();
            previous = route;
            continue;
        }
        if !pending || previous.is_none() { continue; }
        pending = false;
        if recovery.is_some_and(|t| t.elapsed().as_secs() < 120) { continue; }
        match st.service.core.check_after_resume(&st.service.config, pid).await {
            Ok(false) => continue,
            Err(e) => st.service.core.push_log("error", format!("换网恢复失败：{e}")).await,
            Ok(true) => {},
        }
        recovery = Some(Instant::now());
        let _ = app.emit("tray-state-updated", ());
    }
}

async fn start_with_fallback(state: &AppState, cfg: &mut AppConfig) -> Result<(), String> {
    if let Err(err) = state.service.core.start(cfg).await {
        if !cfg.settings.enable_tun { return Err(err.to_string()); }
        state.service.core.push_log("warn", format!("TUN 启动失败，尝试恢复非 TUN 模式：{err}")).await;
        // A missing binary or port conflict can also prevent both modes starting.
        // Only commit the switch once the fallback actually works.
        let mut current = state.service.config.lock().await;
        let mut fallback = current.clone();
        fallback.settings.enable_tun = false;
        state.service.core.start(&fallback).await
            .map_err(|e| format!("TUN 启动失败：{err}。恢复内核失败：{e}"))?;
        current.settings.enable_tun = false;
        *cfg = fallback;
        let saved = store::save_config(cfg);
        drop(current);
        sync_tray_menu(state, cfg).await;
        saved.map_err(|e| format!("回退状态保存失败：{e}"))?;
    }
    Ok(())
}

#[tauri::command]
async fn start_core(state: State<'_, AppState>) -> Result<AppStateSnapshot, String> {
    let mut cfg = state.service.config_clone().await;
    start_with_fallback(&state, &mut cfg).await?;
    if cfg.settings.system_proxy {
        if state.service.core.has_blocking_port_conflict().await {
            state
                .service
                .core
                .push_log(
                    "warn",
                    format!(
                        "端口 {} 未成功监听，已跳过写入操作系统代理以免流量转发至冲突进程",
                        cfg.settings.mixed_port
                    ),
                )
                .await;
        } else {
            let _ = sysproxy::apply_system_proxy(
                true,
                cfg.settings.mixed_port,
                &cfg.settings.bypass_domains,
            );
        }
    }
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn stop_core(state: State<'_, AppState>) -> Result<AppStateSnapshot, String> {
    let cfg = state.service.config_clone().await;
    if cfg.settings.system_proxy {
        let _ = sysproxy::apply_system_proxy(false, cfg.settings.mixed_port, &[]);
    }
    state.service.core.stop().await.map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn restart_core(state: State<'_, AppState>) -> Result<AppStateSnapshot, String> {
    let cfg = state.service.config_clone().await;
    state
        .service
        .core
        .restart(&cfg)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn clear_cache(state: State<'_, AppState>) -> Result<AppStateSnapshot, String> {
    state
        .service
        .clear_cache_core()
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn open_config_dir() -> Result<(), String> {
    store::ensure_dirs().map_err(|e| e.to_string())?;
    let dir = store::app_data_dir().display().to_string();
    desktop_updater::open_external_target(&dir).map_err(|e| format!("打开目录失败: {}", e))
}

#[tauri::command]
async fn set_mode(state: State<'_, AppState>, mode: String) -> Result<AppStateSnapshot, String> {
    state
        .service
        .set_mode(&mode)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn toggle_system_proxy(
    state: State<'_, AppState>,
    enable: bool,
) -> Result<AppStateSnapshot, String> {
    let cfg = {
        let mut guard = state.service.config.lock().await;
        guard.settings.system_proxy = enable;
        store::save_config(&guard).map_err(|e| e.to_string())?;
        guard.clone()
    };

    if let Err(err) =
        sysproxy::apply_system_proxy(enable, cfg.settings.mixed_port, &cfg.settings.bypass_domains)
    {
        let rollback = {
            let mut guard = state.service.config.lock().await;
            guard.settings.system_proxy = !enable;
            let _ = store::save_config(&guard);
            guard.clone()
        };
        sync_tray_menu(&state, &rollback).await;
        return Err(err.to_string());
    }

    state
        .service
        .core
        .push_log(
            "info",
            if enable {
                format!("已开启系统代理 (127.0.0.1:{})", cfg.settings.mixed_port)
            } else {
                "已关闭系统代理".to_string()
            },
        )
        .await;

    Ok(snapshot(&state).await)
}

#[cfg(target_os = "windows")]
async fn windows_uac_handoff(
    app: &tauri::AppHandle,
    state: &AppState,
    bin: std::path::PathBuf,
    persist_enable_tun: bool,
) -> Result<(), String> {
    let prev_tun = {
        let mut guard = state.service.config.lock().await;
        let prev = guard.settings.enable_tun;
        if persist_enable_tun {
            guard.settings.enable_tun = true;
            store::save_config(&guard).map_err(|e| e.to_string())?;
        }
        prev
    };

    let _ = state.service.core.stop().await;
    state.skip_exit_cleanup.store(true, Ordering::SeqCst);

    let grant_res = tokio::task::spawn_blocking(move || sysproxy::grant_tun_permission(&bin))
        .await
        .map_err(|e| format!("权限授权任务异常: {}", e))?;

    if let Err(err) = grant_res {
        state.skip_exit_cleanup.store(false, Ordering::SeqCst);
        let rollback_cfg = {
            let mut guard = state.service.config.lock().await;
            guard.settings.enable_tun = prev_tun;
            let _ = store::save_config(&guard);
            guard.clone()
        };
        let _ = state.service.core.start(&rollback_cfg).await;
        sync_tray_menu(state, &rollback_cfg).await;
        return Err(err.to_string());
    }

    // Release the single-instance mutex immediately so the newly elevated instance can acquire it.
    tauri_plugin_single_instance::destroy(app);
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn tun_preflight() -> Option<String> {
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(kaze_core::diagnostics::tun_preflight)
            .await
            .ok()
            .flatten()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[tauri::command]
async fn get_environment_checks() -> Vec<EnvironmentCheckItem> {
    tokio::task::spawn_blocking(kaze_core::diagnostics::environment_health_checks)
        .await
        .unwrap_or_default()
}

#[tauri::command]
async fn toggle_tun(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enable: bool,
) -> Result<AppStateSnapshot, String> {
    if enable {
        let bin = MihomoManager::find_binary()
            .ok_or_else(|| "未找到 mihomo 内核二进制文件".to_string())?;
        let perm = sysproxy::check_tun_permission(Some(&bin));
        if !perm.ready {
            state
                .service
                .core
                .push_log("info", "请求系统管理员弹窗自动授予 TUN 权限...")
                .await;

            #[cfg(target_os = "windows")]
            {
                windows_uac_handoff(&app, &state, bin, true).await?;
                return Ok(snapshot(&state).await);
            }

            #[cfg(not(target_os = "windows"))]
            {
                let _ = &app;
                let bin_clone = bin.clone();
                tokio::task::spawn_blocking(move || sysproxy::grant_tun_permission(&bin_clone))
                    .await
                    .map_err(|e| format!("权限授权任务异常: {}", e))?
                    .map_err(|e| e.to_string())?;
                state
                    .service
                    .core
                    .push_log("info", "TUN 网络权限授权成功，正在启用 TUN 模式")
                    .await;
            }
        }
    }

    {
        let mut current = state.service.config.lock().await;
        if current.settings.enable_tun != enable {
            let mut next = current.clone();
            next.settings.enable_tun = enable;
            let running = state.service.core.is_running().await.0;
            let apply = async {
                if running {
                    state.service.core.restart(&next).await?;
                } else {
                    config_gen::write_mihomo_config(&next)?;
                }
                store::save_config(&next)
            }.await;
            if let Err(err) = apply {
                let restored = if running {
                    state.service.core.restart(&current).await
                } else {
                    config_gen::write_mihomo_config(&current).map(|_| ())
                };
                restored.map_err(|e| format!("切换 TUN 失败：{err}。恢复原配置失败：{e}"))?;
                return Err(format!("切换 TUN 失败，已自动回滚：{err}"));
            }
            *current = next;
        }
    }

    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn grant_tun_permission(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<AppStateSnapshot, String> {
    let bin = MihomoManager::find_binary()
        .ok_or_else(|| "未找到 mihomo 内核二进制文件".to_string())?;
    #[cfg(target_os = "windows")]
    {
        if !sysproxy::check_tun_permission(Some(&bin)).ready {
            windows_uac_handoff(&app, &state, bin, false).await?;
        }
        return Ok(snapshot(&state).await);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = &app;
        tokio::task::spawn_blocking(move || sysproxy::grant_tun_permission(&bin))
            .await
            .map_err(|e| format!("权限授权任务异常: {}", e))?
            .map_err(|e| e.to_string())?;
        state
            .service
            .core
            .push_log("info", "已完成 TUN 权限授权")
            .await;
        Ok(snapshot(&state).await)
    }
}

#[tauri::command]
async fn toggle_autostart(
    state: State<'_, AppState>,
    enable: bool,
) -> Result<AppStateSnapshot, String> {
    tokio::task::spawn_blocking(move || autostart::set_enabled(enable))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    {
        let mut guard = state.service.config.lock().await;
        guard.settings.launch_at_login = enable;
        store::save_config(&guard).map_err(|e| e.to_string())?;
    }
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn update_settings(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppStateSnapshot, String> {
    let outcome = state
        .service
        .update_settings_core(settings)
        .await
        .map_err(|e| e.to_string())?;

    let proxy_changed = outcome.old.system_proxy != outcome.new_cfg.settings.system_proxy
        || outcome.old.mixed_port != outcome.new_cfg.settings.mixed_port
        || outcome.old.bypass_domains != outcome.new_cfg.settings.bypass_domains;

    if outcome.new_cfg.settings.system_proxy && proxy_changed {
        if state.service.core.has_blocking_port_conflict().await {
            state
                .service
                .core
                .push_log(
                    "warn",
                    format!(
                        "端口 {} 未成功监听，已跳过写入操作系统代理",
                        outcome.new_cfg.settings.mixed_port
                    ),
                )
                .await;
        } else {
            let _ = sysproxy::apply_system_proxy(
                true,
                outcome.new_cfg.settings.mixed_port,
                &outcome.new_cfg.settings.bypass_domains,
            );
        }
    } else if outcome.old.system_proxy && !outcome.new_cfg.settings.system_proxy {
        let _ = sysproxy::apply_system_proxy(false, outcome.old.mixed_port, &[]);
    }

    let api_changed = outcome.old.local_api_enabled != outcome.new_cfg.settings.local_api_enabled
        || outcome.old.local_api_port != outcome.new_cfg.settings.local_api_port
        || outcome.old.local_api_allow_lan != outcome.new_cfg.settings.local_api_allow_lan;
    if api_changed {
        if let Err(err) = state
            .local_api
            .apply_settings(state.service.clone(), &outcome.new_cfg)
            .await
        {
            state.service.rollback_config(outcome.prev_cfg.clone()).await;
            if proxy_changed {
                let _ = sysproxy::apply_system_proxy(
                    outcome.old.system_proxy,
                    outcome.old.mixed_port,
                    &outcome.old.bypass_domains,
                );
            }
            if outcome.core_config_changed && outcome.running {
                if outcome.needs_restart {
                    let _ = state.service.core.restart(&outcome.prev_cfg).await;
                } else {
                    let _ = state.service.core.reload_config(&outcome.prev_cfg).await;
                }
            }
            let _ = state
                .local_api
                .apply_settings(state.service.clone(), &outcome.prev_cfg)
                .await;
            return Err(err);
        }
    }

    Ok(snapshot(&state).await)
}

// ---------- Subscriptions (delegated to kaze_core::service::AppService) ----------

#[tauri::command]
async fn import_url_subscription(
    state: State<'_, AppState>,
    url: String,
    name: Option<String>,
    update_proxy: Option<String>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .import_url_subscription(&url, name, update_proxy)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn save_subscription(
    state: State<'_, AppState>,
    sub: Subscription,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .save_subscription(sub, true)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn save_uploaded_subscription(
    state: State<'_, AppState>,
    id: String,
    name: String,
    filename: String,
    content: String,
    role: String,
    prefix: String,
    enable_now: bool,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .save_uploaded_subscription(id, name, filename, content, role, prefix, enable_now)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn get_subscription_yaml(
    state: State<'_, AppState>,
    id: String,
) -> Result<SubscriptionYamlPayload, String> {
    state
        .service
        .get_subscription_yaml(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_subscription_yaml(
    state: State<'_, AppState>,
    id: String,
    name: String,
    url: String,
    interval: u64,
    yaml_content: String,
    update_proxy: Option<String>,
) -> Result<AppStateSnapshot, String> {
    let next_update_proxy = update_proxy.map(|raw| {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });
    state
        .service
        .save_subscription_yaml(
            &id,
            &name,
            &url,
            interval,
            &yaml_content,
            next_update_proxy,
            true,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn set_subscription_update_proxy(
    state: State<'_, AppState>,
    id: String,
    update_proxy: Option<String>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .set_subscription_update_proxy(&id, update_proxy)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn activate_single_subscription(
    state: State<'_, AppState>,
    id: String,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .activate_single_subscription(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn inspect_subscription_config(id: String) -> Result<SubscriptionInspection, String> {
    AppService::inspect_subscription_config(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn delete_subscription(
    state: State<'_, AppState>,
    id: String,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .delete_subscription(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn toggle_subscription(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .toggle_subscription(&id, enabled)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn refresh_subscription(
    state: State<'_, AppState>,
    id: String,
    update_proxy: Option<String>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .refresh_single_http_subscription(&id, update_proxy)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn refresh_providers(state: State<'_, AppState>) -> Result<usize, String> {
    state
        .service
        .refresh_providers()
        .await
        .map_err(|e| e.to_string())
}

// ---------- Proxy Groups & Rules ----------

#[tauri::command]
async fn save_proxy_group(
    state: State<'_, AppState>,
    group: CustomProxyGroup,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .save_proxy_group(group)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn reorder_proxy_groups(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .reorder_proxy_groups(ids)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn reorder_single_sub_groups(
    state: State<'_, AppState>,
    sub_id: String,
    names: Vec<String>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .reorder_single_sub_groups(sub_id, names)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn delete_proxy_group(
    state: State<'_, AppState>,
    id: String,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .delete_proxy_group(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn apply_builtin_ruleset(state: State<'_, AppState>) -> Result<AppStateSnapshot, String> {
    state
        .service
        .apply_builtin_ruleset()
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn get_rule_providers(
    state: State<'_, AppState>,
) -> Result<Vec<RuleProviderItem>, String> {
    state
        .service
        .get_rule_providers()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn update_rule_provider(
    state: State<'_, AppState>,
    name: String,
) -> Result<Vec<RuleProviderItem>, String> {
    state
        .service
        .update_rule_provider(&name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_rule(
    state: State<'_, AppState>,
    rule: CustomRule,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .save_rule(rule)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn toggle_rule(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .toggle_rule(&id, enabled)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn delete_rule(
    state: State<'_, AppState>,
    id: String,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .delete_rule(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

// ---------- Proxies, Traffic, Connections, Logs, YAML ----------

#[tauri::command]
async fn get_proxies(state: State<'_, AppState>) -> Result<ProxiesOverview, String> {
    state.service.get_proxies().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn select_proxy(
    state: State<'_, AppState>,
    group: String,
    name: String,
) -> Result<(), String> {
    state
        .service
        .select_proxy(&group, &name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn test_group_delay(
    state: State<'_, AppState>,
    group: String,
) -> Result<HashMap<String, u64>, String> {
    state
        .service
        .test_group_delay(&group)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn test_proxy_delay(
    state: State<'_, AppState>,
    name: String,
    batch: Option<bool>,
) -> Result<Option<u64>, String> {
    if batch.unwrap_or(false) {
        state.service.test_proxy_delay_batch(&name).await
    } else {
        state.service.test_proxy_delay(&name).await
    }
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_traffic(state: State<'_, AppState>) -> Result<TrafficSnapshot, String> {
    Ok(state.service.get_traffic().await)
}

#[tauri::command]
async fn get_traffic_stats(
    state: State<'_, AppState>,
    days: Option<usize>,
    end: Option<String>,
) -> Result<TrafficStatsSnapshot, String> {
    Ok(state.service.core.traffic_range(days.unwrap_or(7), end.as_deref()).await)
}

#[tauri::command]
async fn clear_traffic_stats(state: State<'_, AppState>) -> Result<(), String> {
    state
        .service
        .clear_traffic_stats()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_connections(state: State<'_, AppState>) -> Result<ConnectionsSnapshot, String> {
    state
        .service
        .get_connections()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_system_processes(state: State<'_, AppState>) -> Result<Vec<SystemAppProcess>, String> {
    let apps = state.service.get_system_processes().await.map_err(|e| e.to_string())?;
    app_icons::register(&apps);
    Ok(apps)
}

#[tauri::command]
async fn query_ruleset_entries(
    state: State<'_, AppState>,
    name: String,
    query: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<RuleSetEntriesPage, String> {
    state
        .service
        .query_ruleset_entries(
            name,
            query.unwrap_or_default(),
            offset.unwrap_or(0),
            limit.unwrap_or(100),
        )
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn search_all_rulesets(
    state: State<'_, AppState>,
    query: String,
    limit_per_set: Option<usize>,
) -> Result<Vec<RuleSetGlobalMatch>, String> {
    state
        .service
        .search_all_rulesets(query, limit_per_set.unwrap_or(5))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn close_connection(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state
        .service
        .close_connection(&id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn close_all_connections(state: State<'_, AppState>) -> Result<(), String> {
    state
        .service
        .close_all_connections()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_logs(state: State<'_, AppState>) -> Result<Vec<LogEntry>, String> {
    Ok(state.service.get_logs().await)
}

#[tauri::command]
async fn clear_logs(state: State<'_, AppState>) -> Result<(), String> {
    state.service.clear_logs().await;
    Ok(())
}

#[tauri::command]
async fn get_generated_yaml(state: State<'_, AppState>) -> Result<String, String> {
    state
        .service
        .get_generated_yaml()
        .await
        .map_err(|e| e.to_string())
}

// ---------- Updates & Desktop Shell Helpers ----------

#[tauri::command]
async fn check_app_update(state: State<'_, AppState>) -> Result<AppUpdateInfo, String> {
    state
        .service
        .check_app_update(None)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn download_app_update(
    state: State<'_, AppState>,
    download_url: String,
    asset_name: String,
) -> Result<DownloadedUpdateResult, String> {
    state
        .service
        .download_app_update(&download_url, &asset_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn install_app_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    file_path: String,
) -> Result<String, String> {
    let plan = tokio::task::spawn_blocking(move || desktop_updater::install_downloaded_update(&file_path))
        .await
        .map_err(|e| format!("安装任务异常: {}", e))?
        .map_err(|e| e.to_string())?;

    match plan {
        desktop_updater::InstallPlan::Relaunch { program, args } => {
            state.local_api.stop().await;
            let _ = state.service.core.stop().await;
            // Release single-instance lock BEFORE spawning the new binary so Linux (D-Bus)
            // and macOS (Unix socket) relaunches do not collide with the exiting process.
            tauri_plugin_single_instance::destroy(&app);
            let mut cmd = Command::new(&program);
            cmd.args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            cmd.spawn()
                .map_err(|e| format!("更新已安装，但自动重启失败（请手动打开客户端）: {}", e))?;
            state.skip_exit_cleanup.store(true, Ordering::SeqCst);
            let app_exit = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                app_exit.exit(0);
            });
            Ok("更新安装完成，正在自动重启客户端...".to_string())
        }
        desktop_updater::InstallPlan::ExitForInstaller(msg) => {
            let cfg = state.service.config_clone().await;
            if cfg.settings.system_proxy {
                let _ = sysproxy::apply_system_proxy(false, cfg.settings.mixed_port, &[]);
            }
            state.local_api.stop().await;
            let _ = state.service.core.stop().await;
            tauri_plugin_single_instance::destroy(&app);
            state.skip_exit_cleanup.store(true, Ordering::SeqCst);
            let app_exit = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                app_exit.exit(0);
            });
            Ok(msg)
        }
        desktop_updater::InstallPlan::OpenedFallback(msg) => Ok(msg),
    }
}

#[tauri::command]
async fn check_core_update(state: State<'_, AppState>) -> Result<CoreUpdateInfo, String> {
    let bin = MihomoManager::find_binary();
    let tun_perm = sysproxy::check_tun_permission(bin.as_deref());
    state
        .service
        .check_core_update(tun_perm)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn upgrade_mihomo_core(state: State<'_, AppState>) -> Result<CoreUpgradeResult, String> {
    let (_cfg, new_version, tun_needs_regrant) = state
        .service
        .upgrade_mihomo_core(|p| sysproxy::check_tun_permission(Some(p)).ready, true)
        .await
        .map_err(|e| e.to_string())?;
    Ok(CoreUpgradeResult {
        snapshot: snapshot(&state).await,
        new_version,
        tun_needs_regrant,
    })
}

#[tauri::command]
async fn open_external_url(url: String) -> Result<(), String> {
    desktop_updater::open_external_target(&url).map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_downloaded_folder(file_path: String) -> Result<(), String> {
    desktop_updater::open_file_folder(&file_path).map_err(|e| e.to_string())
}

// ---------- Custom / Chained Nodes, Diagnostics, Backup/WebDAV, Global Override & Local API ----------

#[tauri::command]
async fn parse_node_uris(
    state: State<'_, AppState>,
    input: String,
) -> Result<Vec<ParsedNodePreview>, String> {
    Ok(state.service.parse_node_uris(&input))
}

#[tauri::command]
async fn save_custom_node(
    state: State<'_, AppState>,
    node: CustomNode,
    select_after_save: Option<bool>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .save_custom_node(node, select_after_save.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn toggle_custom_node(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .toggle_custom_node(&id, enabled)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn delete_custom_node(
    state: State<'_, AppState>,
    id: String,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .delete_custom_node(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn test_route(
    state: State<'_, AppState>,
    req: RouteTestRequest,
) -> Result<RouteTestResult, String> {
    state
        .service
        .test_route(req)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn node_details(state: State<'_, AppState>, name: String) -> Result<serde_json::Value, String> {
    let cfg = state.service.config_clone().await;
    Ok(state.service.core.node_details(&cfg, &name).await)
}

#[tauri::command]
async fn probe_outbound(state: State<'_, AppState>, node: String, specific: Option<bool>) -> Result<serde_json::Value, String> {
    let cfg = state.service.config_clone().await;
    kaze_core::diagnostics::probe_outbound(&cfg, &state.service.core, &node, specific.unwrap_or_default()).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn probe_node_exit(
    state: State<'_, AppState>,
    node_name: String,
) -> Result<NodeExitProbeResult, String> {
    state
        .service
        .probe_node_exit(&node_name)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_leak_test(state: State<'_, AppState>) -> Result<LeakTestResult, String> {
    state
        .service
        .run_leak_test()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn export_backup(
    state: State<'_, AppState>,
    scopes: BackupScopes,
    passphrase: Option<String>,
) -> Result<BackupExportResult, String> {
    state
        .service
        .export_backup(scopes, passphrase)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn inspect_backup(
    state: State<'_, AppState>,
    raw_json: String,
    passphrase: Option<String>,
) -> Result<BackupInspectResult, String> {
    state
        .service
        .inspect_backup(&raw_json, passphrase)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn import_backup(
    state: State<'_, AppState>,
    raw_json: String,
    passphrase: Option<String>,
    mode: String,
    scopes: BackupScopes,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .import_backup(&raw_json, passphrase, &mode, scopes)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn save_webdav_config(
    state: State<'_, AppState>,
    webdav: WebDavSyncConfig,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .save_webdav_config(webdav)
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn test_webdav(
    state: State<'_, AppState>,
    webdav: WebDavSyncConfig,
) -> Result<WebDavTestResult, String> {
    state
        .service
        .test_webdav(webdav)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn push_webdav(
    state: State<'_, AppState>,
    webdav: WebDavSyncConfig,
    scopes: BackupScopes,
    passphrase: Option<String>,
) -> Result<WebDavSyncResult, String> {
    state
        .service
        .push_webdav(webdav, scopes, passphrase)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pull_webdav_inspect(
    state: State<'_, AppState>,
    webdav: WebDavSyncConfig,
    passphrase: Option<String>,
) -> Result<WebDavSyncResult, String> {
    state
        .service
        .pull_webdav_inspect(webdav, passphrase)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_global_override(state: State<'_, AppState>) -> Result<GlobalOverrideConfig, String> {
    Ok(state.service.get_global_override().await)
}

#[tauri::command]
async fn validate_global_override(
    state: State<'_, AppState>,
    yaml: String,
    enabled: bool,
) -> Result<GlobalOverrideValidationResult, String> {
    Ok(state.service.validate_global_override(yaml, enabled).await)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveGlobalOverrideResponse {
    validation: GlobalOverrideValidationResult,
    state: AppStateSnapshot,
}

#[tauri::command]
async fn save_global_override(
    state: State<'_, AppState>,
    yaml: String,
    enabled: bool,
) -> Result<SaveGlobalOverrideResponse, String> {
    let validation = state
        .service
        .save_global_override(yaml, enabled)
        .await
        .map_err(|e| e.to_string())?;
    Ok(SaveGlobalOverrideResponse {
        validation,
        state: snapshot(&state).await,
    })
}

#[tauri::command]
async fn get_local_api_status(state: State<'_, AppState>) -> Result<LocalApiStatus, String> {
    let cfg = state.service.config_clone().await;
    Ok(state.local_api.status(&cfg).await)
}

#[tauri::command]
async fn regenerate_local_api_token(
    state: State<'_, AppState>,
) -> Result<AppStateSnapshot, String> {
    state
        .service
        .regenerate_local_api_token()
        .await
        .map_err(|e| e.to_string())?;
    Ok(snapshot(&state).await)
}

#[tauri::command]
async fn get_ai_guide(
    state: State<'_, AppState>,
    section: Option<String>,
) -> Result<String, String> {
    let cfg = state.service.config_clone().await;
    let mcp_url = format!("http://127.0.0.1:{}/mcp", cfg.settings.local_api_port);
    Ok(state
        .service
        .render_ai_guide(mcp_url, false, section.as_deref())
        .await)
}

#[cfg(target_os = "linux")]
fn ensure_linux_desktop_icon() {
    use std::fs;
    use std::path::Path;
    let Ok(exe_path) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe_path.to_string_lossy();
    let is_dev_build = exe_str.contains("/target/");

    let exec_target = if let Ok(appimage) = std::env::var("APPIMAGE") {
        if appimage.trim().is_empty() {
            return;
        }
        std::path::PathBuf::from(appimage)
    } else if exe_str.starts_with("/tmp/.mount_") {
        return;
    } else {
        exe_path.clone()
    };

    if !is_dev_build
        && std::env::var("APPIMAGE").is_err()
        && (Path::new("/usr/share/applications/Mio.desktop").exists()
            || Path::new("/usr/share/applications/Mihomo.desktop").exists()
            || Path::new("/usr/share/applications/kaze.desktop").exists())
    {
        if let Some(data_local) = dirs::data_local_dir() {
            let apps_dir = data_local.join("applications");
            let _ = fs::remove_file(apps_dir.join("kaze.desktop"));
            let _ = fs::remove_file(apps_dir.join("io.kaze.mihomo.desktop"));
        }
        return;
    }

    let Some(exe_name) = exe_path.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    let Some(data_local) = dirs::data_local_dir() else {
        return;
    };

    let icon_dir = data_local.join("icons/hicolor/256x256/apps");
    let apps_dir = data_local.join("applications");
    let _ = fs::create_dir_all(&icon_dir);
    let _ = fs::create_dir_all(&apps_dir);

    let icon_bytes = include_bytes!("../icons/128x128@2x.png");
    let icon_path = icon_dir.join(format!("{}.png", exe_name));
    let _ = fs::write(&icon_path, icon_bytes);
    let _ = fs::write(icon_dir.join("io.kaze.mihomo.png"), icon_bytes);

    let desktop_content = format!(
        "[Desktop Entry]\nType=Application\nName=Mio\nComment=Lightweight cross-platform proxy client powered by Mihomo\nExec=\"{}\"\nIcon={}\nTerminal=false\nCategories=Network;\nStartupWMClass={}\nNoDisplay={}\n",
        exec_target.display(),
        icon_path.display(),
        exe_name,
        if is_dev_build { "true" } else { "false" }
    );
    let _ = fs::write(apps_dir.join(format!("{}.desktop", exe_name)), &desktop_content);
    let _ = fs::write(apps_dir.join("io.kaze.mihomo.desktop"), &desktop_content);
}

const TRAY_WEBVIEW_IDLE_SECS: u64 = 15;

fn configure_main_window(window: &tauri::WebviewWindow) {
    if let Ok(win_icon) =
        tauri::image::Image::from_bytes(include_bytes!("../icons/128x128@2x.png"))
    {
        let _ = window.set_icon(win_icon);
    }
    #[cfg(target_os = "windows")]
    enable_windows_rounded_corners(window);
}

fn schedule_tray_sleep(app: &tauri::AppHandle) {
    let st = app.state::<AppState>();
    let gen = st.hide_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(TRAY_WEBVIEW_IDLE_SECS)).await;
        let st = handle.state::<AppState>();
        if st.hide_generation.load(Ordering::SeqCst) != gen
            || st.skip_exit_cleanup.load(Ordering::SeqCst)
        {
            return;
        }
        if let Some(win) = handle.get_webview_window("main") {
            if !win.is_visible().unwrap_or(false) {
                st.tray_sleeping.store(true, Ordering::SeqCst);
                let _ = win.destroy();
                kaze_core::mrs::invalidate_all_cache();
                app_icons::clear_icon_cache();
            }
        }
    });
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(st) = app.try_state::<AppState>() {
        st.hide_generation.fetch_add(1, Ordering::SeqCst);
        st.tray_sleeping.store(false, Ordering::SeqCst);
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        let _ = app.emit("window-visibility-changed", true);
        return;
    }
    if let Some(win_cfg) = app.config().app.windows.first().cloned() {
        if let Ok(builder) = WebviewWindowBuilder::from_config(app, &win_cfg) {
            if let Ok(w) = builder.build() {
                configure_main_window(&w);
                let _ = w.show();
                let _ = w.set_focus();
                let _ = app.emit("window-visibility-changed", true);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn enable_windows_rounded_corners(window: &tauri::WebviewWindow) {
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut std::ffi::c_void,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }
    if let Ok(hwnd) = window.hwnd() {
        let preference = DWMWCP_ROUND;
        // SAFETY: valid top-level HWND and stack-allocated u32 matching cb_attribute.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd.0 as *mut std::ffi::c_void,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&preference as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn wait_for_uac_handoff_parent() {
    let mut args = std::env::args();
    let mut wait_pid: Option<u32> = None;
    while let Some(arg) = args.next() {
        if arg == "--uac-wait-pid" {
            wait_pid = args.next().and_then(|s| s.parse::<u32>().ok());
            break;
        }
    }
    let Some(pid) = wait_pid.filter(|&p| p > 0 && p != std::process::id()) else {
        return;
    };
    const SYNCHRONIZE: u32 = 0x0010_0000;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: isize) -> i32;
    }
    // SAFETY: query-only process wait handle, immediately closed after waiting for parent exit.
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle != 0 && handle != -1 {
            let _ = WaitForSingleObject(handle, 5000);
            let _ = CloseHandle(handle);
        }
    }
}

pub fn run() {
    #[cfg(target_os = "windows")]
    wait_for_uac_handoff_parent();

    let mut builder = tauri::Builder::default();
    let custom_data_dir = std::env::var("KAZE_DATA_DIR")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if !custom_data_dir {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }));
    }

    let app = builder
        .setup(move |app| {
            let st = app.state::<AppState>();
            let initial_cfg = tauri::async_runtime::block_on(st.service.config_clone());
            let tray_arc = st.tray.clone();
            let config_arc = st.service.config.clone();
            let core_arc = st.service.core.clone();

            if let Some(main_win) = app.get_webview_window("main") {
                configure_main_window(&main_win);
            }

            let show_i = MenuItem::with_id(app, "show", "打开主窗口", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let mode_rule = CheckMenuItem::with_id(
                app,
                "mode_rule",
                "规则模式 (Rule)",
                true,
                initial_cfg.settings.mode == "rule",
                None::<&str>,
            )?;
            let mode_global = CheckMenuItem::with_id(
                app,
                "mode_global",
                "全局模式 (Global)",
                true,
                initial_cfg.settings.mode == "global",
                None::<&str>,
            )?;
            let mode_direct = CheckMenuItem::with_id(
                app,
                "mode_direct",
                "直连模式 (Direct)",
                true,
                initial_cfg.settings.mode == "direct",
                None::<&str>,
            )?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let sys_proxy_i = CheckMenuItem::with_id(
                app,
                "toggle_sys_proxy",
                "系统代理 (System Proxy)",
                true,
                initial_cfg.settings.system_proxy,
                None::<&str>,
            )?;
            let tun_mode_i = CheckMenuItem::with_id(
                app,
                "toggle_tun",
                "TUN 虚拟网卡模式",
                true,
                initial_cfg.settings.enable_tun,
                None::<&str>,
            )?;
            let sep3 = PredefinedMenuItem::separator(app)?;
            let refresh_subs_i =
                MenuItem::with_id(app, "refresh_subs", "刷新全部订阅", true, None::<&str>)?;
            let restart_core_i =
                MenuItem::with_id(app, "restart_core", "重启 Mihomo 内核", true, None::<&str>)?;
            let open_dir_i =
                MenuItem::with_id(app, "open_config_dir", "打开配置目录", true, None::<&str>)?;
            let sep4 = PredefinedMenuItem::separator(app)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出程序", true, None::<&str>)?;

            let menu = Menu::with_items(
                app,
                &[
                    &show_i,
                    &sep1,
                    &mode_rule,
                    &mode_global,
                    &mode_direct,
                    &sep2,
                    &sys_proxy_i,
                    &tun_mode_i,
                    &sep3,
                    &refresh_subs_i,
                    &restart_core_i,
                    &open_dir_i,
                    &sep4,
                    &quit_i,
                ],
            )?;

            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;

            let tray = TrayIconBuilder::with_id("main-tray")
                .icon(tray_icon)
                .tooltip("Mio")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main_window(app),
                    "mode_rule" | "mode_global" | "mode_direct" => {
                        let target_mode = match event.id.as_ref() {
                            "mode_global" => "global",
                            "mode_direct" => "direct",
                            _ => "rule",
                        }
                        .to_string();
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = handle.state::<AppState>();
                            if let Ok(cfg) = st.service.set_mode(&target_mode).await {
                                sync_tray_menu(&st, &cfg).await;
                            }
                            let _ = handle.emit("tray-state-updated", ());
                        });
                    }
                    "toggle_sys_proxy" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = handle.state::<AppState>();
                            let (enable, cfg) = {
                                let mut g = st.service.config.lock().await;
                                let next = !g.settings.system_proxy;
                                g.settings.system_proxy = next;
                                let _ = store::save_config(&g);
                                (next, g.clone())
                            };
                            if let Err(err) = sysproxy::apply_system_proxy(
                                enable,
                                cfg.settings.mixed_port,
                                &cfg.settings.bypass_domains,
                            ) {
                                st.service
                                    .core
                                    .push_log("error", format!("托盘切换系统代理失败: {}", err))
                                    .await;
                                let rollback = {
                                    let mut g = st.service.config.lock().await;
                                    g.settings.system_proxy = !enable;
                                    let _ = store::save_config(&g);
                                    g.clone()
                                };
                                sync_tray_menu(&st, &rollback).await;
                            } else {
                                sync_tray_menu(&st, &cfg).await;
                            }
                            let _ = handle.emit("tray-state-updated", ());
                        });
                    }
                    "toggle_tun" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = handle.state::<AppState>();
                            let target = !st.service.config.lock().await.settings.enable_tun;
                            if target {
                                #[cfg(windows)]
                                if let Some(warning) = tun_preflight().await {
                                    let cfg = st.service.config_clone().await;
                                    sync_tray_menu(&st, &cfg).await;
                                    show_main_window(&handle);
                                    let _ = handle.emit("tun-preflight-warning", warning);
                                    return;
                                }
                            }
                            if let Err(error) = toggle_tun(handle.clone(), st.clone(), target).await {
                                st.service.core.push_log("error", error).await;
                                let cfg = st.service.config_clone().await;
                                sync_tray_menu(&st, &cfg).await;
                            }
                            let _ = handle.emit("tray-state-updated", ());
                        });
                    }
                    "refresh_subs" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = handle.state::<AppState>();
                            let refreshed = st.service.refresh_providers().await.unwrap_or(0);
                            let _ = handle.emit("tray-state-updated", refreshed > 0);
                        });
                    }
                    "restart_core" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = handle.state::<AppState>();
                            let cfg = st.service.config_clone().await;
                            let _ = st.service.core.restart(&cfg).await;
                            let _ = handle.emit("tray-state-updated", ());
                        });
                    }
                    "open_config_dir" => {
                        let dir = store::app_data_dir().display().to_string();
                        let _ = desktop_updater::open_external_target(&dir);
                    }
                    "quit" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let st = handle.state::<AppState>();
                            st.skip_exit_cleanup.store(true, Ordering::SeqCst);
                            let cfg = st.service.config_clone().await;
                            if cfg.settings.system_proxy {
                                let _ = sysproxy::apply_system_proxy(
                                    false,
                                    cfg.settings.mixed_port,
                                    &[],
                                );
                            }
                            st.local_api.stop().await;
                            let _ = st.service.core.stop().await;
                            handle.exit(0);
                        });
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            let tray_controls = TrayControls {
                tray,
                mode_rule,
                mode_global,
                mode_direct,
                sys_proxy: sys_proxy_i,
                tun_mode: tun_mode_i,
            };
            let tray_slot = tray_arc.clone();
            let init_cfg_for_tray = initial_cfg.clone();
            let app_handle_boot = app.handle().clone();
            let config_boot = config_arc.clone();
            let core_boot = core_arc.clone();
            tauri::async_runtime::spawn(async move {
                *tray_slot.lock().await = Some(tray_controls);
                {
                    let st = app_handle_boot.state::<AppState>();
                    sync_tray_menu(&st, &init_cfg_for_tray).await;
                }

                let mut boot_cfg = init_cfg_for_tray;
                if boot_cfg.settings.enable_tun {
                    let bin = MihomoManager::find_binary();
                    if !sysproxy::check_tun_permission(bin.as_deref()).ready {
                        boot_cfg.settings.enable_tun = false;
                        {
                            let mut g = config_boot.lock().await;
                            g.settings.enable_tun = false;
                            let _ = store::save_config(&g);
                        }
                        core_boot
                            .push_log(
                                "warn",
                                "检测到当前未具备 TUN 权限，已自动回退为非 TUN 启动（可随时在界面重新授权开启）",
                            )
                            .await;
                        let st = app_handle_boot.state::<AppState>();
                        sync_tray_menu(&st, &boot_cfg).await;
                    }
                }

                if let Err(e) = start_with_fallback(&app_handle_boot.state::<AppState>(), &mut boot_cfg).await {
                    core_boot
                        .push_log("error", format!("启动内核失败: {}", e))
                        .await;
                } else if boot_cfg.settings.system_proxy {
                    if core_boot.has_blocking_port_conflict().await {
                        core_boot
                            .push_log(
                                "warn",
                                format!(
                                    "端口 {} 未成功监听，已跳过写入操作系统代理以免流量转发至冲突进程",
                                    boot_cfg.settings.mixed_port
                                ),
                            )
                            .await;
                    } else {
                        let _ = sysproxy::apply_system_proxy(
                            true,
                            boot_cfg.settings.mixed_port,
                            &boot_cfg.settings.bypass_domains,
                        );
                    }
                }
                #[cfg(windows)]
                {
                    let env_checks =
                        tokio::task::spawn_blocking(kaze_core::diagnostics::environment_health_checks)
                            .await
                            .unwrap_or_default();
                    for item in env_checks {
                        if item.severity == "warn" {
                            core_boot
                                .push_log("warn", format!("环境检查 [{}]：{}", item.title, item.detail))
                                .await;
                        }
                    }
                }
                {
                    let st = app_handle_boot.state::<AppState>();
                    let hook_app = app_handle_boot.clone();
                    st.local_api
                        .set_state_changed_hook(Arc::new(move || {
                            let h = hook_app.clone();
                            tauri::async_runtime::spawn(async move {
                                let st = h.state::<AppState>();
                                let cfg = st.service.config_clone().await;
                                sync_tray_menu(&st, &cfg).await;
                                let _ = h.emit("tray-state-updated", ());
                            });
                        }))
                        .await;
                    if boot_cfg.settings.local_api_enabled {
                        if let Err(e) = st
                            .local_api
                            .apply_settings(st.service.clone(), &boot_cfg)
                            .await
                        {
                            core_boot.push_log("error", e).await;
                        }
                    }
                }
                let _ = app_handle_boot.emit("tray-state-updated", ());
                let monitor = app_handle_boot.clone();
                tauri::async_runtime::spawn(async move { monitor_network(monitor).await; });
                // Validated HTTP pools are file-backed, so Mihomo cannot replace
                // good nodes with an empty automatic download.
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    let st = app_handle_boot.state::<AppState>();
                    if st.skip_exit_cleanup.load(Ordering::SeqCst) { break; }
                    if st.service.core.is_running().await.0
                        && matches!(st.service.refresh_due_providers().await, Ok(n) if n > 0)
                    {
                        let _ = app_handle_boot.emit("tray-state-updated", true);
                    }
                }
            });

            Ok(())
        })
        .on_window_event({
            let was_minimized = Arc::new(AtomicBool::new(false));
            move |window, event| {
                if window.label() != "main" {
                    return;
                }
                match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = window.hide();
                        let _ = window.emit("window-visibility-changed", false);
                        schedule_tray_sleep(window.app_handle());
                    }
                    WindowEvent::Resized(_) => {
                        let minimized = window.is_minimized().unwrap_or(false);
                        if was_minimized.swap(minimized, Ordering::SeqCst) != minimized {
                            let visible = !minimized && window.is_visible().unwrap_or(true);
                            let _ = window.emit("window-visibility-changed", visible);
                        }
                    }
                    WindowEvent::Focused(true) => {
                        let visible = window.is_visible().unwrap_or(true)
                            && !window.is_minimized().unwrap_or(false);
                        if visible {
                            if let Some(st) = window.app_handle().try_state::<AppState>() {
                                st.hide_generation.fetch_add(1, Ordering::SeqCst);
                                st.tray_sleeping.store(false, Ordering::SeqCst);
                            }
                            was_minimized.store(false, Ordering::SeqCst);
                            let _ = window.emit("window-visibility-changed", true);
                        }
                    }
                    WindowEvent::Focused(false) => {
                        let minimized = window.is_minimized().unwrap_or(false);
                        let visible = window.is_visible().unwrap_or(true);
                        if minimized || !visible {
                            was_minimized.store(minimized, Ordering::SeqCst);
                            let _ = window.emit("window-visibility-changed", false);
                        }
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            start_core,
            stop_core,
            restart_core,
            clear_cache,
            open_config_dir,
            set_mode,
            toggle_system_proxy,
            tun_preflight,
            get_environment_checks,
            toggle_tun,
            grant_tun_permission,
            toggle_autostart,
            update_settings,
            import_url_subscription,
            save_subscription,
            save_uploaded_subscription,
            get_subscription_yaml,
            save_subscription_yaml,
            set_subscription_update_proxy,
            activate_single_subscription,
            inspect_subscription_config,
            delete_subscription,
            toggle_subscription,
            refresh_subscription,
            refresh_providers,
            save_proxy_group,
            reorder_proxy_groups,
            reorder_single_sub_groups,
            apply_builtin_ruleset,
            get_rule_providers,
            update_rule_provider,
            query_ruleset_entries,
            search_all_rulesets,
            delete_proxy_group,
            save_rule,
            toggle_rule,
            delete_rule,
            get_proxies,
            select_proxy,
            test_group_delay,
            test_proxy_delay,
            get_traffic,
            get_traffic_stats,
            clear_traffic_stats,
            get_connections,
            get_system_processes,
            app_icons::get_app_icon,
            close_connection,
            close_all_connections,
            get_logs,
            clear_logs,
            get_generated_yaml,
            check_app_update,
            download_app_update,
            install_app_update,
            check_core_update,
            upgrade_mihomo_core,
            open_external_url,
            open_downloaded_folder,
            parse_node_uris,
            save_custom_node,
            toggle_custom_node,
            delete_custom_node,
            test_route,
            probe_outbound,
            node_details,
            probe_node_exit,
            run_leak_test,
            export_backup,
            inspect_backup,
            import_backup,
            save_webdav_config,
            test_webdav,
            push_webdav,
            pull_webdav_inspect,
            get_global_override,
            validate_global_override,
            save_global_override,
            get_local_api_status,
            regenerate_local_api_token,
            get_ai_guide,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Mihomo Desktop application");

    // Initialize persistent config & AppState strictly AFTER `.build()` returns (where
    // `tauri-plugin-single-instance` has already acquired the lock and exited any duplicate
    // instance) and strictly BEFORE `app.run()` creates the webview window & runs `.setup()`.
    #[cfg(target_os = "linux")]
    ensure_linux_desktop_icon();

    let mut initial_cfg = store::load_config().unwrap_or_default();
    let reconciled_autostart =
        autostart::reconcile_on_startup(initial_cfg.settings.launch_at_login);
    if initial_cfg.settings.launch_at_login != reconciled_autostart {
        initial_cfg.settings.launch_at_login = reconciled_autostart;
        let _ = store::save_config(&initial_cfg);
    }
    let config_arc = Arc::new(Mutex::new(initial_cfg));
    let core_arc = Arc::new(MihomoManager::new());
    let service = AppService::new(config_arc.clone(), core_arc.clone());
    let local_api = LocalApiManager::new();
    let tray_arc = Arc::new(Mutex::new(None));
    let skip_exit_arc = Arc::new(AtomicBool::new(false));
    let hide_gen_arc = Arc::new(AtomicU64::new(0));
    let tray_sleeping_arc = Arc::new(AtomicBool::new(false));

    app.manage(AppState {
        service,
        local_api: local_api.clone(),
        tray: tray_arc,
        skip_exit_cleanup: skip_exit_arc.clone(),
        hide_generation: hide_gen_arc,
        tray_sleeping: tray_sleeping_arc.clone(),
    });

    let cleanup_core = core_arc;
    let cleanup_local_api = local_api;
    let cleanup_cfg = config_arc;
    let cleanup_skip = skip_exit_arc;
    let cleanup_tray_sleeping = tray_sleeping_arc;

    app.run(move |app_handle, event| {
        if let RunEvent::ExitRequested { ref api, code, .. } = event {
            if code.is_none()
                && !cleanup_skip.load(Ordering::SeqCst)
                && cleanup_tray_sleeping.load(Ordering::SeqCst)
            {
                api.prevent_exit();
                return;
            }
        }
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen {
            has_visible_windows: false,
            ..
        } = event
        {
            show_main_window(app_handle);
            return;
        }
        let _ = app_handle;
        if let RunEvent::Exit = event {
            if cleanup_skip.load(Ordering::SeqCst) {
                return;
            }
            tauri::async_runtime::block_on(async {
                cleanup_local_api.stop().await;
                let cfg = cleanup_cfg.lock().await.clone();
                if cfg.settings.system_proxy {
                    let _ = sysproxy::apply_system_proxy(false, cfg.settings.mixed_port, &[]);
                }
                let _ = cleanup_core.stop().await;
            });
        }
    });
}
