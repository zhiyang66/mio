import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ArrowDownUp,
  Check,
  ChevronDown,
  ChevronRight,
  Loader2,
  Rss,
  Search,
  Wifi,
} from "lucide-react";
import { OutboundInfo } from "./OutboundInfo";
import { NodeDelayBadge } from "./NodeDelayBadge";
import {
  delayBadgeClass,
  isStrategyNode,
  isTestableNode,
  splitNodePrefix,
} from "../lib/proxyNodes";
import type {
  AppSettings,
  CoreStatus,
  ProxiesOverview,
  ProxyGroupItem,
  ProxyNodeItem,
  Subscription,
} from "../types";

interface CurrentNodeCardProps {
  settings: AppSettings;
  core: CoreStatus;
  proxies: ProxiesOverview;
  subscriptions: Subscription[];
  testingNodes: Set<string>;
  groupTestProgress: Record<string, { done: number; total: number }>;
  onSelectProxy: (group: string, name: string) => void;
  onTestSingle: (name: string) => void;
  onTestGroup?: (group: string, targetNames?: string[]) => void;
  onCopyText: (text: string, label: string) => unknown;
  onGoTab: (tab: "subscriptions" | "proxies" | "connections") => void;
  menuBind?: (node: ProxyNodeItem, group: string, canSelect: boolean) => Record<string, unknown>;
}

type NodeSortMode = "default" | "delay";

interface DropdownPos {
  top?: number;
  bottom?: number;
  left: number;
  width: number;
  maxHeight: number;
}

interface OutlinedOption {
  value: string;
  label: string;
  sub?: string;
  badgeText?: string;
  badgeClass?: string;
  isStrategy?: boolean;
}

interface OutlinedFieldSelectProps {
  id: string;
  label: string;
  value: string;
  displayLabel: string;
  options: OutlinedOption[];
  disabled?: boolean;
  searchable?: boolean;
  searchPlaceholder?: string;
  trailing?: React.ReactNode;
  onChange: (value: string) => void;
}

function OutlinedFieldSelect({
  id,
  label,
  value,
  displayLabel,
  options,
  disabled = false,
  searchable = false,
  searchPlaceholder = "搜索...",
  trailing,
  onChange,
}: OutlinedFieldSelectProps) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [pos, setPos] = useState<DropdownPos | null>(null);
  const triggerRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const showSearch = searchable && options.length > 8;
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!showSearch || !q) return options;
    return options.filter(
      (o) =>
        o.label.toLowerCase().includes(q) ||
        o.value.toLowerCase().includes(q) ||
        (o.sub || "").toLowerCase().includes(q)
    );
  }, [options, query, showSearch]);

  useEffect(() => {
    if (!open) {
      setQuery("");
      return;
    }
    if (showSearch) {
      const t = window.setTimeout(() => searchRef.current?.focus(), 20);
      return () => window.clearTimeout(t);
    }
  }, [open, showSearch]);

  const updatePos = useCallback(() => {
    const el = triggerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const gap = 6;
    const desiredMax = showSearch ? 340 : 280;
    const spaceBelow = window.innerHeight - rect.bottom - gap - 12;
    const spaceAbove = rect.top - gap - 12;
    const openUp = spaceBelow < 180 && spaceAbove > spaceBelow;
    const maxHeight = Math.max(140, Math.min(desiredMax, openUp ? spaceAbove : spaceBelow));
    const width = Math.max(rect.width, 220);
    const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
    setPos({
      top: openUp ? undefined : rect.bottom + gap,
      bottom: openUp ? window.innerHeight - rect.top + gap : undefined,
      left,
      width,
      maxHeight,
    });
  }, [showSearch]);

  useLayoutEffect(() => {
    if (!open) return;
    updatePos();
  }, [open, updatePos, options.length]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (triggerRef.current?.contains(target)) return;
      if (menuRef.current?.contains(target)) return;
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    const onScroll = (e: Event) => {
      if (menuRef.current && e.target instanceof Node && menuRef.current.contains(e.target)) {
        return;
      }
      updatePos();
    };
    document.addEventListener("mousedown", onDocDown, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", updatePos);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      document.removeEventListener("mousedown", onDocDown, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", updatePos);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [open, updatePos]);

  const menuEl =
    open && pos
      ? createPortal(
          <div
            ref={menuRef}
            className="dropdown-menu-portal current-node-menu"
            role="listbox"
            aria-labelledby={`${id}-label`}
            style={{
              position: "fixed",
              top: pos.top,
              bottom: pos.bottom,
              left: pos.left,
              width: Math.min(pos.width, window.innerWidth - pos.left - 8),
              maxHeight: pos.maxHeight,
              zIndex: 9999,
            }}
          >
            {showSearch && (
              <div className="dropdown-search-wrap">
                <Search size={13} className="dropdown-search-icon" />
                <input
                  ref={searchRef}
                  type="text"
                  className="dropdown-search-input"
                  aria-label={searchPlaceholder}
                  value={query}
                  placeholder={searchPlaceholder}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => e.stopPropagation()}
                />
              </div>
            )}
            <div className="dropdown-items-scroll">
              {filtered.length === 0 ? (
                <div className="dropdown-empty">无匹配选项</div>
              ) : (
                filtered.map((opt) => {
                  const active = opt.value === value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      role="option"
                      aria-selected={active}
                      className={`dropdown-item current-node-opt ${active ? "active" : ""}`}
                      onClick={() => {
                        onChange(opt.value);
                        setOpen(false);
                      }}
                    >
                      <span className="current-node-opt-main">
                        {opt.isStrategy && <span className="node-strategy-pill">策略</span>}
                        <span className="dropdown-item-text" title={opt.label}>
                          {opt.label}
                        </span>
                      </span>
                      <span className="current-node-opt-right">
                        {opt.badgeText && (
                          <span className={`${opt.badgeClass || "badge badge-neutral"} mono`}>
                            {opt.badgeText}
                          </span>
                        )}
                        {active && <Check size={14} style={{ flexShrink: 0 }} />}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
          </div>,
          document.body
        )
      : null;

  return (
    <div className="cn-field-wrap">
      <span id={`${id}-label`} className="cn-field-label">
        {label}
      </span>
      <div
        ref={triggerRef}
        role="combobox"
        tabIndex={disabled ? -1 : 0}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-labelledby={`${id}-label`}
        aria-disabled={disabled}
        className={`cn-field-trigger ${open ? "open" : ""} ${disabled ? "disabled" : ""}`}
        onClick={() => !disabled && setOpen((v) => !v)}
        onKeyDown={(e) => {
          if (disabled) return;
          if (e.key === "Enter" || e.key === " " || e.key === "ArrowDown") {
            e.preventDefault();
            setOpen((v) => !v);
          }
        }}
      >
        <span className="cn-field-value" title={displayLabel}>
          {displayLabel || "—"}
        </span>
        <span className="cn-field-trailing">
          {trailing}
          <ChevronDown size={15} className={`cn-field-chevron ${open ? "open" : ""}`} />
        </span>
      </div>
      {menuEl}
    </div>
  );
}

function formatNodeBadge(node: ProxyNodeItem): { text: string; cls: string } {
  const isDirect = node.nodeType === "Direct" || node.name.toUpperCase() === "DIRECT";
  if (isDirect) return { text: "1 ms", cls: "badge badge-success" };
  if (node.delay && node.delay > 0) {
    return { text: `${node.delay} ms`, cls: delayBadgeClass(node.delay, node.alive) };
  }
  if (node.alive === false) {
    return { text: "超时", cls: delayBadgeClass(node.delay, false) };
  }
  return { text: "-", cls: "badge badge-neutral" };
}

export function CurrentNodeCard({
  settings,
  core,
  proxies,
  subscriptions,
  testingNodes,
  groupTestProgress,
  onSelectProxy,
  onTestSingle,
  onTestGroup,
  onCopyText,
  onGoTab,
  menuBind,
}: CurrentNodeCardProps) {
  const [selectedGroupName, setSelectedGroupName] = useState<string>("");
  const [sortMode, setSortMode] = useState<NodeSortMode>("default");

  const hasSubscriptions = proxies.groups.length > 0;

  const activeGroup: ProxyGroupItem | undefined = useMemo(() => {
    if (!hasSubscriptions) return undefined;
    return (
      proxies.groups.find((g) => g.name === selectedGroupName) || proxies.groups[0]
    );
  }, [hasSubscriptions, proxies.groups, selectedGroupName]);

  useEffect(() => {
    if (activeGroup && activeGroup.name !== selectedGroupName) {
      setSelectedGroupName(activeGroup.name);
    }
  }, [activeGroup, selectedGroupName]);

  const gmap = useMemo(
    () => new Map(proxies.groups.map((g) => [g.name, g])),
    [proxies.groups]
  );

  const nmap = useMemo(() => {
    const m = new Map<string, ProxyNodeItem>();
    for (const g of proxies.groups) {
      for (const n of g.nodes) if (!m.has(n.name)) m.set(n.name, n);
    }
    return m;
  }, [proxies.groups]);

  // Resolve the currently selected node inside `activeGroup` (plus final leaf for real outbound display)
  const { directCard, resolvedLeaf } = useMemo(() => {
    if (!activeGroup) {
      return { directCard: undefined, resolvedLeaf: undefined };
    }
    const nowName = activeGroup.now || "";
    const direct = activeGroup.nodes.find((n) => n.name === nowName);

    let cur = activeGroup.resolvedNow || activeGroup.now || "";
    const seen = new Set<string>();
    while (cur && !seen.has(cur)) {
      seen.add(cur);
      const next =
        gmap.get(cur)?.resolvedNow ||
        gmap.get(cur)?.now ||
        nmap.get(cur)?.resolvedNode;
      if (!next || next === cur) break;
      cur = next;
    }
    const leaf = nmap.get(cur) || direct;
    return { directCard: direct, resolvedLeaf: leaf };
  }, [activeGroup, gmap, nmap]);

  const displayNode: ProxyNodeItem | null = useMemo(() => {
    if (settings.mode === "direct") {
      return {
        name: "Direct 本地直连",
        nodeType: "Direct",
        delay: 1,
        alive: true,
      };
    }
    if (!activeGroup) return null;
    if (directCard) return directCard;
    if (resolvedLeaf) return resolvedLeaf;
    return {
      name: activeGroup.now || activeGroup.name,
      nodeType: activeGroup.groupType || "Selector",
      delay: null,
      alive: true,
    };
  }, [settings.mode, activeGroup, directCard, resolvedLeaf]);

  const displayParsed = displayNode ? splitNodePrefix(displayNode.name) : null;
  const displaySub = useMemo(() => {
    if (settings.mode === "direct") return "Direct";
    if (!activeGroup) return "直连待机";
    if (resolvedLeaf && directCard && resolvedLeaf.name !== directCard.name) {
      return `${directCard.nodeType} · ${splitNodePrefix(resolvedLeaf.name).label}`;
    }
    return displayNode?.nodeType || activeGroup.groupType || "Selector";
  }, [settings.mode, activeGroup, directCard, resolvedLeaf, displayNode]);

  const groupOptions: OutlinedOption[] = useMemo(
    () =>
      proxies.groups.map((g) => ({
        value: g.name,
        label: g.name,
        badgeText: `${g.nodes.length}`,
        badgeClass: "badge badge-neutral",
      })),
    [proxies.groups]
  );

  const sortedNodes = useMemo(() => {
    if (!activeGroup) return [];
    const list = [...activeGroup.nodes];
    if (sortMode === "delay") {
      list.sort((a, b) => {
        const aDelay = a.delay && a.delay > 0 ? a.delay : Number.MAX_SAFE_INTEGER;
        const bDelay = b.delay && b.delay > 0 ? b.delay : Number.MAX_SAFE_INTEGER;
        if (aDelay !== bDelay) return aDelay - bDelay;
        if (a.alive !== b.alive) return a.alive ? -1 : 1;
        return 0;
      });
    }
    return list;
  }, [activeGroup, sortMode]);

  const nodeOptions: OutlinedOption[] = useMemo(
    () =>
      sortedNodes.map((n) => {
        const parsed = splitNodePrefix(n.name);
        const badge = formatNodeBadge(n);
        return {
          value: n.name,
          label: parsed.label,
          sub: n.subscriptionName || parsed.source || n.nodeType,
          badgeText: badge.text,
          badgeClass: badge.cls,
          isStrategy: isStrategyNode(n.nodeType),
        };
      }),
    [sortedNodes]
  );

  const isDisplayTesting = displayNode ? testingNodes.has(displayNode.name) : false;
  const activeProgress = activeGroup ? groupTestProgress[activeGroup.name] : undefined;
  const isGroupTesting = Boolean(activeProgress);
  const canSelectInGroup = activeGroup?.groupType === "Selector";

  const handleHeaderTest = () => {
    if (!activeGroup || !core.running) return;
    if (onTestGroup) {
      onTestGroup(activeGroup.name);
    } else if (displayNode && isTestableNode(displayNode.name, displayNode.nodeType)) {
      onTestSingle(displayNode.name);
    }
  };

  const outboundTargetName =
    settings.mode === "direct" || !activeGroup
      ? "DIRECT"
      : resolvedLeaf?.name || displayNode?.name || "DIRECT";

  return (
    <section aria-label="当前节点" className="card current-node-card">
      <header className="cn-header">
        <div className="cn-header-left">
          <span className="cn-icon-badge" aria-hidden="true">
            <Wifi size={17} />
          </span>
          <h2 className="section-title">当前节点</h2>
          {activeProgress && (
            <span className="badge badge-primary mono" style={{ fontSize: 11 }}>
              <Loader2 size={10} className="is-spinning" />
              <span>
                {activeProgress.done}/{activeProgress.total}
              </span>
            </span>
          )}
        </div>

        <div className="cn-header-actions">
          <button
            type="button"
            className="cn-action-btn"
            disabled={!activeGroup || !core.running || isGroupTesting}
            title={activeGroup ? `测速「${activeGroup.name}」全部节点` : "测速当前分组"}
            aria-label="测速当前分组"
            onClick={handleHeaderTest}
          >
            {isGroupTesting ? (
              <Loader2 size={16} className="is-spinning" />
            ) : (
              <Wifi size={16} />
            )}
          </button>
          <button
            type="button"
            className={`cn-action-btn ${sortMode === "delay" ? "active" : ""}`}
            disabled={!activeGroup}
            title={sortMode === "delay" ? "当前按延迟升序排列（点击恢复默认）" : "切换为按延迟升序排列"}
            aria-label="切换节点排序"
            aria-pressed={sortMode === "delay"}
            onClick={() => setSortMode((m) => (m === "delay" ? "default" : "delay"))}
          >
            <ArrowDownUp size={15} />
          </button>
          <button
            type="button"
            className="cn-proxy-link-btn"
            onClick={() => onGoTab("proxies")}
          >
            <span>代理</span>
            <ChevronRight size={14} />
          </button>
        </div>
      </header>

      {!hasSubscriptions ? (
        <div className="empty-state-box" style={{ padding: "24px 16px" }}>
          <span className="empty-state-icon">
            <Rss size={18} />
          </span>
          <div style={{ fontWeight: 600, color: "var(--text)", fontSize: 14 }}>
            {subscriptions.length === 0 ? "尚未导入订阅配置" : "当前没有已启用的订阅"}
          </div>
          <div style={{ fontSize: 12.5 }}>
            导入或启用订阅后，可在此快速切换代理组与节点
          </div>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            style={{ marginTop: 4 }}
            onClick={() => onGoTab("subscriptions")}
          >
            前往订阅页导入
          </button>
        </div>
      ) : (
        <div className="cn-body">
          <div
            className="cn-active-box"
            {...(displayNode && activeGroup && menuBind
              ? menuBind(displayNode, activeGroup.name, false)
              : {})}
          >
            <div className="cn-active-info">
              <div className="cn-active-name" title={displayNode?.name}>
                {displayParsed?.label || "—"}
              </div>
              <div className="cn-active-sub" title={displaySub}>
                {displaySub}
              </div>
            </div>
            {displayNode && (
              <NodeDelayBadge
                node={
                  resolvedLeaf && displayNode.delay == null && resolvedLeaf.delay != null
                    ? resolvedLeaf
                    : displayNode
                }
                testing={isDisplayTesting}
                running={core.running}
                onTest={onTestSingle}
              />
            )}
          </div>

          <OutlinedFieldSelect
            id="home-cn-group"
            label="代理组"
            value={activeGroup?.name || ""}
            displayLabel={activeGroup?.name || "—"}
            options={groupOptions}
            searchable
            searchPlaceholder="搜索代理组..."
            onChange={(nextGroup) => setSelectedGroupName(nextGroup)}
          />

          <OutlinedFieldSelect
            id="home-cn-node"
            label="节点"
            value={activeGroup?.now || ""}
            displayLabel={displayParsed?.label || activeGroup?.now || "—"}
            options={nodeOptions}
            disabled={!activeGroup}
            searchable
            searchPlaceholder="搜索节点..."
            trailing={
              displayNode ? (
                <NodeDelayBadge
                  node={
                    resolvedLeaf && displayNode.delay == null && resolvedLeaf.delay != null
                      ? resolvedLeaf
                      : displayNode
                  }
                  testing={isDisplayTesting}
                  running={core.running}
                  onTest={onTestSingle}
                />
              ) : null
            }
            onChange={(nodeName) => {
              if (!activeGroup) return;
              if (canSelectInGroup) onSelectProxy(activeGroup.name, nodeName);
              else onTestSingle(nodeName);
            }}
          />

          {core.running && (
            <div className="cn-outbound-row">
              <OutboundInfo
                key={`${core.pid ?? 0}:${outboundTargetName}`}
                node={outboundTargetName}
                copy={onCopyText}
              />
            </div>
          )}
        </div>
      )}
    </section>
  );
}
