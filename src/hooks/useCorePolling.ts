import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import type { ClosedConnectionItem } from "../components/ConnectionsView";
import type {
  AppStateSnapshot,
  ConnectionItem,
  ConnectionsSnapshot,
  LanDeviceItem,
  LogEntry,
  NavTab,
  RuleProviderItem,
  RuntimeMode,
  SystemAppProcess,
  TrafficSnapshot,
} from "../types";

export const EMPTY_CONNECTIONS: ConnectionsSnapshot = {
  downloadTotal: 0,
  uploadTotal: 0,
  memory: 0,
  connections: [],
};

const PREVIEW_SEED_DOWN = [
  8_200_000, 10_400_000, 9_600_000, 12_800_000, 11_400_000, 14_200_000,
  12_100_000, 18_600_000, 21_400_000, 16_200_000, 13_800_000, 14_200_000,
];
const PREVIEW_SEED_UP = [
  920_000, 1_180_000, 980_000, 1_450_000, 1_320_000, 1_680_000, 1_240_000,
  2_100_000, 1_960_000, 1_540_000, 1_420_000, 1_600_000,
];
const ZERO_SERIES = Array(30).fill(0);

interface UseCorePollingOptions {
  state: AppStateSnapshot | null;
  tab: NavTab;
  runtimeMode: RuntimeMode;
  authRequired: boolean;
  authenticated: boolean;
  logsModalOpen: boolean;
  globeActive?: boolean;
  windowVisible: boolean;
  onBootPoll: () => void;
}

export function useCorePolling({
  state,
  tab,
  runtimeMode,
  authRequired,
  authenticated,
  logsModalOpen,
  globeActive = false,
  windowVisible,
  onBootPoll,
}: UseCorePollingOptions) {
  const [traffic, setTraffic] = useState<TrafficSnapshot>({ up: 0, down: 0 });
  const [downHistory, setDownHistory] = useState<number[]>(ZERO_SERIES);
  const [upHistory, setUpHistory] = useState<number[]>(ZERO_SERIES);

  const [connections, setConnections] =
    useState<ConnectionsSnapshot>(EMPTY_CONNECTIONS);
  const [closedHistory, setClosedHistory] = useState<ClosedConnectionItem[]>([]);
  const [connPaused, setConnPaused] = useState(false);

  const [ruleProviders, setRuleProviders] = useState<RuleProviderItem[]>([]);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [lanDevices, setLanDevices] = useState<LanDeviceItem[]>([]);
  const [loadingDevices, setLoadingDevices] = useState(false);
  const [systemProcesses, setSystemProcesses] = useState<SystemAppProcess[]>([]);

  const prevConnsRef = useRef<Map<string, ConnectionItem>>(new Map());
  const connSeqRef = useRef(0);
  const sysProcBusyRef = useRef(false);
  const onBootPollRef = useRef(onBootPoll);
  onBootPollRef.current = onBootPoll;

  const hasState = Boolean(state);
  const coreRunning = Boolean(state?.core.running);
  const hasBootError = Boolean(state?.core.lastError);
  const hasBinary = Boolean(state?.core.binaryPath);
  const needsTraffic =
    tab === "home" || tab === "connections" || (tab === "proxies" && globeActive);
  const connPollMs =
    tab === "connections"
      ? 1000
      : tab === "proxies" && globeActive
        ? 2500
        : tab === "home"
          ? 4000
          : 8000;

  const seedPreviewTraffic = useCallback(() => {
    setDownHistory(PREVIEW_SEED_DOWN);
    setUpHistory(PREVIEW_SEED_UP);
  }, []);

  const nextConnSeq = useCallback(() => ++connSeqRef.current, []);

  const resetConnections = useCallback(() => {
    setConnections(EMPTY_CONNECTIONS);
    prevConnsRef.current = new Map();
  }, []);

  const mergeConnections = useCallback(
    (next: ConnectionsSnapshot, seq?: number) => {
      if (seq !== undefined && seq < connSeqRef.current) return;
      if (seq !== undefined) connSeqRef.current = seq;
      const nextIds = new Set(next.connections.map((c) => c.id));
      const nowMs = Date.now();
      const newlyClosed: ClosedConnectionItem[] = [];
      for (const [id, oldItem] of prevConnsRef.current.entries()) {
        if (!nextIds.has(id)) newlyClosed.push({ ...oldItem, closedAt: nowMs });
      }
      const backendClosed = next.closedConnections ?? [];
      if (backendClosed.length > 0 || newlyClosed.length > 0) {
        setClosedHistory((prev) => {
          const seen = new Set<string>();
          const merged: ClosedConnectionItem[] = [];
          for (const item of [...backendClosed, ...newlyClosed, ...prev]) {
            if (seen.has(item.id)) continue;
            seen.add(item.id);
            merged.push(item);
            if (merged.length >= 150) break;
          }
          return merged;
        });
      }
      const nextMap = new Map<string, ConnectionItem>();
      for (const c of next.connections) nextMap.set(c.id, c);
      prevConnsRef.current = nextMap;
      setConnections(next);
    },
    []
  );

  // Keep polling during cold boot until core becomes ready or reports an error
  useEffect(() => {
    if (!hasState || coreRunning || hasBootError || !hasBinary || !windowVisible) return;
    const id = window.setInterval(() => {
      onBootPollRef.current();
    }, 1500);
    return () => window.clearInterval(id);
  }, [hasState, coreRunning, hasBootError, hasBinary, windowVisible]);

  // Poll live traffic ONLY when window is visible and user is on Home, Connections, or active 3D Global Node Radar
  useEffect(() => {
    if (!coreRunning) {
      setTraffic({ up: 0, down: 0 });
      return;
    }
    if (!windowVisible || !needsTraffic) {
      return;
    }
    let cancelled = false;
    let inFlight = false;
    const poll = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const t = await api.getTraffic();
        if (!cancelled) {
          setTraffic(t);
          setDownHistory((prev) => [...prev.slice(-29), t.down]);
          setUpHistory((prev) => [...prev.slice(-29), t.up]);
        }
      } catch {
        // ignore transient errors
      } finally {
        inFlight = false;
      }
    };
    void poll();
    const id = window.setInterval(poll, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [coreRunning, windowVisible, needsTraffic]);

  // Poll live connections (paused completely when hidden to tray/minimized; slower on static tabs)
  useEffect(() => {
    if (!coreRunning || connPaused || !windowVisible) return;
    let cancelled = false;
    let inFlight = false;
    const poll = async () => {
      if (inFlight) return;
      inFlight = true;
      const seq = ++connSeqRef.current;
      try {
        const c = await api.getConnections();
        if (!cancelled) mergeConnections(c, seq);
      } catch {
        // ignore
      } finally {
        inFlight = false;
      }
    };
    void poll();
    const id = window.setInterval(poll, connPollMs);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [coreRunning, connPollMs, connPaused, windowVisible, mergeConnections]);

  // Refresh rule providers when visiting Rules tab (available even before core starts)
  useEffect(() => {
    if (tab !== "rules" || !authenticated || !hasState || !windowVisible) return;
    api
      .getRuleProviders()
      .then(setRuleProviders)
      .catch(() => {});
  }, [tab, authenticated, hasState, coreRunning, windowVisible]);

  // Refresh running OS desktop apps on Connections tab (paused when window hidden)
  const refreshSystemProcesses = useCallback(async () => {
    if (runtimeMode === "openwrt" || sysProcBusyRef.current) return;
    sysProcBusyRef.current = true;
    try {
      const list = await api.getSystemProcesses();
      setSystemProcesses(list);
    } catch {
      // ignore transient errors
    } finally {
      sysProcBusyRef.current = false;
    }
  }, [runtimeMode]);

  useEffect(() => {
    if (
      runtimeMode === "openwrt" ||
      (tab !== "connections" && tab !== "home") ||
      !authenticated ||
      !hasState ||
      !windowVisible
    ) {
      return;
    }
    void refreshSystemProcesses();
    const id = window.setInterval(() => {
      void refreshSystemProcesses();
    }, tab === "home" ? 30000 : 6000);
    return () => window.clearInterval(id);
  }, [runtimeMode, tab, authenticated, hasState, windowVisible, refreshSystemProcesses]);

  // Refresh logs when logs modal is open, visible, and authenticated; release when closed
  useEffect(() => {
    if (!logsModalOpen) {
      setLogs((prev) => (prev.length > 0 ? [] : prev));
      return;
    }
    if (!authenticated || !hasState || !windowVisible) return;
    let cancelled = false;
    const fetchLogs = async () => {
      try {
        const items = await api.getLogs();
        if (!cancelled) setLogs(items);
      } catch {
        // ignore
      }
    };
    void fetchLogs();
    const id = window.setInterval(fetchLogs, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [logsModalOpen, authenticated, hasState, windowVisible]);

  // Refresh OpenWrt LAN devices on relevant tabs
  const refreshLanDevices = useCallback(async () => {
    if (runtimeMode !== "openwrt") return;
    setLoadingDevices(true);
    try {
      const list = await api.getLanDevices();
      setLanDevices(list);
    } catch {
      // ignore transient poll failures
    } finally {
      setLoadingDevices(false);
    }
  }, [runtimeMode]);

  useEffect(() => {
    if (
      runtimeMode === "openwrt" &&
      (!authRequired || authenticated) &&
      (tab === "devices" || tab === "connections" || tab === "rules")
    ) {
      void refreshLanDevices();
    }
  }, [runtimeMode, authRequired, authenticated, tab, refreshLanDevices]);

  return {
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
    refreshSystemProcesses,
  };
}
