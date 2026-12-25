import { Suspense, lazy, startTransition, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  isPhysicalNode,
  resolvePrimaryProxyTarget,
  splitNodePrefix,
} from "./lib/proxyNodes";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import {
  AlertCircle,
  CheckCircle2,
  Loader2,
  Lock,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import {
  api,
  initRuntime,
  isTauri,
  openwrtLogin,
  openwrtLogout,
  setUnauthorizedListener,
  UnauthorizedError,
} from "./lib/api";
import { isDarkTheme, normalizeTheme } from "./lib/themes";
import { useCorePolling } from "./hooks/useCorePolling";
import { useDelayTest } from "./hooks/useDelayTest";
import mioLogo from "./assets/mio-logo.png";
import { Sidebar, type DesktopPlatform } from "./components/Sidebar";
import { Titlebar } from "./components/Titlebar";
import { SubscriptionSummary } from "./components/SubscriptionSummary";
import { HomeView } from "./components/HomeView";
import { Modal } from "./components/Modal";
import { ChunkErrorBoundary } from "./components/ChunkErrorBoundary";
import {
  ConfirmDangerModal,
  ConfirmDeleteModal,
} from "./components/ConfirmModals";
import type { ChainPresetKind } from "./components/CustomNodeModal";
import type { SettingsTab } from "./components/SettingsView";

const ProxiesView = lazy(() =>
  import("./components/ProxiesView").then((m) => ({ default: m.ProxiesView }))
);
const SubscriptionsView = lazy(() =>
  import("./components/SubscriptionsView").then((m) => ({ default: m.SubscriptionsView }))
);
const ConnectionsView = lazy(() =>
  import("./components/ConnectionsView").then((m) => ({ default: m.ConnectionsView }))
);
const RulesView = lazy(() =>
  import("./components/RulesView").then((m) => ({ default: m.RulesView }))
);
const DevicesView = lazy(() =>
  import("./components/DevicesView").then((m) => ({ default: m.DevicesView }))
);
const LogsView = lazy(() =>
  import("./components/LogsView").then((m) => ({ default: m.LogsView }))
);
const SettingsView = lazy(() =>
  import("./components/SettingsView").then((m) => ({ default: m.SettingsView }))
);
const DevicePolicyModal = lazy(() =>
  import("./components/DevicePolicyModal").then((m) => ({ default: m.DevicePolicyModal }))
);
const GroupModal = lazy(() =>
  import("./components/GroupModal").then((m) => ({ default: m.GroupModal }))
);
const RuleModal = lazy(() =>
  import("./components/RuleModal").then((m) => ({ default: m.RuleModal }))
);
const RuleSetViewerModal = lazy(() =>
  import("./components/RuleSetViewerModal").then((m) => ({ default: m.RuleSetViewerModal }))
);
const YamlEditorModal = lazy(() =>
  import("./components/YamlEditorModal").then((m) => ({ default: m.YamlEditorModal }))
);
const ImportLocalModal = lazy(() =>
  import("./components/ImportLocalModal").then((m) => ({ default: m.ImportLocalModal }))
);
const UpdateModal = lazy(() =>
  import("./components/UpdateModal").then((m) => ({ default: m.UpdateModal }))
);
const CustomNodeModal = lazy(() =>
  import("./components/CustomNodeModal").then((m) => ({ default: m.CustomNodeModal }))
);
const NodeProbeModal = lazy(() =>
  import("./components/NodeProbeModal").then((m) => ({ default: m.NodeProbeModal }))
);
const LogsModal = lazy(() =>
  import("./components/LogsModal").then((m) => ({ default: m.LogsModal }))
);
const GenYamlModal = lazy(() =>
  import("./components/GenYamlModal").then((m) => ({ default: m.GenYamlModal }))
);
import type {
  AppSettings,
  AppStateSnapshot,
  AppUpdateInfo,
  CoreUpdateInfo,
  CustomNode,
  CustomProxyGroup,
  CustomRule,
  DevicePolicy,
  DownloadedUpdateResult,
  NavTab,
  ProxiesOverview,
  ProxyMode,
  RuleProviderItem,
  RuntimeMode,
  Subscription,
  SubscriptionYamlPayload,
  ThemeMode,
} from "./types";

const EMPTY_PROXIES: ProxiesOverview = {
  groups: [],
  totalNodes: 0,
  providers: {},
};

function detectPlatform(hint?: string): DesktopPlatform {
  if (hint === "macos" || hint === "windows" || hint === "linux") return hint;
  const ua = typeof navigator !== "undefined" ? navigator.userAgent.toLowerCase() : "";
  if (ua.includes("mac")) return "macos";
  if (ua.includes("win")) return "windows";
  return "linux";
}

export function App() {
  const [runtimeReady, setRuntimeReady] = useState(isTauri());
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(
    isTauri() ? "desktop" : "preview"
  );
  const [authRequired, setAuthRequired] = useState(false);
  const [authenticated, setAuthenticated] = useState(true);
  const [loginPassword, setLoginPassword] = useState("");
  const [loginError, setLoginError] = useState<string | null>(null);
  const [loggingIn, setLoggingIn] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);

  const [tab, setTab] = useState<NavTab>("home");
  const [settingsInitialTab, setSettingsInitialTab] = useState<SettingsTab | undefined>(undefined);
  const [searchQuery, setSearchQuery] = useState("");
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const stateRef = useRef<AppStateSnapshot | null>(state);
  stateRef.current = state;
  const [proxies, setProxies] = useState<ProxiesOverview>(EMPTY_PROXIES);
  const proxiesRef = useRef<ProxiesOverview>(proxies);
  proxiesRef.current = proxies;

  // Loading states
  const [updatingProvider, setUpdatingProvider] = useState<string | null>(null);
  const [refreshingSubs, setRefreshingSubs] = useState(false);
  const [refreshingSubId, setRefreshingSubId] = useState<string | null>(null);
  const [restartingCore, setRestartingCore] = useState(false);
  const [keepingFilteredNodes, setKeepingFilteredNodes] = useState<Set<string>>(() => new Set());
  const [busyTun, setBusyTun] = useState(false);
  const [tunWarning, setTunWarning] = useState<string | null>(null);
  const [busyAutostart, setBusyAutostart] = useState(false);

  // Modals
  const [groupModalOpen, setGroupModalOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<CustomProxyGroup | null>(null);
  const [ruleModalOpen, setRuleModalOpen] = useState(false);
  const [editingRule, setEditingRule] = useState<CustomRule | null>(null);
  const [viewingRuleset, setViewingRuleset] = useState<{
    name: string;
    currentAction?: string | null;
    initialQuery?: string;
  } | null>(null);
  const [deviceModalOpen, setDeviceModalOpen] = useState(false);
  const [editingDevice, setEditingDevice] = useState<{
    policy: DevicePolicy;
    ipReadOnly: boolean;
    hostnameHint?: string;
  } | null>(null);
  const [yamlModalOpen, setYamlModalOpen] = useState(false);
  const [yamlPayload, setYamlPayload] = useState<SubscriptionYamlPayload | null>(null);
  const [importLocalOpen, setImportLocalOpen] = useState(false);
  const [logsModalOpen, setLogsModalOpen] = useState(false);
  const [globeActive, setGlobeActive] = useState(false);
  const [genYamlPreview, setGenYamlPreview] = useState<string | null>(null);
  const [customNodeModal, setCustomNodeModal] = useState<{
    editing: CustomNode | null;
    preset: ChainPresetKind;
  } | null>(null);
  const [probeNodeName, setProbeNodeName] = useState<string | null>(null);
  const [openWrtUpgradeMsg, setOpenWrtUpgradeMsg] = useState<string | null>(null);

  // App & Core Updater states
  const [appUpdate, setAppUpdate] = useState<AppUpdateInfo | null>(null);
  const [appUpdateError, setAppUpdateError] = useState<string | null>(null);
  const [coreUpdate, setCoreUpdate] = useState<CoreUpdateInfo | null>(null);
  const [checkingAppUpdate, setCheckingAppUpdate] = useState(false);
  const [downloadingAppUpdate, setDownloadingAppUpdate] = useState(false);
  const [installingAppUpdate, setInstallingAppUpdate] = useState(false);
  const [installAppError, setInstallAppError] = useState<string | null>(null);
  const [downloadedAppFile, setDownloadedAppFile] =
    useState<DownloadedUpdateResult | null>(null);
  const [checkingCoreUpdate, setCheckingCoreUpdate] = useState(false);
  const [upgradingCore, setUpgradingCore] = useState(false);
  const [updateModalOpen, setUpdateModalOpen] = useState(false);

  const [deleteDialog, setDeleteDialog] = useState<{
    name: string;
    impact?: string;
    onConfirm: () => Promise<void>;
  } | null>(null);

  const [dangerDialog, setDangerDialog] = useState<{
    title: string;
    description: string;
    hint?: string;
    icon?: React.ReactNode;
    confirmLabel: string;
    onConfirm: () => Promise<void>;
  } | null>(null);

  const [toast, setToast] = useState<{ msg: string; error?: boolean } | null>(null);
  const toastTimer = useRef<number | null>(null);
  const themeSeqRef = useRef(0);
  const autoUpdateInFlightRef = useRef(false);
  const initialUpdateCheckedRef = useRef(false);
  const lastNotifiedUpdateVerRef = useRef<string | null>(null);
  const isLuciEmbed = useMemo(() => {
    if (typeof window === "undefined") return false;
    try {
      return new URLSearchParams(window.location.search).get("embed") === "luci";
    } catch {
      return false;
    }
  }, []);
  const [windowVisible, setWindowVisible] = useState<boolean>(() =>
    typeof document === "undefined" ? true : !document.hidden
  );

  useEffect(() => {
    const onVisibility = () => {
      setWindowVisible(!document.hidden);
    };
    document.addEventListener("visibilitychange", onVisibility);
    let disposed = false;
    let unlistenVis: (() => void) | null = null;
    if (isTauri()) {
      void listen<boolean>("window-visibility-changed", (ev) => {
        setWindowVisible(Boolean(ev.payload));
      }).then((fn) => {
        if (disposed) fn();
        else unlistenVis = fn;
      });
    }
    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", onVisibility);
      if (unlistenVis) unlistenVis();
    };
  }, []);

  const [showStats, setShowStats] = useState(false);
  const [failedIds, setFailedIds] = useState<string[]>([]);
  const [updatedIds, setUpdatedIds] = useState<string[]>([]);
  const navigateTab = useCallback((nextTab: NavTab, nextSettingsTab?: SettingsTab) => {
    setShowStats(false);
    if (nextTab === "settings") {
      setSettingsInitialTab(nextSettingsTab);
    }
    startTransition(() => {
      setTab(nextTab);
    });
    setSearchQuery("");
  }, []);

  const notify = useCallback((msg: string, error = false) => {
    setToast({ msg, error });
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(
      () => setToast(null),
      error ? 4500 : 3000
    );
  }, []);

  const loadAllRef = useRef<() => Promise<void>>(async () => {});
  const upgradePollRef = useRef<number | null>(null);

  const {
    traffic,
    downHistory,
    upHistory,
    seedPreviewTraffic,
    connections,
    closedHistory,
    connPaused,
    setConnPaused,
    mergeConnections,
    resetConnections,
    nextConnSeq,
    ruleProviders,
    setRuleProviders,
    logs,
    setLogs,
    lanDevices,
    loadingDevices,
    refreshLanDevices,
    systemProcesses,
  } = useCorePolling({
    state,
    tab,
    runtimeMode,
    authRequired,
    authenticated,
    logsModalOpen,
    globeActive: tab === "proxies" && globeActive,
    windowVisible,
    onBootPoll: () => void loadAllRef.current(),
  });

  const {
    testingNodes,
    groupTestProgress,
    healthTestProgress,
    handleTestGroup,
    handleTestSingle,
    handleTestAllHealth,
    refreshSubscriptionNodes,
    cancelAllTests,
  } = useDelayTest({
    proxiesRef,
    setProxies,
    notify,
  });

  const loadAll = useCallback(async (subscriptionsRefreshed = false) => {
    try {
      const snap = await api.getAppState();
      setBootError(null);
      setState(snap);
      if (snap.core.running) {
        const seq = nextConnSeq();
        const [, c, rp] = await Promise.all([
          subscriptionsRefreshed
            ? refreshSubscriptionNodes(true)
            : api.getProxies().then(setProxies),
          api.getConnections(),
          api.getRuleProviders().catch(() => [] as RuleProviderItem[]),
        ]);
        mergeConnections(c, seq);
        setRuleProviders(rp);
      } else {
        const cachedProxies = await api.getProxies().catch(() => EMPTY_PROXIES);
        setProxies(cachedProxies);
        resetConnections();
      }
      return snap;
    } catch (err) {
      if (err instanceof UnauthorizedError) {
        setAuthRequired(true);
        setAuthenticated(false);
        setState(null);
        resetSessionUiStateRef.current();
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      setBootError(msg);
      notify(msg, true);
    }
  }, [notify, mergeConnections, resetConnections, nextConnSeq, setRuleProviders, refreshSubscriptionNodes]);

  loadAllRef.current = async () => { await loadAll(); };

  const resetSessionUiStateRef = useRef<() => void>(() => {});

  const resetSessionUiState = useCallback(() => {
    if (upgradePollRef.current !== null) {
      window.clearInterval(upgradePollRef.current);
      upgradePollRef.current = null;
    }
    setLogsModalOpen(false);
    setGroupModalOpen(false);
    setEditingGroup(null);
    setRuleModalOpen(false);
    setEditingRule(null);
    setViewingRuleset(null);
    setDeviceModalOpen(false);
    setEditingDevice(null);
    setYamlModalOpen(false);
    setYamlPayload(null);
    setImportLocalOpen(false);
    setUpdateModalOpen(false);
    setCheckingAppUpdate(false);
    setDownloadingAppUpdate(false);
    setInstallingAppUpdate(false);
    setInstallAppError(null);
    setAppUpdateError(null);
    setGenYamlPreview(null);
    setCustomNodeModal(null);
    setProbeNodeName(null);
    setOpenWrtUpgradeMsg(null);
    setDeleteDialog(null);
    setDangerDialog(null);
    setUpdatedIds([]);
    setFailedIds([]);
    setTunWarning(null);
    setShowStats(false);
    setProxies(EMPTY_PROXIES);
    setRuleProviders([]);
    setLogs([]);
    resetConnections();
    cancelAllTests();
  }, [cancelAllTests, resetConnections, setRuleProviders]);

  resetSessionUiStateRef.current = resetSessionUiState;

  useEffect(() => {
    return () => {
      if (upgradePollRef.current !== null) {
        window.clearInterval(upgradePollRef.current);
        upgradePollRef.current = null;
      }
    };
  }, []);

  useEffect(() => {
    setUnauthorizedListener(() => {
      setAuthRequired(true);
      setAuthenticated(false);
      setState(null);
      resetSessionUiState();
    });
    let cancelled = false;
    void initRuntime().then((rt) => {
      if (cancelled) return;
      setRuntimeMode(rt.runtime);
      setAuthRequired(rt.authRequired);
      setAuthenticated(rt.authenticated);
      if (rt.runtime === "preview") {
        seedPreviewTraffic();
      }
      setRuntimeReady(true);
    });
    return () => {
      cancelled = true;
      setUnauthorizedListener(null);
    };
  }, [resetSessionUiState, seedPreviewTraffic]);

  useEffect(() => {
    if (!runtimeReady || (runtimeMode === "openwrt" && authRequired && !authenticated)) {
      return;
    }
    void loadAll();
    const timer = window.setTimeout(() => void loadAll(), 1400);
    let disposed = false;
    let unlistenTray: (() => void) | null = null;
    let unlistenTun: (() => void) | null = null;
    if (isTauri()) {
      void listen<string>("tun-preflight-warning", ({ payload }) => {
        setTunWarning(payload);
      }).then((fn) => {
        if (disposed) fn();
        else unlistenTun = fn;
      });
      void listen<boolean | null>("tray-state-updated", ({ payload }) => {
        void loadAll(payload === true);
      }).then((fn) => {
        if (disposed) fn();
        else unlistenTray = fn;
      });
    }
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      if (unlistenTray) unlistenTray();
      if (unlistenTun) unlistenTun();
    };
  }, [runtimeReady, runtimeMode, authRequired, authenticated, loadAll]);

  // Guard OpenWrt-only tabs if runtimeMode is not openwrt
  useEffect(() => {
    if (runtimeReady && runtimeMode !== "openwrt" && (tab === "devices" || tab === "logs")) {
      setTab("home");
    }
  }, [runtimeReady, runtimeMode, tab]);

  // Periodic background auto-update check (default: every 60 mins; auto-switches node or falls back direct on GitHub rate-limit)
  const hasState = Boolean(state);
  const autoCheckEnabled = state?.config.settings.autoCheckUpdate ?? true;
  const autoCheckIntervalMins = Math.max(
    15,
    Math.min(1440, state?.config.settings.updateCheckIntervalMins ?? 60)
  );
  useEffect(() => {
    if (
      !runtimeReady ||
      !hasState ||
      !autoCheckEnabled ||
      (runtimeMode === "openwrt" && authRequired && !authenticated)
    ) {
      return;
    }
    let cancelled = false;
    const runSilentCheck = async () => {
      if (cancelled || autoUpdateInFlightRef.current) return;
      autoUpdateInFlightRef.current = true;
      try {
        const info = await api.checkAppUpdate();
        if (cancelled) return;
        if (info.switchedNode && info.switchedNode !== "DIRECT") {
          void api.getProxies().then(setProxies).catch(() => {});
        }
        if (info.hasUpdate) {
          setAppUpdate(info);
          const cleanVer = info.latestVersion.replace(/^v/i, "");
          if (lastNotifiedUpdateVerRef.current !== cleanVer) {
            lastNotifiedUpdateVerRef.current = cleanVer;
            notify(`发现 Mio 新版本 v${cleanVer}，点击顶栏「新版本」可查看并更新`);
          }
        }
      } catch {
        // Silent background check never alarms user on transient offline/network errors
      } finally {
        autoUpdateInFlightRef.current = false;
      }
    };

    let initialTimer: number | null = null;
    if (!initialUpdateCheckedRef.current) {
      initialUpdateCheckedRef.current = true;
      initialTimer = window.setTimeout(() => void runSilentCheck(), 4000);
    }
    const intervalId = window.setInterval(
      () => void runSilentCheck(),
      autoCheckIntervalMins * 60_000
    );
    return () => {
      cancelled = true;
      if (initialTimer !== null) window.clearTimeout(initialTimer);
      window.clearInterval(intervalId);
    };
  }, [
    runtimeReady,
    hasState,
    autoCheckEnabled,
    autoCheckIntervalMins,
    runtimeMode,
    authRequired,
    authenticated,
    notify,
  ]);

  useEffect(() => {
    const rawTheme =
      state?.config.settings.theme ??
      (typeof window !== "undefined"
        ? window.localStorage.getItem("mio_last_theme")
        : undefined);
    const theme = normalizeTheme(rawTheme);
    document.documentElement.setAttribute("data-theme", theme);
    document.documentElement.setAttribute(
      "data-theme-mode",
      isDarkTheme(theme) ? "dark" : "light"
    );
    if (state?.config.settings.theme && typeof window !== "undefined") {
      try {
        window.localStorage.setItem("mio_last_theme", theme);
      } catch {
        // ignore storage quota / private mode errors
      }
    }
  }, [state?.config.settings.theme]);

  // 3-OS frameless window actions
  const handleStartDrag = (e: React.MouseEvent) => {
    if (e.button !== 0 || !isTauri()) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button, input, a, [role='button'], [role='switch']")) return;
    if (e.detail === 2) {
      void getCurrentWindow().toggleMaximize();
      return;
    }
    void getCurrentWindow().startDragging();
  };
  const handleMinimize = () => {
    if (isTauri()) {
      void getCurrentWindow().minimize();
    }
  };
  const handleToggleMaximize = () => {
    if (isTauri()) void getCurrentWindow().toggleMaximize();
  };
  const handleCloseWindow = () => {
    if (isTauri()) {
      setWindowVisible(false);
      void getCurrentWindow().hide();
    }
  };

  // Core & proxy actions
  const handleSetMode = async (mode: ProxyMode) => {
    const prevMode = state?.config.settings.mode;
    setState((prev) =>
      prev
        ? {
            ...prev,
            config: {
              ...prev.config,
              settings: { ...prev.config.settings, mode },
            },
          }
        : prev
    );
    let next: AppStateSnapshot;
    try {
      next = await api.setMode(mode);
      setState(next);
    } catch (err) {
      if (!(err instanceof UnauthorizedError) && prevMode) {
        setState((prev) =>
          prev
            ? {
                ...prev,
                config: {
                  ...prev.config,
                  settings: { ...prev.config.settings, mode: prevMode },
                },
              }
            : prev
        );
      }
      notify(String(err), true);
      return;
    }
    if (next.core.running) {
      api.getProxies().then(setProxies).catch(() => {});
    }
  };

  const handleToggleSystemProxy = async (enable: boolean) => {
    try {
      const next = await api.toggleSystemProxy(enable);
      setState(next);
      notify(enable ? "已开启系统代理" : "已关闭系统代理");
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleToggleTun = async (enable: boolean, confirmed = false) => {
    setBusyTun(true);
    try {
      if (enable && !confirmed && state?.core.tunPermission.platform === "windows") {
        const warning = await api.tunPreflight();
        if (warning) {
          setTunWarning(warning);
          return;
        }
      }
      const next = await api.toggleTun(enable);
      setState(next);
      notify(enable ? "TUN 模式已启用" : "TUN 模式已关闭");
    } catch (err) {
      notify(String(err), true);
    } finally {
      setBusyTun(false);
    }
  };

  const handleGrantTun = async () => {
    setBusyTun(true);
    try {
      const next = await api.grantTunPermission();
      setState(next);
      notify("已完成 TUN 一次授权（已配置免重复弹窗规则）");
    } catch (err) {
      notify(String(err), true);
    } finally {
      setBusyTun(false);
    }
  };

  const handleToggleAutostart = async (enable: boolean) => {
    setBusyAutostart(true);
    try {
      const next = await api.toggleAutostart(enable);
      setState(next);
      notify(enable ? "已开启开机自动启动" : "已关闭开机自动启动");
    } catch (err) {
      notify(String(err), true);
    } finally {
      setBusyAutostart(false);
    }
  };

  const handleUpdateSettings = async (
    nextSettings: AppSettings,
    successMessage = "设置已生效"
  ): Promise<boolean> => {
    try {
      const old = stateRef.current?.config.settings;
      const next = await api.updateSettings(nextSettings);
      setState(next);
      if (next.core.running) {
        if (
          old &&
          (old.useClientRules !== nextSettings.useClientRules ||
            old.activeSingleSubId !== nextSettings.activeSingleSubId)
        ) {
          await refreshSubscriptionNodes(true);
        } else {
          setProxies(await api.getProxies());
        }
        setRuleProviders(await api.getRuleProviders().catch(() => []));
      }
      notify(successMessage);
      return true;
    } catch (err) {
      notify(String(err), true);
      return false;
    }
  };

  const handleSelectTheme = (nextTheme: ThemeMode) => {
    if (!state) return;
    const prevTheme = normalizeTheme(state.config.settings.theme);
    if (prevTheme === nextTheme) return;
    const seq = ++themeSeqRef.current;
    // Apply immediately for zero-latency visual feedback, then persist to config
    setState((prev) =>
      prev
        ? {
            ...prev,
            config: {
              ...prev.config,
              settings: { ...prev.config.settings, theme: nextTheme },
            },
          }
        : prev
    );
    void api
      .updateSettings({ ...state.config.settings, theme: nextTheme })
      .then((next) => {
        if (seq === themeSeqRef.current) setState(next);
      })
      .catch((err) => {
        if (!(err instanceof UnauthorizedError) && seq === themeSeqRef.current) {
          setState((prev) =>
            prev
              ? {
                  ...prev,
                  config: {
                    ...prev.config,
                    settings: { ...prev.config.settings, theme: prevTheme },
                  },
                }
              : prev
          );
        }
        notify(String(err), true);
      });
  };

  const handleSelectProxy = async (group: string, name: string) => {
    const prevGroup = proxiesRef.current.groups.find((g) => g.name === group);
    const prevNow = prevGroup?.now ?? null;
    const prevResolved = prevGroup?.resolvedNow ?? null;
    setProxies((prev) => ({
      ...prev,
      groups: prev.groups.map((g) => {
        if (g.name !== group) return g;
        const clicked = g.nodes.find((n) => n.name === name);
        return {
          ...g,
          now: name,
          resolvedNow: clicked?.resolvedNode || name,
        };
      }),
    }));
    try {
      await api.selectProxy(group, name);
      notify(`已切换到 ${name}`);
    } catch (err) {
      if (!(err instanceof UnauthorizedError)) {
        setProxies((prev) => ({
          ...prev,
          groups: prev.groups.map((g) =>
            g.name === group
              ? { ...g, now: prevNow, resolvedNow: prevResolved }
              : g
          ),
        }));
      }
      notify(String(err), true);
      return;
    }
    api.getProxies().then(setProxies).catch(() => {});
  };

  const handleCopyText = async (text: string, label: string): Promise<boolean> => {
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        await navigator.clipboard.writeText(text);
        notify(label);
        return true;
      }
    } catch {
      // Fallback for non-HTTPS LAN origins
    }
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.style.position = "fixed";
      ta.style.top = "-9999px";
      ta.style.left = "-9999px";
      document.body.appendChild(ta);
      ta.focus();
      ta.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(ta);
      if (ok) {
        notify(label);
        return true;
      }
    } catch {
      // ignore
    }
    notify("复制失败，请手动复制或检查浏览器剪贴板权限", true);
    return false;
  };

  const handleSaveDevicePolicy = async (policy: DevicePolicy) => {
    const next = await api.saveDevicePolicy(policy);
    setState(next);
    await refreshLanDevices();
    const label = policy.name || policy.ip;
    notify(
      !policy.action || policy.action === "FOLLOW"
        ? `设备「${label}」已恢复跟随规则`
        : `设备「${label}」策略已更新为 ${policy.action}`
    );
  };

  const handleDeleteDevicePolicy = async (id: string) => {
    const next = await api.deleteDevicePolicy(id);
    setState(next);
    await refreshLanDevices();
    notify("设备策略已删除");
  };

  const resolveDefaultProxyTarget = (): string => {
    if (state?.config.settings.useClientRules) {
      return resolvePrimaryProxyTarget(state.config.proxyGroups);
    }
    return (
      proxies.groups.find(
        (g) => g.name !== "GLOBAL" && g.name !== "DIRECT" && g.name !== "REJECT"
      )?.name || "DIRECT"
    );
  };

  const handleQuickCreateRule = (rawHost: string, currentlyDirect = false) => {
    const host = rawHost.trim().replace(/^\[|\]$/g, "");
    if (!host) return;
    const isIpv4 = /^\d{1,3}(\.\d{1,3}){3}$/.test(host);
    const isIpv6 = !isIpv4 && host.includes(":") && /^[0-9a-fA-F:]+$/.test(host);
    const defaultProxyTarget = resolveDefaultProxyTarget();
    setEditingRule({
      id: "",
      ruleType: isIpv4 ? "IP-CIDR" : isIpv6 ? "IP-CIDR6" : "DOMAIN",
      payload: isIpv4 ? `${host}/32` : isIpv6 ? `${host}/128` : host,
      action: currentlyDirect ? defaultProxyTarget : "DIRECT",
      enabled: true,
      comment: "来自连接监控快速创建",
      noResolve: isIpv4 || isIpv6,
    });
    setRuleModalOpen(true);
  };

  const handleQuickCreateProcessRule = (
    rawProcess: string,
    currentlyDirect = false
  ) => {
    const proc = rawProcess.trim();
    if (!proc) return;
    const defaultProxyTarget = resolveDefaultProxyTarget();
    setEditingRule({
      id: "",
      ruleType: "PROCESS-NAME",
      payload: proc,
      action: currentlyDirect ? defaultProxyTarget : "DIRECT",
      enabled: true,
      comment: `应用 ${proc} 专属分流规则`,
      noResolve: false,
    });
    setRuleModalOpen(true);
  };

  const handleQuickSetDevicePolicy = (sourceIp: string) => {
    const ip = sourceIp.trim();
    if (!ip) return;
    const matched = lanDevices.find((d) => d.ip === ip);
    const existing = state?.config.devicePolicies?.find((p) => p.ip === ip);
    setEditingDevice({
      policy: {
        id: existing?.id || matched?.policyId || "",
        ip,
        mac: existing?.mac || matched?.mac || "",
        name: existing?.name || matched?.remark || "",
        action: existing?.enabled ? existing.action : matched?.action || "DIRECT",
        enabled: true,
      },
      ipReadOnly: true,
      hostnameHint: matched?.hostname || undefined,
    });
    setDeviceModalOpen(true);
  };

  const handleReorderGroups = async (ids: string[]) => {
    try {
      const next = await api.reorderProxyGroups(ids);
      setState(next);
      if (next.core.running) setProxies(await api.getProxies());
      notify("代理分组顺序已更新");
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleReorderSingleGroups = async (subId: string, names: string[]) => {
    try {
      const next = await api.reorderSingleSubGroups(subId, names);
      setState(next);
      if (next.core.running) setProxies(await api.getProxies());
      notify("代理分组顺序已更新");
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleApplyBuiltinRuleset = async () => {
    try {
      const next = await api.applyBuiltinRuleset();
      setState(next);
      if (next.core.running) {
        setProxies(await api.getProxies());
        setRuleProviders(await api.getRuleProviders().catch(() => []));
      }
      notify("已应用客户端内置多合一策略组与 MetaCubeX 分流规则");
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleUpdateRuleProvider = async (name: string): Promise<boolean> => {
    setUpdatingProvider(name);
    try {
      const next = await api.updateRuleProvider(name);
      setRuleProviders(next);
      notify(`规则集 ${name} 更新成功`);
      return true;
    } catch (err) {
      notify(String(err), true);
      return false;
    } finally {
      setUpdatingProvider(null);
    }
  };

  // Subscription actions
  function showSubscriptionResult(next?: AppStateSnapshot, batch = false) {
    if (!next) return;
    const changed = next.config.subscriptions.filter(s => {
      const revision = next.config.subscriptionChanges?.[s.id]?.revision;
      return revision && revision !== state?.config.subscriptionChanges?.[s.id]?.revision;
    }).map(s => s.id);
    setUpdatedIds(changed);
    const settings = next.config.settings;
    const subs = next.config.subscriptions;
    const single = subs.find(s => s.id === settings.activeSingleSubId) ?? subs.find(s => s.enabled) ?? subs[0];
    setFailedIds(batch ? subs.filter(s => s.kind === "http" && (settings.useClientRules ? s.enabled : s === single)
      && !changed.includes(s.id)).map(s => s.id) : []);
  }

  const handleImportUrl = async (
    url: string,
    updateProxy?: string | null
  ): Promise<boolean> => {
    const cleanProxy = updateProxy?.trim()
      ? updateProxy.trim().toUpperCase() === "DIRECT"
        ? "DIRECT"
        : updateProxy.trim()
      : null;
    try {
      const next = await api.importUrlSubscription(url, undefined, cleanProxy);
      showSubscriptionResult(next);
      setState(next);
      await refreshSubscriptionNodes(next.core.running);
      const proxyLabel = cleanProxy === "DIRECT" ? "仅直连（DIRECT）" : cleanProxy;
      const suffix = next.core.running ? "并重载内核" : "";
      notify(
        proxyLabel
          ? `已通过「${proxyLabel}」导入订阅${suffix}`
          : `已导入订阅${suffix}`
      );
      return true;
    } catch (err) {
      notify(String(err), true);
      return false;
    }
  };

  const handleSetSubUpdateProxy = async (
    id: string,
    updateProxy: string | null
  ) => {
    try {
      const next = await api.setSubscriptionUpdateProxy(id, updateProxy);
      setState(next);
      const label = !updateProxy
        ? "自动（直连优先）"
        : updateProxy === "DIRECT"
          ? "仅直连（DIRECT）"
          : updateProxy;
      notify(`已将订阅更新通道设为「${label}」`);
    } catch (err) {
      notify(String(err), true);
    }
  };

  const handleRefreshAllSubs = async () => {
    setRefreshingSubs(true);
    try {
      const count = await api.refreshProviders();
      showSubscriptionResult(await loadAll(count > 0), true);
      if (count > 0) {
        notify(`已刷新 ${count} 个订阅节点池`);
      } else {
        notify("未能刷新任何订阅，已保留原缓存，请查看更新结果", true);
      }
    } catch (err) {
      notify(String(err), true);
    } finally {
      setRefreshingSubs(false);
    }
  };

  const handleRefreshOneSub = async (id: string) => {
    setRefreshingSubId(id);
    try {
      const next = await api.refreshSubscription(id);
      showSubscriptionResult(next);
      setState(next);
      await refreshSubscriptionNodes(next.core.running);
      notify("订阅已更新并重载节点");
    } catch (err) {
      notify(String(err), true);
    } finally {
      setRefreshingSubId(null);
    }
  };

  const handleOpenEditYaml = async (sub: Subscription) => {
    try {
      const payload = await api.getSubscriptionYaml(sub.id);
      setYamlPayload(payload);
      setYamlModalOpen(true);
    } catch (err) {
      notify(String(err), true);
    }
  };

  // Updater actions
  const handleCheckAppUpdate = async (openModal = true) => {
    if (autoUpdateInFlightRef.current) {
      if (openModal) setUpdateModalOpen(true);
      return;
    }
    autoUpdateInFlightRef.current = true;
    setCheckingAppUpdate(true);
    setAppUpdateError(null);
    setInstallAppError(null);
    if (openModal) setUpdateModalOpen(true);
    try {
      const info = await api.checkAppUpdate();
      setAppUpdate(info);
      setDownloadedAppFile(null);
      if (info.hasUpdate) {
        lastNotifiedUpdateVerRef.current = info.latestVersion.replace(/^v/i, "");
      }
      if (info.switchedNode && info.switchedNode !== "DIRECT") {
        void api.getProxies().then(setProxies).catch(() => {});
      }
      notify(info.message);
    } catch (err) {
      const msg = String(err);
      setAppUpdateError(msg);
      notify(msg, true);
    } finally {
      setCheckingAppUpdate(false);
      autoUpdateInFlightRef.current = false;
    }
  };

  const handleInstallDownloadedUpdate = async (filePath: string) => {
    setInstallingAppUpdate(true);
    setInstallAppError(null);
    let keepLocked = false;
    try {
      const msg = await api.installAppUpdate(filePath);
      notify(msg);
      if (msg.includes("自动重启") || msg.includes("即将退出")) {
        keepLocked = true;
      }
    } catch (err) {
      const msg = String(err);
      setInstallAppError(msg);
      notify(msg, true);
    } finally {
      if (!keepLocked) {
        setInstallingAppUpdate(false);
      }
    }
  };

  const handleDownloadAndInstallUpdate = async (
    downloadUrl: string,
    assetName: string
  ) => {
    setDownloadingAppUpdate(true);
    setInstallAppError(null);
    let res: DownloadedUpdateResult;
    try {
      res = await api.downloadAppUpdate(downloadUrl, assetName);
      setDownloadedAppFile(res);
    } catch (err) {
      const msg = String(err);
      setInstallAppError(msg);
      notify(msg, true);
      setDownloadingAppUpdate(false);
      return;
    }
    setDownloadingAppUpdate(false);
    await handleInstallDownloadedUpdate(res.filePath);
  };

  const handleCheckCoreUpdate = async () => {
    setCheckingCoreUpdate(true);
    try {
      const info = await api.checkCoreUpdate();
      setCoreUpdate(info);
      if (info.switchedNode && info.switchedNode !== "DIRECT") {
        void api.getProxies().then(setProxies).catch(() => {});
      }
      notify(info.message);
    } catch (err) {
      notify(String(err), true);
    } finally {
      setCheckingCoreUpdate(false);
    }
  };

  const handleUpgradeCore = async () => {
    setUpgradingCore(true);
    try {
      const res = await api.upgradeMihomoCore();
      setState(res.snapshot);
      if (res.snapshot.core.running) setProxies(await api.getProxies());
      setCoreUpdate((prev) =>
        prev
          ? {
              ...prev,
              currentVersion: res.newVersion,
              latestVersion: res.newVersion,
              hasUpdate: false,
              message: `当前 Mihomo 内核 ${res.newVersion} 已是最新版本`,
            }
          : null
      );
      if (res.tunNeedsRegrant) {
        notify(
          `内核已升级至 ${res.newVersion}，新内核开启 TUN 需点击「一次授权」重新赋权`
        );
      } else {
        notify(`Mihomo 内核已升级至 ${res.newVersion} 并重启生效`);
      }
    } catch (err) {
      notify(String(err), true);
    } finally {
      setUpgradingCore(false);
    }
  };

  const handleOpenWrtLogin = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!loginPassword.trim()) {
      setLoginError("请输入管理密码");
      return;
    }
    setLoggingIn(true);
    setLoginError(null);
    try {
      await openwrtLogin(loginPassword);
      setLoginPassword("");
      setAuthenticated(true);
    } catch (err) {
      setLoginError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoggingIn(false);
    }
  };

  const handleOpenWrtLogout = async () => {
    await openwrtLogout();
    resetSessionUiState();
    setState(null);
    setAuthenticated(false);
  };

  const deviceNameByIp = useMemo(
    () =>
      Object.fromEntries(
        lanDevices
          .filter((d) => d.remark || d.hostname)
          .map((d) => [d.ip, d.remark || d.hostname])
      ),
    [lanDevices]
  );

  const deviceGroupNames = useMemo(() => {
    if (!state) return [] as string[];
    return state.config.settings.useClientRules
      ? state.config.proxyGroups.map((g) => g.name)
      : proxies.groups.map((g) => g.name);
  }, [state, proxies.groups]);

  const extraRuleTargetNames = useMemo(() => {
    if (!state || state.config.settings.useClientRules) return undefined;
    return proxies.groups.map((g) => g.name);
  }, [state, proxies.groups]);

  const allProxyGroupNames = useMemo(() => {
    const names = new Set<string>();
    for (const g of proxies.groups) names.add(g.name);
    for (const g of state?.config.proxyGroups ?? []) names.add(g.name);
    return names;
  }, [proxies.groups, state]);

  // Complete deduplicated physical node pool for GroupModal explicit node picker
  const allAvailableNodes = useMemo(() => {
    if (proxies.allNodes && proxies.allNodes.length > 0) {
      return proxies.allNodes;
    }
    const seen = new Set<string>();
    const out = [];
    for (const g of proxies.groups) {
      for (const n of g.nodes) {
        if (!isPhysicalNode(n) || seen.has(n.name)) continue;
        seen.add(n.name);
        out.push(n);
      }
    }
    return out;
  }, [proxies.allNodes, proxies.groups]);

  if (runtimeReady && runtimeMode === "openwrt" && authRequired && !authenticated) {
    return (
      <div className="openwrt-login-shell">
        <form
          className="card openwrt-login-card"
          onSubmit={(e) => void handleOpenWrtLogin(e)}
        >
          <div className="openwrt-login-head">
            <div className="openwrt-login-logo">
              <img src={mioLogo} alt="Mio" />
            </div>
            <h1 style={{ margin: 0, fontSize: 20, fontWeight: 700, color: "var(--text)" }}>
              Mio · OpenWrt
            </h1>
            <p style={{ margin: 0, fontSize: 12.5, color: "var(--text-sub)" }}>
              请输入路由器管理密码以访问代理控制面板
            </p>
          </div>
          {loginError && (
            <div className="form-error-banner" role="alert">
              {loginError}
            </div>
          )}
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <label className="field-label" htmlFor="owrt-pass-input">
              访问密码
            </label>
            <input
              id="owrt-pass-input"
              type="password"
              autoFocus
              className="input"
              placeholder="输入管理密码..."
              value={loginPassword}
              onChange={(e) => setLoginPassword(e.target.value)}
            />
          </div>
          <button
            type="submit"
            className="btn btn-primary"
            disabled={loggingIn}
            style={{ width: "100%", justifyContent: "center" }}
          >
            {loggingIn ? (
              <>
                <Loader2 size={15} className="is-spinning" />
                <span>验证中...</span>
              </>
            ) : (
              <>
                <Lock size={15} />
                <span>登录管理面板</span>
              </>
            )}
          </button>
        </form>
      </div>
    );
  }

  if (!runtimeReady || !state) {
    return (
      <div
        style={{
          height: "100vh",
          display: "grid",
          placeItems: "center",
          padding: 24,
          backgroundColor: "var(--bg)",
          backgroundImage: "var(--app-wallpaper)",
          backgroundSize: "cover",
          backgroundPosition: "center",
          color: "var(--text-sub)",
          fontSize: 13,
        }}
      >
        {bootError ? (
          <div
            className="card"
            style={{
              padding: "20px 24px",
              maxWidth: 400,
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 12,
              textAlign: "center",
            }}
          >
            <div style={{ fontWeight: 600, color: "var(--error-fg)" }}>连接服务失败</div>
            <div style={{ fontSize: 12.5, color: "var(--text-sub)", wordBreak: "break-word" }}>
              {bootError}
            </div>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => {
                setBootError(null);
                void loadAll();
              }}
            >
              重新连接
            </button>
          </div>
        ) : (
          "正在启动 Mio..."
        )}
      </div>
    );
  }

  const { settings, subscriptions, proxyGroups, rules } = state.config;
  const platform = detectPlatform(state.core.tunPermission.platform);

  const requestRestartCoreDialog = () =>
    setDangerDialog({
      title: "确认重启 Mihomo 内核？",
      description: `执行后将重启本地 Mihomo 内核进程，并短暂中断当前 ${connections.connections.length} 条活跃连接。`,
      hint: "提示：客户端会在 1-2 秒内自动恢复连接，不影响已保存的订阅与规则。",
      icon: <RefreshCw size={19} />,
      confirmLabel: "确认重启",
      onConfirm: async () => {
        const next = await api.restartCore();
        setState(next);
        if (next.core.running) setProxies(await api.getProxies());
        notify("Mihomo 内核已重启");
      },
    });

  return (
    <div className={`app-shell ${isLuciEmbed ? "luci-embed" : ""}`}>
      {!isLuciEmbed && (
        <Sidebar
          activeTab={tab}
          onSelectTab={navigateTab}
          activeConnCount={connections.connections.length}
          hasAppUpdate={Boolean(appUpdate?.hasUpdate)}
          latestAppVersion={appUpdate?.hasUpdate ? appUpdate.latestVersion : null}
          onOpenUpdateModal={() => setUpdateModalOpen(true)}
          running={state.core.running}
          hasBinary={Boolean(state.core.binaryPath)}
          lastError={state.core.lastError}
          appVersion={state.core.appVersion}
          version={state.core.version}
          memoryBytes={connections.memory}
          startedAt={state.core.startedAt}
          windowVisible={windowVisible}
          platform={platform}
          runtimeMode={runtimeMode}
          onMinimize={handleMinimize}
          onToggleMaximize={handleToggleMaximize}
          onClose={handleCloseWindow}
          onStartDrag={handleStartDrag}
        />
      )}

      <div className="main-col">
        <Titlebar
          activeTab={tab}
          onSelectTab={navigateTab}
          activeConnCount={connections.connections.length}
          running={state.core.running}
          hasBinary={Boolean(state.core.binaryPath)}
          lastError={state.core.lastError}
          version={state.core.version}
          memoryBytes={connections.memory}
          searchQuery={searchQuery}
          onSearchChange={setSearchQuery}
          appUpdate={appUpdate}
          onOpenUpdateModal={() => setUpdateModalOpen(true)}
          theme={normalizeTheme(settings.theme)}
          onSelectTheme={handleSelectTheme}
          platform={platform}
          runtimeMode={runtimeMode}
          isLuciEmbed={isLuciEmbed}
          authRequired={authRequired}
          onLogout={() => void handleOpenWrtLogout()}
          onMinimize={handleMinimize}
          onToggleMaximize={handleToggleMaximize}
          onClose={handleCloseWindow}
          onStartDrag={handleStartDrag}
        />

        <main className="workspace">
          {state.core.portConflict && (
            <div
              className="alert-warning-callout"
              role="alert"
              style={{
                marginTop: 0,
                marginBottom: 12,
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                flexWrap: "wrap",
              }}
            >
              <div style={{ display: "flex", alignItems: "flex-start", gap: 9, minWidth: 0, flex: 1 }}>
                <AlertCircle size={16} style={{ display: "block", flexShrink: 0, marginTop: 2, color: "var(--warning-fg)" }} />
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontWeight: 600, fontSize: 13, marginBottom: 2 }}>
                    代理端口冲突告警（期望{" "}
                    <span className="mono">{state.core.portConflict.expectedPort}</span> / 实际{" "}
                    <span className="mono">{state.core.portConflict.actualPort}</span>）
                  </div>
                  <div style={{ fontSize: 12, lineHeight: 1.5, overflowWrap: "anywhere" }}>
                    {state.core.portConflict.message}
                  </div>
                </div>
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => navigateTab("settings", "proxy")}
                >
                  前往更换端口
                </button>
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={restartingCore}
                  onClick={() => {
                    if (restartingCore) return;
                    setRestartingCore(true);
                    void api
                      .restartCore()
                      .then(async (next) => {
                        setState(next);
                        if (next.core.running) {
                          setProxies(await api.getProxies().catch(() => EMPTY_PROXIES));
                        }
                        if (next.core.portConflict) {
                          notify(next.core.portConflict.message, true);
                        } else {
                          notify("内核已重启，代理端口校验正常");
                        }
                      })
                      .catch((err) => notify(String(err), true))
                      .finally(() => setRestartingCore(false));
                  }}
                >
                  {restartingCore ? <Loader2 size={12} className="is-spinning" /> : <RotateCcw size={12} />}
                  <span>{restartingCore ? "重启中…" : "重试重启"}</span>
                </button>
              </div>
            </div>
          )}
          <ChunkErrorBoundary>
          <Suspense
            fallback={
              <section
                className="card"
                style={{
                  padding: 48,
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 8,
                  color: "var(--text-sub)",
                }}
              >
                <Loader2 size={16} className="is-spinning" />
                <span>正在加载页面…</span>
              </section>
            }
          >
          {tab === "home" && (
            <HomeView
              systemProcesses={systemProcesses}
              onCopyText={handleCopyText}
              onOpenStats={() => { navigateTab("connections"); setShowStats(true); }}
              onProbeNode={setProbeNodeName}
              settings={settings}
              core={state.core}
              proxies={proxies}
              connections={connections}
              subscriptions={subscriptions}
              rules={rules}
              traffic={traffic}
              downHistory={downHistory}
              upHistory={upHistory}
              searchQuery={searchQuery}
              busyTun={busyTun}
              runtimeMode={runtimeMode}
              windowVisible={windowVisible}
              deviceNameByIp={deviceNameByIp}
              upgradingCore={upgradingCore}
              testingNodes={testingNodes}
              groupTestProgress={groupTestProgress}
              onSetMode={(m) => void handleSetMode(m)}
              onToggleSystemProxy={(e) => void handleToggleSystemProxy(e)}
              onToggleTun={(e) => void handleToggleTun(e)}
              onSelectProxy={(g, n) => void handleSelectProxy(g, n)}
              onTestSingle={(n) => void handleTestSingle(n)}
              onTestGroup={(g, names) => void handleTestGroup(g, names)}
              onOpenLogs={() =>
                runtimeMode === "openwrt"
                  ? navigateTab("logs")
                  : setLogsModalOpen(true)
              }
              onRequestRestartCore={requestRestartCoreDialog}
              onBootstrapCore={() => void handleUpgradeCore()}
              onCopyProxyCmd={() => {
                const port = settings.mixedPort;
                const host =
                  runtimeMode === "openwrt" && typeof window !== "undefined"
                    ? window.location.hostname || "127.0.0.1"
                    : "127.0.0.1";
                const cmd =
                  platform === "windows"
                    ? `$env:HTTP_PROXY="http://${host}:${port}"; $env:HTTPS_PROXY="http://${host}:${port}"`
                    : `export http_proxy=http://${host}:${port} https_proxy=http://${host}:${port} all_proxy=socks5://${host}:${port}`;
                return handleCopyText(cmd, "已复制终端代理环境变量命令");
              }}
              onToast={(msg) => notify(msg)}
              onNotifyError={(msg) => notify(msg, true)}
              onGoTab={navigateTab}
            />
          )}

          {tab === "proxies" && (
            <ProxiesView
              onCopyText={handleCopyText}
              proxies={proxies}
              urlTestInterval={settings.urlTestInterval ?? 3600}
              subscriptions={subscriptions}
              customGroups={proxyGroups}
              rules={rules}
              useClientRules={settings.useClientRules}
              activeSingleSubId={settings.activeSingleSubId}
              running={state.core.running}
              windowVisible={windowVisible}
              runtimeMode={runtimeMode}
              connections={connections}
              traffic={traffic}
              onGlobeActiveChange={setGlobeActive}
              searchQuery={searchQuery}
              testingNodes={testingNodes}
              groupTestProgress={groupTestProgress}
              healthTestProgress={healthTestProgress}
              onSelectProxy={(g, n) => void handleSelectProxy(g, n)}
              onTestGroup={(g, names) => void handleTestGroup(g, names)}
              onTestSingle={(n) => void handleTestSingle(n)}
              onTestAllHealth={(names) => void handleTestAllHealth(names)}
              onCreateGroup={() => {
                setEditingGroup(null);
                setGroupModalOpen(true);
              }}
              onEditGroup={(g) => {
                setEditingGroup(g);
                setGroupModalOpen(true);
              }}
              onReorderGroups={(ids) => void handleReorderGroups(ids)}
              onReorderSingleGroups={(sid, names) =>
                void handleReorderSingleGroups(sid, names)
              }
              onGoSubscriptions={() => navigateTab("subscriptions")}
              onProbeNode={(n) => setProbeNodeName(n)}
              keepingFilteredNodes={keepingFilteredNodes}
              onKeepFilteredNode={async (nodeName) => {
                const keyword = splitNodePrefix(nodeName).label.trim() || nodeName.trim();
                const latestSettings = stateRef.current?.config.settings;
                if (!latestSettings || !keyword) return;
                const current = latestSettings.keepNodeKeywords ?? [];
                if (current.some((k) => k.toLowerCase() === keyword.toLowerCase())) return;
                setKeepingFilteredNodes((prev) => {
                  const next = new Set(prev);
                  next.add(nodeName);
                  return next;
                });
                try {
                  await handleUpdateSettings(
                    {
                      ...latestSettings,
                      keepNodeKeywords: [...current, keyword],
                    },
                    `已保留节点「${keyword}」并重载配置`
                  );
                } finally {
                  setKeepingFilteredNodes((prev) => {
                    const next = new Set(prev);
                    next.delete(nodeName);
                    return next;
                  });
                }
              }}
            />
          )}

          {tab === "subscriptions" && (
            <SubscriptionsView
              changes={state.config.subscriptionChanges}
              subscriptions={subscriptions}
              testingNodes={testingNodes}
              healthTestProgress={healthTestProgress}
              onTestSingle={(name) => void handleTestSingle(name)}
              customNodes={state.config.customNodes ?? []}
              proxies={proxies}
              providerCounts={proxies.providers}
              subscriptionInfos={proxies.subscriptionInfos}
              useClientRules={settings.useClientRules}
              activeSingleSubId={settings.activeSingleSubId}
              running={state.core.running}
              searchQuery={searchQuery}
              refreshing={refreshingSubs}
              refreshingSubId={refreshingSubId}
              onImportUrl={handleImportUrl}
              onOpenLocalImport={() => setImportLocalOpen(true)}
              onRefreshAll={() => void handleRefreshAllSubs()}
              onRefreshOne={(id) => void handleRefreshOneSub(id)}
              onSetUpdateProxy={(id, up) => void handleSetSubUpdateProxy(id, up)}
              onToggleMultiSub={(id, en) =>
                void api
                  .toggleSubscription(id, en)
                  .then(async (next) => {
                    setState(next);
                    await refreshSubscriptionNodes(next.core.running, en);
                    notify(en ? "已启用订阅" : "已停用订阅");
                  })
                  .catch((err) => notify(String(err), true))
              }
              onActivateSingleSub={(id) =>
                void api
                  .activateSingleSubscription(id)
                  .then(async (next) => {
                    setState(next);
                    await refreshSubscriptionNodes(next.core.running);
                    notify("已切换当前激活订阅");
                  })
                  .catch((err) => notify(String(err), true))
              }
              onEditYaml={(sub) => void handleOpenEditYaml(sub)}
              onRequestDelete={(sub) =>
                setDeleteDialog({
                  name: sub.name,
                  onConfirm: async () => {
                    const next = await api.deleteSubscription(sub.id);
                    setState(next);
                    await refreshSubscriptionNodes(
                      next.core.running,
                      !next.config.settings.useClientRules && next.config.subscriptions.length > 0
                    );
                    notify(`已删除订阅 ${sub.name}`);
                  },
                })
              }
              onCopyUrl={(u, name) => {
                void handleCopyText(u, `已复制「${name}」订阅链接`);
              }}
              onOpenAddCustomNode={(preset) =>
                setCustomNodeModal({ editing: null, preset: preset ?? null })
              }
              onEditCustomNode={(node) =>
                setCustomNodeModal({ editing: node, preset: null })
              }
              onToggleCustomNode={(id, en) =>
                void api
                  .toggleCustomNode(id, en)
                  .then(async (next) => {
                    setState(next);
                    await refreshSubscriptionNodes(next.core.running, en);
                    notify(en ? "已启用节点并重载内核" : "已停用节点");
                  })
                  .catch((err) => notify(String(err), true))
              }
              onDeleteCustomNode={(node) =>
                setDeleteDialog({
                  name: node.name,
                  impact: "删除后该自建 / 链式节点将从策略分组中移除，不可恢复。",
                  onConfirm: async () => {
                    const next = await api.deleteCustomNode(node.id);
                    setState(next);
                    await refreshSubscriptionNodes(next.core.running, false);
                    notify(`已删除节点 ${node.name}`);
                  },
                })
              }
              onProbeNode={(n) => setProbeNodeName(n)}
            />
          )}

          {tab === "connections" && (
            <ConnectionsView
              initialStats={showStats}
              runtimeMode={runtimeMode}
              windowVisible={windowVisible}
              onToast={notify}
              coreRunning={state.core.running}
              systemProxyEnabled={settings.systemProxy}
              tunEnabled={settings.enableTun}
              mixedPort={settings.mixedPort}
              snapshot={connections}
              closedConnections={closedHistory}
              systemProcesses={systemProcesses}
              traffic={traffic}
              paused={connPaused}
              searchQuery={searchQuery}
              deviceNameByIp={deviceNameByIp}
              proxyGroupNames={allProxyGroupNames}
              onGoHome={() => navigateTab("home")}
              onTogglePause={() => setConnPaused((v) => !v)}
              onCloseOne={(id) =>
                void api
                  .closeConnection(id)
                  .then(async () => {
                    const seq = nextConnSeq();
                    const snap = await api.getConnections();
                    mergeConnections(snap, seq);
                  })
                  .catch((err) => notify(String(err), true))
              }
              onCloseMany={(ids, label) =>
                void Promise.allSettled(ids.map((id) => api.closeConnection(id)))
                  .then(async (results) => {
                    const fulfilled = results.filter((r) => r.status === "fulfilled").length;
                    const rejected = results.length - fulfilled;
                    const seq = nextConnSeq();
                    try {
                      const snap = await api.getConnections();
                      mergeConnections(snap, seq);
                    } catch {
                      // ignore refresh error after close attempt
                    }
                    if (fulfilled === 0) {
                      notify(`断开「${label}」连接失败，请重试`, true);
                    } else if (rejected > 0) {
                      notify(
                        `已断开「${label}」的 ${fulfilled} 条连接，另有 ${rejected} 条断开失败`,
                        true
                      );
                    } else {
                      notify(`已断开「${label}」的 ${fulfilled} 条连接`);
                    }
                  })
                  .catch((err) => notify(String(err), true))
              }
              onQuickCreateRule={handleQuickCreateRule}
              onQuickCreateProcessRule={handleQuickCreateProcessRule}
              onQuickSetDevicePolicy={handleQuickSetDevicePolicy}
              onProbeNode={(n) => setProbeNodeName(n)}
              onRequestCloseAll={() =>
                setDangerDialog({
                  title: "确认断开全部活跃连接？",
                  description: `即将中断当前 ${connections.connections.length} 条活跃连接，正在进行中的下载或长连接将短暂重连。`,
                  hint: "提示：不会影响已保存的订阅、代理分组与自定义规则。",
                  icon: <X size={19} />,
                  confirmLabel: "确认断开",
                  onConfirm: async () => {
                    await api.closeAllConnections();
                    const seq = nextConnSeq();
                    mergeConnections(await api.getConnections(), seq);
                    notify("已断开全部活跃连接");
                  },
                })
              }
            />
          )}

          {tab === "devices" && runtimeMode === "openwrt" && (
            <DevicesView
              devices={lanDevices}
              loading={loadingDevices}
              groupNames={deviceGroupNames}
              searchQuery={searchQuery}
              onRefresh={() => void refreshLanDevices()}
              onSavePolicy={handleSaveDevicePolicy}
              onDeletePolicy={handleDeleteDevicePolicy}
              onNotifyError={(msg) => notify(msg, true)}
              onOpenAddManual={() => {
                setEditingDevice({
                  policy: {
                    id: "",
                    ip: "",
                    mac: "",
                    name: "",
                    action: "DIRECT",
                    enabled: true,
                  },
                  ipReadOnly: false,
                });
                setDeviceModalOpen(true);
              }}
              onOpenEditDevice={(dev) => {
                setEditingDevice({
                  policy: {
                    id: dev.policyId || "",
                    ip: dev.ip,
                    mac: dev.mac,
                    name: dev.remark,
                    action: dev.enabled ? dev.action : "FOLLOW",
                    enabled: dev.enabled,
                  },
                  ipReadOnly: !dev.manual,
                  hostnameHint: dev.hostname || undefined,
                });
                setDeviceModalOpen(true);
              }}
            />
          )}

          {tab === "rules" && (
            <RulesView
              runtimeMode={runtimeMode}
              useClientRules={settings.useClientRules}
              subscriptions={subscriptions}
              activeSingleSubId={settings.activeSingleSubId}
              proxyGroups={proxyGroups}
              proxyGroupNames={allProxyGroupNames}
              rules={rules}
              devicePolicies={state.config.devicePolicies ?? []}
              ruleProviders={ruleProviders}
              updatingProvider={updatingProvider}
              searchQuery={searchQuery}
              onGoSettings={() => navigateTab("settings")}
              onGoDevices={() => navigateTab("devices")}
              onApplyBuiltinRuleset={() =>
                setDangerDialog({
                  title: "恢复推荐内置代理分组与规则？",
                  description:
                    "执行后将重置为客户端内置的 11 个策略分组与 MetaCubeX 规则集（保留你手动添加的非内置自定义规则）。",
                  hint: "注意：你此前自定义新增或修改过的代理分组将被重置为默认配置。",
                  icon: <RotateCcw size={19} />,
                  confirmLabel: "确认恢复",
                  onConfirm: async () => {
                    await handleApplyBuiltinRuleset();
                  },
                })
              }
              onUpdateRuleProvider={(name) => void handleUpdateRuleProvider(name)}
              onInspectRuleset={(name, currentAction, initialQuery) =>
                setViewingRuleset({ name, currentAction, initialQuery })
              }
              onMigrateRulesetEntry={(draft) => {
                setEditingRule(draft);
                setRuleModalOpen(true);
              }}
              onCreateRule={() => {
                setEditingRule(null);
                setRuleModalOpen(true);
              }}
              onEditRule={(r) => {
                setEditingRule(r);
                setRuleModalOpen(true);
              }}
              onDeleteRule={(r) =>
                setDeleteDialog({
                  name: `${r.ruleType}, ${r.payload}`,
                  impact: "删除后该条自定义分流规则立即失效，不可恢复。",
                  onConfirm: async () => {
                    const next = await api.deleteRule(r.id);
                    setState(next);
                    notify("分流规则已删除");
                  },
                })
              }
              onProbeNode={state.core.running ? (n) => setProbeNodeName(n) : undefined}
              onToggleRule={(id, en) =>
                void api
                  .toggleRule(id, en)
                  .then((next) => {
                    setState(next);
                    notify(en ? "规则已启用" : "规则已停用");
                  })
                  .catch((err) => notify(String(err), true))
              }
            />
          )}

          {tab === "logs" && runtimeMode === "openwrt" && (
            <LogsView
              core={state.core}
              settings={settings}
              searchQuery={searchQuery}
              windowVisible={windowVisible}
              onChangeLogLevel={async (logLevel) => {
                await handleUpdateSettings({ ...settings, logLevel });
              }}
              onCopyText={(text, label) => handleCopyText(text, label)}
              onToast={(type, text) => notify(text, type === "err")}
            />
          )}

          {tab === "settings" && (
            <SettingsView
              initialTab={settingsInitialTab}
              settings={settings}
              webdav={state.config.webdav}
              globalOverride={state.config.globalOverride}
              core={state.core}
              runtimeMode={runtimeMode}
              busyTun={busyTun}
              busyAutostart={busyAutostart}
              appUpdate={appUpdate}
              coreUpdate={coreUpdate}
              checkingAppUpdate={checkingAppUpdate}
              checkingCoreUpdate={checkingCoreUpdate}
              upgradingCore={upgradingCore}
              onUpdateSettings={(next) => handleUpdateSettings(next)}
              onApplySnapshot={(next) => {
                setState(next);
                if (next.core.running) {
                  const changed = JSON.stringify(next.config.subscriptions) !== JSON.stringify(state.config.subscriptions)
                    || JSON.stringify(next.config.customNodes) !== JSON.stringify(state.config.customNodes)
                    || next.config.subscriptions.some(s => next.config.subscriptionChanges?.[s.id]?.revision !== state.config.subscriptionChanges?.[s.id]?.revision);
                  if (changed) void refreshSubscriptionNodes(true);
                  else void api.getProxies().then(setProxies).catch(() => {});
                }
              }}
              onToast={(msg, isErr) => notify(msg, Boolean(isErr))}
              onSelectTheme={handleSelectTheme}
              onNotifyError={(msg) => notify(msg, true)}
              onCopyText={(text, label) => void handleCopyText(text, label)}
              onToggleTun={(en) => void handleToggleTun(en)}
              onToggleAutostart={(en) => void handleToggleAutostart(en)}
              onGrantTun={() => void handleGrantTun()}
              onCheckAppUpdate={() => void handleCheckAppUpdate(true)}
              onOpenUpdateModal={() => setUpdateModalOpen(true)}
              onCheckCoreUpdate={() => void handleCheckCoreUpdate()}
              onUpgradeCore={() => void handleUpgradeCore()}
              onOpenLogs={() =>
                runtimeMode === "openwrt"
                  ? navigateTab("logs")
                  : setLogsModalOpen(true)
              }
              onOpenConfigDir={() =>
                void api
                  .openConfigDir()
                  .then(() => notify("已打开配置目录"))
                  .catch((err) => notify(String(err), true))
              }
              onInspectGeneratedYaml={() =>
                void api
                  .getGeneratedYaml()
                  .then(setGenYamlPreview)
                  .catch((err) => notify(String(err), true))
              }
              onRequestRestartCore={requestRestartCoreDialog}
              onRequestClearCache={() =>
                setDangerDialog({
                  title: "确认清除缓存并重置连接？",
                  description: `执行后将清空本地 Fake-IP 映射与规则集缓存，并中断当前 ${connections.connections.length} 条活跃连接。`,
                  hint: "提示：客户端会在 1-2 秒内自动重建内核会话，不影响已保存的订阅与自定义规则。",
                  confirmLabel: "确认执行",
                  onConfirm: async () => {
                    const next = await api.clearCache();
                    setState(next);
                    if (next.core.running) setProxies(await api.getProxies());
                    notify("缓存已清理并重建内核会话");
                  },
                })
              }
            />
          )}
          </Suspense>
          </ChunkErrorBoundary>
        </main>
      </div>

      {/* Modals (each lazy modal uses its own Suspense so stacked modals never hide each other) */}
      <ChunkErrorBoundary compact>
      {updateModalOpen && (
      <Suspense fallback={null}>
      <UpdateModal
        open={updateModalOpen}
        runtimeMode={runtimeMode}
        info={appUpdate}
        checkError={appUpdateError}
        installError={installAppError}
        checking={checkingAppUpdate}
        downloading={downloadingAppUpdate}
        installing={installingAppUpdate}
        downloaded={downloadedAppFile}
        onClose={() => setUpdateModalOpen(false)}
        onRecheck={() => void handleCheckAppUpdate(true)}
        onDownloadAndInstall={(u, n) => void handleDownloadAndInstallUpdate(u, n)}
        onInstallDownloaded={(fp) => void handleInstallDownloadedUpdate(fp)}
        onOpenWrtUpgrade={
          runtimeMode === "openwrt"
            ? (targetVersion, downloadUrl) => {
                setInstallingAppUpdate(true);
                setInstallAppError(null);
                setOpenWrtUpgradeMsg(null);
                void api
                  .installOpenWrtAppUpdate(targetVersion, downloadUrl)
                  .then((res) => {
                    setOpenWrtUpgradeMsg(res.message);
                    notify(res.message);
                    if (upgradePollRef.current !== null) {
                      window.clearInterval(upgradePollRef.current);
                      upgradePollRef.current = null;
                    }
                    const cleanTarget = targetVersion.trim().replace(/^v/i, "");
                    let tries = 0;
                    let sawDisconnect = false;
                    upgradePollRef.current = window.setInterval(() => {
                      tries += 1;
                      if (tries > 20) {
                        if (upgradePollRef.current !== null) {
                          window.clearInterval(upgradePollRef.current);
                          upgradePollRef.current = null;
                        }
                        setInstallingAppUpdate(false);
                        setOpenWrtUpgradeMsg(
                          "路由器重启耗时较长，请稍后手动刷新页面确认新版本是否已上线。"
                        );
                        return;
                      }
                      void fetch("/api/runtime")
                        .then((r) => (r.ok ? r.json() : null))
                        .then((rt) => {
                          if (!rt || rt.runtime !== "openwrt") {
                            sawDisconnect = true;
                            return;
                          }
                          const liveVer = String(rt.version || "").replace(/^v/i, "");
                          if (
                            (cleanTarget && liveVer === cleanTarget) ||
                            (sawDisconnect && tries >= 2) ||
                            tries >= 6
                          ) {
                            if (upgradePollRef.current !== null) {
                              window.clearInterval(upgradePollRef.current);
                              upgradePollRef.current = null;
                            }
                            window.location.reload();
                          }
                        })
                        .catch(() => {
                          sawDisconnect = true;
                        });
                    }, 1800);
                  })
                  .catch((err) => {
                    setInstallAppError(String(err));
                    setInstallingAppUpdate(false);
                    notify(`路由器升级失败：${err}`, true);
                  });
              }
            : undefined
        }
        openWrtUpgradeMessage={openWrtUpgradeMsg}
        onOpenExternal={(target) =>
          void api
            .openExternalUrl(target)
            .catch((err) => notify(String(err), true))
        }
        onOpenFolder={(fp) =>
          void api
            .openDownloadedFolder(fp)
            .catch((err) => notify(String(err), true))
        }
      />
      </Suspense>
      )}

      {groupModalOpen && (
      <Suspense fallback={null}>
      <GroupModal
        open={groupModalOpen}
        urlTestInterval={settings.urlTestInterval ?? 3600}
        initial={editingGroup}
        subscriptions={subscriptions}
        providerCounts={proxies.providers}
        allNodes={allAvailableNodes}
        canDelete={proxyGroups.length > 1}
        onClose={() => setGroupModalOpen(false)}
        onSave={async (group) => {
          const next = await api.saveProxyGroup(group);
          setState(next);
          if (next.core.running) setProxies(await api.getProxies());
          notify(`代理分组 ${group.name} 已保存`);
        }}
        onRequestDelete={(g) =>
          setDeleteDialog({
            name: g.name,
            impact:
              "删除后不可恢复；引用该分组的分流规则将自动回落至主策略分组。",
            onConfirm: async () => {
              const next = await api.deleteProxyGroup(g.id);
              setState(next);
              if (next.core.running) setProxies(await api.getProxies());
              notify(`已删除代理分组 ${g.name}`);
            },
          })
        }
      />
      </Suspense>
      )}

      {runtimeMode !== "openwrt" && Boolean(viewingRuleset) && (
        <Suspense fallback={null}>
        <RuleSetViewerModal
          open={Boolean(viewingRuleset)}
          rulesetName={viewingRuleset?.name ?? null}
          currentAction={viewingRuleset?.currentAction ?? null}
          initialQuery={viewingRuleset?.initialQuery ?? ""}
          manualRules={rules.filter((r) => !r.id.startsWith("builtin-"))}
          defaultProxyAction={resolveDefaultProxyTarget()}
          updatingProvider={updatingProvider}
          onUpdateProvider={(name) => handleUpdateRuleProvider(name)}
          onMigrateEntry={(draft) => {
            setEditingRule(draft);
            setRuleModalOpen(true);
          }}
          onEditExistingRule={(existing) => {
            setEditingRule(existing);
            setRuleModalOpen(true);
          }}
          onClose={() => setViewingRuleset(null)}
        />
        </Suspense>
      )}

      {ruleModalOpen && (
      <Suspense fallback={null}>
      <RuleModal
        open={ruleModalOpen}
        initial={editingRule}
        proxyGroups={proxyGroups}
        allowRuleSet={settings.useClientRules}
        allowProcessRule={runtimeMode !== "openwrt"}
        extraTargetNames={extraRuleTargetNames}
        onClose={() => setRuleModalOpen(false)}
        onSave={async (rule) => {
          const next = await api.saveRule(rule);
          setState(next);
          if (next.core.running) {
            setRuleProviders(await api.getRuleProviders().catch(() => []));
          }
          notify("分流规则已保存并生效");
        }}
        onRequestDelete={(r) =>
          setDeleteDialog({
            name: `${r.ruleType}, ${r.payload}`,
            impact: "删除后该条自定义分流规则立即失效，不可恢复。",
            onConfirm: async () => {
              const next = await api.deleteRule(r.id);
              setState(next);
              notify("分流规则已删除");
            },
          })
        }
      />
      </Suspense>
      )}

      {runtimeMode === "openwrt" && deviceModalOpen && (
        <Suspense fallback={null}>
        <DevicePolicyModal
          open={deviceModalOpen}
          initial={editingDevice?.policy ?? null}
          ipReadOnly={Boolean(editingDevice?.ipReadOnly)}
          hostnameHint={editingDevice?.hostnameHint}
          groupNames={deviceGroupNames}
          onClose={() => setDeviceModalOpen(false)}
          onSave={handleSaveDevicePolicy}
          onDelete={
            editingDevice?.policy.id
              ? async (p) => {
                  await handleDeleteDevicePolicy(p.id);
                }
              : undefined
          }
        />
        </Suspense>
      )}

      {Boolean(customNodeModal) && (
      <Suspense fallback={null}>
      <CustomNodeModal
        open={Boolean(customNodeModal)}
        editing={customNodeModal?.editing ?? null}
        preset={customNodeModal?.preset ?? null}
        proxies={proxies}
        subscriptions={subscriptions}
        groupNames={deviceGroupNames}
        existingCustomNodes={state.config.customNodes ?? []}
        onClose={() => setCustomNodeModal(null)}
        onSave={async (node, selectAfterSave) => {
          const next = await api.saveCustomNode(node, selectAfterSave);
          setState(next);
          await refreshSubscriptionNodes(next.core.running, node.enabled);
          notify(
            node.dialerProxy
              ? `链式节点「${node.name}」已保存并生效`
              : `自建节点「${node.name}」已保存并生效`
          );
        }}
      />
      </Suspense>
      )}

      {Boolean(probeNodeName) && (
      <Suspense fallback={null}>
      <NodeProbeModal
        open={Boolean(probeNodeName)}
        nodeName={probeNodeName}
        onClose={() => setProbeNodeName(null)}
      />
      </Suspense>
      )}
      </ChunkErrorBoundary>

      <Modal
        open={updatedIds.length > 0 || failedIds.length > 0}
        title="订阅更新结果"
        icon={<RefreshCw size={16} />}
        size="medium"
        onClose={() => {
          setUpdatedIds([]);
          setFailedIds([]);
        }}
        footer={
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={() => {
              setUpdatedIds([]);
              setFailedIds([]);
            }}
          >
            关闭
          </button>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {subscriptions
            .filter((s) => failedIds.includes(s.id))
            .map((s) => (
              <div key={s.id} className="form-error-banner">
                <AlertCircle size={15} style={{ flexShrink: 0, marginTop: 1 }} />
                <span>{s.name} · 未更新，已保留原缓存，请查看运行日志</span>
              </div>
            ))}
          {subscriptions
            .filter((s) => updatedIds.includes(s.id))
            .map((s) => (
              <div key={s.id} className="sub-inset-box">
                <div style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600, fontSize: 13 }}>
                  <CheckCircle2 size={14} style={{ color: "var(--success)", flexShrink: 0 }} />
                  <span>{s.name}</span>
                </div>
                <SubscriptionSummary
                  id={s.id}
                  change={state.config.subscriptionChanges?.[s.id]}
                  running={state.core.running}
                  proxies={proxies}
                  testing={testingNodes}
                  single={
                    !settings.useClientRules &&
                    s.id ===
                      (
                        subscriptions.find((item) => item.id === settings.activeSingleSubId) ??
                        subscriptions.find((item) => item.enabled) ??
                        subscriptions[0]
                      )?.id
                  }
                />
              </div>
            ))}
        </div>
      </Modal>
      <ChunkErrorBoundary compact>
      {yamlModalOpen && (
      <Suspense fallback={null}>
      <YamlEditorModal
        open={yamlModalOpen}
        payload={yamlPayload}
        proxies={proxies}
        onClose={() => setYamlModalOpen(false)}
        onSave={async (params) => {
          const next = await api.saveSubscriptionYaml(params);
          showSubscriptionResult(next);
          setState(next);
          await refreshSubscriptionNodes(next.core.running);
          notify("YAML 配置已校验保存并重载内核");
        }}
      />
      </Suspense>
      )}

      {importLocalOpen && (
      <Suspense fallback={null}>
      <ImportLocalModal
        open={importLocalOpen}
        onClose={() => setImportLocalOpen(false)}
        onImport={async (params) => {
          const next = await api.saveUploadedSubscription(params);
          showSubscriptionResult(next);
          setState(next);
          await refreshSubscriptionNodes(next.core.running);
          notify(`已导入本地配置 ${params.name}`);
        }}
      />
      </Suspense>
      )}
      </ChunkErrorBoundary>

      <Modal
        open={Boolean(tunWarning)}
        title="开启 TUN 前检查网络共享"
        icon={<AlertCircle size={18} />}
        size="medium"
        onClose={() => setTunWarning(null)}
        leftFooter={
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => void api.openHotspotSettings().catch((err) => notify(String(err), true))}
          >
            打开移动热点设置
          </button>
        }
        footer={
          <>
            <button type="button" className="btn btn-secondary btn-sm" onClick={() => setTunWarning(null)}>
              取消
            </button>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={busyTun}
              onClick={() => {
                setTunWarning(null);
                void handleToggleTun(true, true);
              }}
            >
              继续开启
            </button>
          </>
        }
      >
        <div
          className="alert-warning-callout"
          style={{ marginTop: 0, padding: "10px 12px", fontSize: 13, lineHeight: 1.65, gap: 8 }}
        >
          <AlertCircle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
          <span style={{ overflowWrap: "anywhere" }}>{tunWarning}</span>
        </div>
      </Modal>

      <ConfirmDangerModal
        open={Boolean(dangerDialog)}
        title={dangerDialog?.title || ""}
        description={dangerDialog?.description || ""}
        hint={dangerDialog?.hint}
        icon={dangerDialog?.icon}
        confirmLabel={dangerDialog?.confirmLabel}
        onClose={() => setDangerDialog(null)}
        onConfirm={async () => {
          if (dangerDialog) {
            try {
              await dangerDialog.onConfirm();
            } catch (err) {
              notify(String(err), true);
            }
          }
        }}
      />

      <ConfirmDeleteModal
        open={Boolean(deleteDialog)}
        targetName={deleteDialog?.name || ""}
        impactText={deleteDialog?.impact}
        onClose={() => setDeleteDialog(null)}
        onConfirm={async () => {
          if (deleteDialog) {
            try {
              await deleteDialog.onConfirm();
            } catch (err) {
              notify(String(err), true);
            }
          }
        }}
      />

      <ChunkErrorBoundary compact>
      {logsModalOpen && (
      <Suspense fallback={null}>
      <LogsModal
        open={logsModalOpen}
        configPath={state.core.configPath}
        logs={logs}
        onClose={() => setLogsModalOpen(false)}
        onRefresh={() =>
          void api
            .getLogs()
            .then(setLogs)
            .catch((err) => notify(String(err), true))
        }
        onClear={() =>
          void api
            .clearLogs()
            .then(() => {
              setLogs([]);
              notify("运行日志已清空");
            })
            .catch((err) => notify(String(err), true))
        }
      />
      </Suspense>
      )}

      {Boolean(genYamlPreview) && (
      <Suspense fallback={null}>
      <GenYamlModal
        content={genYamlPreview}
        configPath={state.core.configPath}
        onClose={() => setGenYamlPreview(null)}
      />
      </Suspense>
      )}
      </ChunkErrorBoundary>

      {toast && (
        <div
          role={toast.error ? "alert" : "status"}
          className={`toast ${toast.error ? "error" : ""}`}
          onClick={() => setToast(null)}
          title="点击关闭提示"
        >
          {toast.error ? (
            <AlertCircle size={15} className="toast-icon" />
          ) : (
            <CheckCircle2 size={15} className="toast-icon" />
          )}
          <span>{toast.msg}</span>
        </div>
      )}
    </div>
  );
}
export default App;
