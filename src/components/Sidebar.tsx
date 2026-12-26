import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Cpu,
  Globe,
  Home,
  Link2,
  MonitorSmartphone,
  Route,
  Rss,
  Settings,
  Terminal,
} from "lucide-react";
import { formatCoreVersion, formatMemory, formatUptime } from "../lib/format";
import type { NavTab, RuntimeMode } from "../types";
import mioLogo from "../assets/mio-logo.png";

export type DesktopPlatform = "macos" | "windows" | "linux";

interface SidebarProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  activeConnCount: number;
  hasAppUpdate?: boolean;
  latestAppVersion?: string | null;
  onOpenUpdateModal?: () => void;
  running: boolean;
  hasBinary: boolean;
  lastError?: string | null;
  appVersion?: string | null;
  version?: string | null;
  memoryBytes: number;
  startedAt?: number | null;
  windowVisible?: boolean;
  platform: DesktopPlatform;
  runtimeMode?: RuntimeMode;
  onStartDrag: (e: React.MouseEvent) => void;
}

const NAV_ITEMS: {
  id: NavTab;
  label: string;
  icon: typeof Home;
  openwrtOnly?: boolean;
}[] = [
  { id: "home", label: "首页", icon: Home },
  { id: "proxies", label: "代理", icon: Globe },
  { id: "subscriptions", label: "订阅", icon: Rss },
  { id: "connections", label: "连接", icon: Link2 },
  { id: "devices", label: "设备分流", icon: MonitorSmartphone, openwrtOnly: true },
  { id: "rules", label: "规则", icon: Route },
  { id: "logs", label: "运行日志", icon: Terminal, openwrtOnly: true },
  { id: "settings", label: "设置", icon: Settings },
];

function SidebarUptime({
  startedAt,
  windowVisible,
}: {
  startedAt?: number | null;
  windowVisible: boolean;
}) {
  const [, setTick] = useState(0);

  useEffect(() => {
    if (!startedAt || !windowVisible) return;
    setTick((v) => v + 1);
    const id = window.setInterval(() => setTick((v) => v + 1), 30_000);
    return () => window.clearInterval(id);
  }, [startedAt, windowVisible]);

  return (
    <span className="summary-meta mono">
      {startedAt ? `运行 ${formatUptime(startedAt)}` : "未运行"}
    </span>
  );
}

export function Sidebar({
  activeTab,
  onSelectTab,
  activeConnCount,
  hasAppUpdate = false,
  latestAppVersion,
  onOpenUpdateModal: _onOpenUpdateModal,
  running,
  hasBinary,
  lastError,
  appVersion,
  version,
  memoryBytes,
  startedAt,
  windowVisible = true,
  platform,
  runtimeMode = "desktop",
  onStartDrag,
}: SidebarProps) {
  const [bootTimedOut, setBootTimedOut] = useState(false);
  const navListRef = useRef<HTMLElement>(null);
  const sliderMountedRef = useRef(false);
  const [slider, setSlider] = useState<{
    top: number;
    height: number;
    ready: boolean;
    animate: boolean;
  }>({ top: 0, height: 0, ready: false, animate: false });

  useLayoutEffect(() => {
    const navEl = navListRef.current;
    if (!navEl) return;
    const activeBtn = navEl.querySelector<HTMLElement>(".nav-btn.active");
    if (!activeBtn) {
      setSlider((prev) => (prev.ready ? { ...prev, ready: false } : prev));
      return;
    }
    const shouldAnimate = sliderMountedRef.current;
    sliderMountedRef.current = true;
    setSlider({
      top: activeBtn.offsetTop,
      height: activeBtn.offsetHeight,
      ready: true,
      animate: shouldAnimate,
    });
  }, [activeTab, runtimeMode]);

  useEffect(() => {
    const navEl = navListRef.current;
    if (!navEl || typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver(() => {
      const activeBtn = navEl.querySelector<HTMLElement>(".nav-btn.active");
      if (!activeBtn) return;
      setSlider((prev) =>
        prev.top === activeBtn.offsetTop && prev.height === activeBtn.offsetHeight
          ? prev
          : {
              ...prev,
              top: activeBtn.offsetTop,
              height: activeBtn.offsetHeight,
              ready: true,
            }
      );
    });
    ro.observe(navEl);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    if (running || !hasBinary || lastError) {
      setBootTimedOut(false);
      return;
    }
    const id = window.setTimeout(() => setBootTimedOut(true), 8000);
    return () => window.clearTimeout(id);
  }, [running, hasBinary, lastError]);

  const statusLabel = running
    ? "已连接"
    : !hasBinary
      ? "未安装内核"
      : lastError
        ? "内核异常"
        : bootTimedOut
          ? "内核未运行"
          : "内核启动中";

  return (
    <aside className="sidebar">
      {platform === "macos" && runtimeMode === "desktop" && (
        <div
          className="mac-traffic-spacer"
          aria-hidden="true"
          onMouseDown={onStartDrag}
        />
      )}
      <div className="sidebar-top">
        {/* Mio Brand Mark */}
        <div className="brand-row" onMouseDown={onStartDrag}>
          <div className="brand-mark">
            <img src={mioLogo} alt="Mio" className="brand-logo-img" />
          </div>
          <div style={{ display: "flex", flexDirection: "column" }}>
            <span className="brand-title">Mio</span>
            <span className="brand-sub">
              {runtimeMode === "openwrt" ? "OpenWrt Router" : "Mihomo Core"}
            </span>
          </div>
        </div>

        {/* Primary Navigation */}
        <nav ref={navListRef} aria-label="主导航" className="nav-list">
          {slider.ready && (
            <span
              className={`nav-active-slider ${slider.animate ? "animated" : ""}`}
              style={{
                transform: `translateY(${slider.top}px)`,
                height: slider.height,
              }}
              aria-hidden="true"
            />
          )}
          {NAV_ITEMS.filter(
            (item) => !item.openwrtOnly || runtimeMode === "openwrt"
          ).map(({ id, label, icon: Icon }) => {
            const active = activeTab === id;
            return (
              <button
                key={id}
                type="button"
                aria-current={active ? "page" : undefined}
                className={`nav-btn ${active ? "active" : ""} ${active && slider.ready ? "with-slider" : ""}`}
                onClick={() => onSelectTab(id)}
              >
                <span className="nav-btn-left">
                  <Icon
                    size={18}
                    strokeWidth={active ? 2.1 : 1.75}
                    className="nav-icon"
                  />
                  <span>{label}</span>
                </span>
                {id === "connections" && activeConnCount > 0 && (
                  <span className="nav-pill-count">{activeConnCount}</span>
                )}
                {id === "settings" && hasAppUpdate && (
                  <span className="nav-update-pill">
                    {latestAppVersion
                      ? `v${latestAppVersion.replace(/^v/i, "")}`
                      : "新版本"}
                  </span>
                )}
              </button>
            );
          })}
        </nav>
      </div>

      {/* Bottom-Left Status Card */}
      <div
        className="sidebar-foot"
        title={
          !running && lastError
            ? lastError
            : `Mio ${appVersion ? `v${appVersion.replace(/^v/i, "")}` : "—"} · Mihomo ${formatCoreVersion(version)} · RAM ${formatMemory(memoryBytes)}`
        }
      >
        <div className="summary-row">
          <span className="sidebar-status-main">
            <span
              className={`status-dot ${running ? "" : "offline"}`}
              role="status"
              aria-label={statusLabel}
            />
            <span className={`sidebar-status-text ${running ? "" : "offline"}`}>
              {statusLabel}
            </span>
          </span>
          <span className="sidebar-core-ver mono">
            {appVersion ? `v${appVersion.replace(/^v/i, "")}` : "—"}
          </span>
        </div>

        <div className="summary-row sidebar-core-meta-row">
          <span className="sidebar-core-ram mono">
            <Cpu size={11} />
            <span>{formatMemory(memoryBytes)}</span>
          </span>
          <SidebarUptime startedAt={startedAt} windowVisible={windowVisible} />
        </div>
      </div>
    </aside>
  );
}
