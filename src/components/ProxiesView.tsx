import { Suspense, lazy, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Activity,
  ChevronDown,
  Filter,
  FolderPlus,
  Globe2,
  GripVertical,
  Loader2,
  Pencil,
  RotateCcw,
  Rss,
  ShieldCheck,
  Zap,
} from "lucide-react";
import { detectNodeGeoRegion, type GeoRegionSpec } from "../lib/geoNodes";
import {
  delayBadgeClass,
  getNodeSourceKey,
  getNodeSourceLabel,
  isStrategyNode,
  splitNodePrefix,
} from "../lib/proxyNodes";
import { HelpTip } from "./HelpTip";
import { ChunkErrorBoundary } from "./ChunkErrorBoundary";
const GlobeView = lazy(() =>
  import("./GlobeView").then((m) => ({ default: m.GlobeView }))
);
import { SelectMenu, type SelectOption } from "./SelectMenu";
import { SlidingTabs } from "./SlidingTabs";
import { useNodeMenu } from "./useNodeMenu";
import { NodeDelayBadge } from "./NodeDelayBadge";
import type {
  ConnectionsSnapshot,
  CustomProxyGroup,
  CustomRule,
  ProxiesOverview,
  ProxyGroupItem,
  Subscription,
  TrafficSnapshot,
} from "../types";

interface ProxiesViewProps {
  proxies: ProxiesOverview;
  urlTestInterval: number;
  subscriptions: Subscription[];
  customGroups: CustomProxyGroup[];
  rules: CustomRule[];
  useClientRules: boolean;
  activeSingleSubId?: string | null;
  running: boolean;
  windowVisible?: boolean;
  runtimeMode?: "desktop" | "openwrt" | "preview";
  onGlobeActiveChange?: (active: boolean) => void;
  connections?: ConnectionsSnapshot;
  traffic?: TrafficSnapshot;
  searchQuery: string;
  onCopyText: (text: string, label: string) => unknown;
  testingNodes: Set<string>;
  groupTestProgress: Record<string, { done: number; total: number }>;
  healthTestProgress: { done: number; total: number } | null;
  onSelectProxy: (group: string, name: string) => void;
  onTestGroup: (group: string, targetNames?: string[]) => void;
  onTestSingle: (name: string) => void;
  onTestAllHealth: (targetNames?: string[]) => void;
  onCreateGroup: () => void;
  onEditGroup: (group: CustomProxyGroup) => void;
  onReorderGroups: (ids: string[]) => void;
  onReorderSingleGroups: (subId: string, names: string[]) => void;
  onGoSubscriptions: () => void;
  onProbeNode?: (nodeName: string) => void;
  onKeepFilteredNode?: (nodeName: string) => Promise<void> | void;
  keepingFilteredNodes?: ReadonlySet<string>;
}

type ProxiesSubView = "groups" | "radar";

const RULESET_PLATFORM_LABELS: Record<string, string> = {
  "ai-intl": "Antigravity / ChatGPT / Claude / Gemini",
  openai: "ChatGPT / OpenAI",
  anthropic: "Claude",
  "google-gemini": "Google Gemini",
  github: "GitHub",
  youtube: "YouTube",
  netflix: "Netflix",
  disney: "Disney+",
  tiktok: "TikTok",
  spotify: "Spotify",
  bilibili: "哔哩哔哩 (Bilibili)",
  "telegram-domain": "Telegram 域名",
  "telegram-ip": "Telegram IP",
  telegram: "Telegram",
  discord: "Discord",
  twitter: "X (Twitter)",
  steam: "Steam",
  "steam-cn": "Steam 国内下载",
  epicgames: "Epic Games",
  apple: "Apple / iCloud",
  "apple-cn": "Apple 国内 CDN",
  microsoft: "Microsoft / OneDrive",
  "microsoft-cn": "Microsoft 国内 CDN",
  onedrive: "OneDrive",
  google: "Google",
  gfw: "常见境外站点 (GFW)",
  "reject-ads": "常见广告与追踪域名",
  "geosite-cn": "中国大陆常见站点",
  "geoip-cn": "中国大陆 IP",
  "private-domain": "局域网私有域名",
  "private-ip": "局域网私有 IP",
  private: "局域网私有网段",
};

function shortRegionLabel(region: GeoRegionSpec): string {
  switch (region.code) {
    case "HK":
      return "香港";
    case "TW":
      return "台湾";
    case "MO":
      return "澳门";
    case "CN":
      return "国内";
    default:
      return region.nameZh;
  }
}

function formatGroupTypePill(groupType: string, interval?: number): string {
  switch (groupType) {
    case "URLTest":
    case "url-test":
      return interval ? `URL-Test · ${interval}s` : "URL-Test";
    case "Fallback":
    case "fallback":
      return "Fallback";
    case "LoadBalance":
    case "load-balance":
      return "Load-Balance";
    default:
      return "Selector";
  }
}

interface GroupHitInfo {
  title: string;
  summary: string;
  sectionLabel: string;
  tags: string[];
  extraNote?: string;
}

function buildGroupHitInfo(
  group: ProxyGroupItem,
  customMeta: CustomProxyGroup | undefined,
  rules: CustomRule[],
  customGroups: CustomProxyGroup[],
  useClientRules: boolean
): GroupHitInfo {
  const name = group.name;
  const isAuto = group.groupType === "URLTest" || group.groupType === "Fallback";

  if (useClientRules) {
    const matchedRules = rules.filter((r) => r.enabled && r.action === name);
    const platforms: string[] = [];
    const seen = new Set<string>();
    const pushTag = (tag: string) => {
      if (!seen.has(tag)) {
        seen.add(tag);
        platforms.push(tag);
      }
    };

    for (const r of matchedRules) {
      if (r.ruleType === "RULE-SET") {
        pushTag(RULESET_PLATFORM_LABELS[r.payload] || r.payload);
      } else if (r.payload) {
        pushTag(r.payload);
      }
    }

    const hasDedicatedFinal = customGroups.some(
      (g) => g.id === "grp-final" || g.name === "Final 兜底"
    );
    const isFinalGroup =
      customMeta?.id === "grp-final" || name === "Final 兜底";
    const isPrimaryFallback = hasDedicatedFinal
      ? isFinalGroup
      : customMeta?.id === "grp-proxy" ||
        name === "Proxy 节点选择" ||
        customGroups.find((g) => g.groupType === "select")?.name === name;
    if (isPrimaryFallback) {
      pushTag(
        isFinalGroup
          ? "MATCH 兜底流量（未命中任何规则的网站、CDN 与下载）"
          : "兜底流量（未命中直连/专线的境外站点）"
      );
    }

    if (platforms.length > 0) {
      const notes: string[] = [];
      if (platforms.length > 12) {
        notes.push(`另有 ${platforms.length - 12} 条自定义规则指向此分组`);
      }
      if (customMeta?.selectedNodes && customMeta.selectedNodes.length > 0) {
        notes.push(
          `已手动指定 ${customMeta.selectedNodes.length} 个节点（点击右侧编辑按钮可调整）`
        );
      } else if (customMeta?.filter?.trim()) {
        notes.push("节点筛选正则已开启（点击右侧编辑按钮可调整）");
      }
      return {
        title: `${name} · 命中平台与规则`,
        summary:
          customMeta?.comment ||
          `当前共有 ${matchedRules.length} 条已启用规则指向此代理组`,
        sectionLabel: "会命中的平台 / 规则",
        tags: platforms.slice(0, 12),
        extraNote: notes.length > 0 ? notes.join(" · ") : undefined,
      };
    }

    if (isAuto || group.groupType === "LoadBalance") {
      const consumers = customGroups
        .filter(
          (g) =>
            g.groupType === "select" &&
            g.id !== "grp-reject" &&
            g.name !== "广告拦截"
        )
        .map((g) => g.name);
      return {
        title: `${name} · 策略池作用`,
        summary:
          customMeta?.comment ||
          (group.groupType === "URLTest"
            ? "自动测速池：周期性检测全部节点延迟，自动优选延迟最低的可用节点。"
            : "自动容灾池：当主力线路全部不可用时，自动无缝切换至备用订阅。"),
        sectionLabel: "供以下手动分组作为自动选项引用",
        tags: consumers.slice(0, 10),
        extraNote: "本身不直接写分流规则，当上方手动分组选中它时即自动生效",
      };
    }

    return {
      title: `${name} · 分组说明`,
      summary:
        customMeta?.comment ||
        "暂未在「规则」页配置指向此分组的分流规则，可随时在「规则」页绑定目标域名或规则集。",
      sectionLabel: "当前命中",
      tags: ["暂未绑定分流规则"],
    };
  }

  const lower = name.toLowerCase();
  const hints: string[] = [];
  if (
    lower.includes("ai") ||
    lower.includes("openai") ||
    lower.includes("gpt") ||
    lower.includes("claude")
  ) {
    hints.push("ChatGPT / OpenAI", "Claude", "Google Gemini", "Copilot");
  } else if (
    lower.includes("youtube") ||
    lower.includes("流媒体") ||
    lower.includes("media") ||
    lower.includes("netflix") ||
    lower.includes("disney") ||
    lower.includes("tiktok")
  ) {
    hints.push("YouTube", "Netflix", "Disney+", "TikTok", "Spotify");
  } else if (
    lower.includes("telegram") ||
    lower.includes("电报") ||
    lower.includes("社交") ||
    lower.includes("twitter")
  ) {
    hints.push("Telegram", "Discord", "X (Twitter)");
  } else if (lower.includes("apple") || lower.includes("苹果")) {
    hints.push("Apple / iCloud", "App Store");
  } else if (
    lower.includes("microsoft") ||
    lower.includes("微软") ||
    lower.includes("onedrive")
  ) {
    hints.push("Microsoft", "OneDrive", "Bing / Copilot");
  } else if (lower.includes("github") || lower.includes("开发")) {
    hints.push("GitHub", "开源镜像与开发站点");
  } else if (
    lower.includes("steam") ||
    lower.includes("game") ||
    lower.includes("游戏")
  ) {
    hints.push("Steam", "Epic Games", "国际游戏服");
  } else if (
    lower.includes("广告") ||
    lower.includes("ad") ||
    lower.includes("reject")
  ) {
    hints.push("广告与隐私追踪拦截");
  } else if (lower.includes("google") || lower.includes("谷歌")) {
    hints.push("Google 搜索 / Gmail / Drive");
  } else if (
    lower.includes("auto") ||
    lower.includes("自动") ||
    lower.includes("测速")
  ) {
    hints.push("自动择优低延迟节点");
  } else if (
    lower.includes("fallback") ||
    lower.includes("故障") ||
    lower.includes("容灾")
  ) {
    hints.push("节点故障自动切换");
  } else if (
    lower.includes("全球") ||
    lower.includes("直连") ||
    lower.includes("direct")
  ) {
    hints.push("国内直连 / 局域网流量");
  } else if (
    lower.includes("漏网") ||
    lower.includes("兜底") ||
    lower.includes("final") ||
    lower.includes("proxy") ||
    lower.includes("节点选择")
  ) {
    hints.push("默认境外流量与兜底分流");
  }

  return {
    title: `${name} · 订阅内置分组`,
    summary: "当前为单订阅模式，此分组由订阅源自带的分流规则驱动。",
    sectionLabel: hints.length > 0 ? "常见对应平台 / 场景" : "分组信息",
    tags:
      hints.length > 0
        ? hints
        : [
            `策略类型：${formatGroupTypePill(group.groupType)}`,
            `包含 ${group.nodes.length} 个节点`,
          ],
  };
}

interface PointerDragState {
  id: string;
  name: string;
  startX: number;
  startY: number;
  x: number;
  y: number;
  active: boolean;
}

export function ProxiesView({
  proxies,
  urlTestInterval,
  subscriptions,
  customGroups,
  rules,
  useClientRules,
  activeSingleSubId,
  running,
  windowVisible = true,
  runtimeMode,
  connections,
  traffic,
  onGlobeActiveChange,
  searchQuery,
  onCopyText, testingNodes,
  groupTestProgress,
  healthTestProgress,
  onSelectProxy,
  onTestGroup,
  onTestSingle,
  onTestAllHealth,
  onCreateGroup,
  onEditGroup,
  onReorderGroups,
  onReorderSingleGroups,
  onGoSubscriptions,
  onProbeNode,
  onKeepFilteredNode,
  keepingFilteredNodes,
}: ProxiesViewProps) {
  const [subView, setSubView] = useState<ProxiesSubView>("groups");
  const [filteredPanelOpen, setFilteredPanelOpen] = useState(false);

  useEffect(() => {
    onGlobeActiveChange?.(subView === "radar");
    return () => onGlobeActiveChange?.(false);
  }, [subView, onGlobeActiveChange]);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [regionByGroup, setRegionByGroup] = useState<Record<string, string>>({});
  const [subFilterByGroup, setSubFilterByGroup] = useState<Record<string, string>>({});
  const [drag, setDrag] = useState<PointerDragState | null>(null);
  const [dropTarget, setDropTarget] = useState<{
    id: string;
    pos: "before" | "after";
  } | null>(null);

  const listRef = useRef<HTMLDivElement>(null);
  const customGroupsRef = useRef(customGroups);
  customGroupsRef.current = customGroups;
  const liveGroupsRef = useRef(proxies.groups);
  liveGroupsRef.current = proxies.groups;
  const useClientRulesRef = useRef(useClientRules);
  useClientRulesRef.current = useClientRules;
  const effectiveSingleSubId =
    subscriptions.find((s) => s.id === activeSingleSubId)?.id ||
    subscriptions.find((s) => s.enabled)?.id ||
    subscriptions[0]?.id ||
    "";
  const effectiveSingleSubIdRef = useRef(effectiveSingleSubId);
  effectiveSingleSubIdRef.current = effectiveSingleSubId;
  const dropTargetRef = useRef(dropTarget);
  dropTargetRef.current = dropTarget;
  const dragRef = useRef(drag);
  dragRef.current = drag;

  const hasEnabledSubs = useClientRules
    ? subscriptions.some((s) => s.enabled)
    : subscriptions.length > 0;

  const customGroupByName = useMemo(
    () => new Map(customGroups.map((g) => [g.name, g])),
    [customGroups]
  );

  const isExpanded = (name: string, idx: number) =>
    name in expanded ? expanded[name] : idx === 0;

  const onReorderGroupsRef = useRef(onReorderGroups);
  onReorderGroupsRef.current = onReorderGroups;
  const onReorderSingleGroupsRef = useRef(onReorderSingleGroups);
  onReorderSingleGroupsRef.current = onReorderSingleGroups;

  useEffect(() => {
    if (!drag) return;

    const handleMove = (e: PointerEvent) => {
      const cur = dragRef.current;
      if (!cur) return;
      const dx = e.clientX - cur.startX;
      const dy = e.clientY - cur.startY;
      const active = cur.active || Math.hypot(dx, dy) > 4;
      setDrag({ ...cur, x: e.clientX, y: e.clientY, active });

      if (!active || !listRef.current) return;
      const nodes = listRef.current.querySelectorAll<HTMLElement>("[data-proxy-sort-id]");
      let best: { id: string; pos: "before" | "after"; dist: number } | null = null;
      for (const el of Array.from(nodes)) {
        const gid = el.getAttribute("data-proxy-sort-id");
        if (!gid || gid === cur.id) continue;
        const rect = el.getBoundingClientRect();
        const mid = rect.top + rect.height / 2;
        if (e.clientY >= rect.top - 12 && e.clientY <= rect.bottom + 12) {
          const pos: "before" | "after" = e.clientY < mid ? "before" : "after";
          const dist = Math.abs(e.clientY - mid);
          if (!best || dist < best.dist) {
            best = { id: gid, pos, dist };
          }
        }
      }
      setDropTarget(best ? { id: best.id, pos: best.pos } : null);
    };

    const handleUp = () => {
      const cur = dragRef.current;
      const target = dropTargetRef.current;
      if (cur?.active && target && target.id !== cur.id) {
        if (useClientRulesRef.current) {
          const ids = customGroupsRef.current.map((g) => g.id);
          const fromIdx = ids.indexOf(cur.id);
          if (fromIdx >= 0) {
            const copy = [...ids];
            const [moved] = copy.splice(fromIdx, 1);
            const toIdx = copy.indexOf(target.id);
            if (toIdx >= 0) {
              copy.splice(target.pos === "before" ? toIdx : toIdx + 1, 0, moved);
              if (copy.some((v, i) => v !== ids[i])) {
                onReorderGroupsRef.current(copy);
              }
            }
          }
        } else if (effectiveSingleSubIdRef.current) {
          const names = liveGroupsRef.current
            .map((g) => g.name)
            .filter((n) => n !== "GLOBAL");
          const fromIdx = names.indexOf(cur.id);
          if (fromIdx >= 0) {
            const copy = [...names];
            const [moved] = copy.splice(fromIdx, 1);
            const toIdx = copy.indexOf(target.id);
            if (toIdx >= 0) {
              copy.splice(target.pos === "before" ? toIdx : toIdx + 1, 0, moved);
              if (copy.some((v, i) => v !== names[i])) {
                onReorderSingleGroupsRef.current(
                  effectiveSingleSubIdRef.current,
                  copy
                );
              }
            }
          }
        }
      }
      setDrag(null);
      setDropTarget(null);
    };

    window.addEventListener("pointermove", handleMove);
    window.addEventListener("pointerup", handleUp);
    window.addEventListener("pointercancel", handleUp);
    return () => {
      window.removeEventListener("pointermove", handleMove);
      window.removeEventListener("pointerup", handleUp);
      window.removeEventListener("pointercancel", handleUp);
    };
  }, [Boolean(drag)]);

  const allExpanded =
    proxies.groups.length > 0 &&
    proxies.groups.every((g, idx) => isExpanded(g.name, idx));

  const toggleAllGroups = (expand: boolean) => {
    const next: Record<string, boolean> = {};
    for (const g of proxies.groups) next[g.name] = expand;
    setExpanded(next);
  };

  const menu = useNodeMenu(running, testingNodes, onTestSingle, onSelectProxy, onCopyText, onProbeNode, proxies);
  return (
    <div className="workspace-inner" ref={listRef}>
      {menu.content}
      {/* Unified Proxies Sub-View Bar: Strategy Groups | Global Node Radar */}
      <section aria-label="代理视图切换与操作" className="card proxies-util-bar">
        <div className="proxies-util-left">
          <SlidingTabs
            activeKey={subView}
            role="tablist"
            aria-label="代理视图模式"
            className="seg-tabs"
          >
            <button
              type="button"
              role="tab"
              aria-selected={subView === "groups"}
              className={`seg-btn ${subView === "groups" ? "active-blue" : ""}`}
              onClick={() => setSubView("groups")}
            >
              <Globe2 size={14} />
              <span>策略分组</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={subView === "radar"}
              className={`seg-btn ${subView === "radar" ? "active-blue" : ""}`}
              onClick={() => setSubView("radar")}
            >
              <Activity size={14} />
              <span>全球节点雷达</span>
            </button>
          </SlidingTabs>

          {subView === "groups" && proxies.groups.length > 0 && (
            <div className="proxies-util-meta">
              <span className="badge badge-neutral mono">
                {proxies.groups.length} 个策略组
              </span>
              <span className="badge badge-neutral mono">
                {proxies.totalNodes} 节点
              </span>
              {healthTestProgress ? (
                <span className="badge badge-primary mono" role="status" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                  <Loader2 size={12} className="is-spinning" />
                  <span>全局测速 {healthTestProgress.done}/{healthTestProgress.total}</span>
                </span>
              ) : (
                <span className="proxies-drag-hint">按住左侧手柄拖拽排序</span>
              )}
            </div>
          )}
        </div>

        {subView === "groups" && (
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            {useClientRules && (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={onCreateGroup}
              >
                <FolderPlus size={14} style={{ color: "var(--primary)" }} />
                <span>新建分组</span>
              </button>
            )}
            {proxies.groups.length > 1 && (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => toggleAllGroups(!allExpanded)}
              >
                {allExpanded ? "全部收起" : "全部展开"}
              </button>
            )}
          </div>
        )}
      </section>

      {subView === "radar" ? (
        <ChunkErrorBoundary>
          <Suspense
            fallback={
              <section className="card" style={{ padding: 48, display: "flex", alignItems: "center", justifyContent: "center", gap: 8, color: "var(--text-sub)" }}>
                <Loader2 size={16} className="is-spinning" />
                <span>正在加载全球节点雷达…</span>
              </section>
            }
          >
            <GlobeView
            proxies={proxies}
            subscriptions={subscriptions}
            running={running}
            windowVisible={windowVisible}
            runtimeMode={runtimeMode}
            connections={connections}
            traffic={traffic}
            searchQuery={searchQuery}
            testingNodes={testingNodes}
            healthTestProgress={healthTestProgress}
            onTestAllHealth={onTestAllHealth}
            onSelectProxy={onSelectProxy}
            onTestSingle={onTestSingle}
            onProbeNode={onProbeNode}
            onGoSubscriptions={onGoSubscriptions}
          />
          </Suspense>
        </ChunkErrorBoundary>
      ) : !hasEnabledSubs || proxies.groups.length === 0 ? (
        <section className="card empty-state-box">
          <span className="empty-state-icon">
            <Rss size={22} />
          </span>
          <div style={{ fontWeight: 600, fontSize: 15, color: "var(--text)" }}>
            {subscriptions.length === 0
              ? "尚未导入任何订阅配置"
              : "当前没有已启用的订阅"}
          </div>
          <div style={{ fontSize: 13 }}>
            {subscriptions.length === 0
              ? "未导入订阅时不会生成空代理组；请先前往「订阅」页导入订阅链接或上传本地 YAML 文件。"
              : "请在「订阅」页启用至少一个订阅，策略分组与节点列表将自动加载。"}
          </div>
          <button
            type="button"
            className="btn btn-primary"
            style={{ marginTop: 4 }}
            onClick={onGoSubscriptions}
          >
            前往「订阅」页管理
          </button>
        </section>
      ) : (
        proxies.groups.map((group, idx) => {
          const open = isExpanded(group.name, idx);
          const rawRegion = regionByGroup[group.name] || "ALL";
          const subFilter = subFilterByGroup[group.name] || "__all__";
          const q = searchQuery.trim().toLowerCase();

          // Collect distinct subscription sources present in this group
          const sourceMap = new Map<string, { label: string; count: number }>();
          let builtinCount = 0;
          for (const n of group.nodes) {
            const skey = getNodeSourceKey(n);
            const slabel = getNodeSourceLabel(n);
            if (skey && slabel) {
              const cur = sourceMap.get(skey);
              if (cur) cur.count += 1;
              else sourceMap.set(skey, { label: slabel, count: 1 });
            } else {
              builtinCount += 1;
            }
          }
          const subOptions: SelectOption[] = [
            { value: "__all__", label: `全部订阅 (${group.nodes.length})` },
            ...Array.from(sourceMap.entries()).map(([k, v]) => ({
              value: k,
              label: `${v.label} (${v.count})`,
            })),
          ];
          if (sourceMap.size >= 1 && builtinCount > 0) {
            subOptions.push({
              value: "__builtin__",
              label: `策略与直连 (${builtinCount})`,
            });
          }
          const showSubFilter =
            sourceMap.size >= 2 ||
            (useClientRules && sourceMap.size >= 1 && builtinCount > 0);
          const activeSubFilter = subOptions.some((o) => o.value === subFilter)
            ? subFilter
            : "__all__";

          const subMatchedNodes = group.nodes.filter((n) => {
            if (activeSubFilter === "__all__") return true;
            const skey = getNodeSourceKey(n);
            return activeSubFilter === "__builtin__"
              ? skey === null
              : skey === activeSubFilter;
          });

          // Dynamic regions computed via unified geoNodes.ts detector
          const regionCounts = new Map<
            string,
            { spec: GeoRegionSpec; count: number }
          >();
          const nodeRegionMap = new Map<string, GeoRegionSpec | null>();
          for (const n of subMatchedNodes) {
            const spec = detectNodeGeoRegion(n.name);
            nodeRegionMap.set(n.name, spec);
            if (spec) {
              const cur = regionCounts.get(spec.code);
              if (cur) cur.count += 1;
              else regionCounts.set(spec.code, { spec, count: 1 });
            }
          }
          const regionTabs = Array.from(regionCounts.values())
            .sort((a, b) => b.count - a.count)
            .slice(0, 7);
          const activeRegionCode =
            rawRegion !== "ALL" && regionCounts.has(rawRegion)
              ? rawRegion
              : "ALL";

          const filteredNodes = subMatchedNodes.filter((n) => {
            const spec = nodeRegionMap.get(n.name) ?? null;
            if (activeRegionCode !== "ALL" && spec?.code !== activeRegionCode) {
              return false;
            }
            if (q) {
              const hay = [
                n.name,
                n.nodeType,
                n.subscriptionName || "",
                spec?.nameZh || "",
                spec?.nameEn || "",
                spec?.code || "",
              ]
                .join(" ")
                .toLowerCase();
              if (!hay.includes(q)) return false;
            }
            return true;
          });

          const isFiltered =
            activeRegionCode !== "ALL" ||
            activeSubFilter !== "__all__" ||
            q.length > 0;

          const currentNode = group.nodes.find((n) => n.name === group.now);
          const isAuto =
            group.groupType === "URLTest" || group.groupType === "Fallback";
          const customMeta = useClientRules
            ? customGroupByName.get(group.name)
            : undefined;
          const hitInfo = buildGroupHitInfo(
            group,
            customMeta,
            rules,
            customGroups,
            useClientRules
          );

          const sortableKey =
            group.name === "GLOBAL"
              ? undefined
              : useClientRules
                ? customMeta?.id
                : effectiveSingleSubId
                  ? group.name
                  : undefined;

          const isDraggingSelf = Boolean(
            drag?.active && sortableKey && drag.id === sortableKey
          );
          const insertCls =
            sortableKey && dropTarget?.id === sortableKey
              ? dropTarget.pos === "before"
                ? "drag-insert-before"
                : "drag-insert-after"
              : "";

          const progress = groupTestProgress[group.name];
          const isTestingThisGroup = Boolean(progress);

          return (
            <section
              key={group.name}
              aria-label={`${group.name} 策略组`}
              data-proxy-sort-id={sortableKey}
              className={`card group-accordion ${isDraggingSelf ? "dragging-source" : ""} ${insertCls}`}
            >
              {/* Row 1: Single-line Accordion Header */}
              <div className={`group-accordion-head ${open ? "expanded" : ""}`}>
                <div className="group-head-left">
                  {sortableKey && (
                    <span
                      className="drag-handle"
                      title="按住拖拽调整策略组排序"
                      onPointerDown={(e) => {
                        if (e.button !== 0) return;
                        e.preventDefault();
                        setDrag({
                          id: sortableKey,
                          name: group.name,
                          startX: e.clientX,
                          startY: e.clientY,
                          x: e.clientX,
                          y: e.clientY,
                          active: false,
                        });
                      }}
                    >
                      <GripVertical size={15} />
                    </span>
                  )}

                  <button
                    type="button"
                    aria-expanded={open}
                    className="group-accordion-toggle"
                    onClick={() =>
                      setExpanded((prev) => ({ ...prev, [group.name]: !open }))
                    }
                  >
                    <ChevronDown
                      size={17}
                      className={`group-chevron ${open ? "" : "collapsed"}`}
                    />
                    <span className="section-title">{group.name}</span>
                    <span className="badge badge-neutral">
                      {formatGroupTypePill(group.groupType, customMeta?.interval || urlTestInterval)}
                    </span>
                    {(customMeta?.id === "grp-final" || group.name === "Final 兜底") && (
                      <span
                        className="badge badge-primary"
                        title="全局未命中规则时的默认兜底分组 (MATCH)"
                      >
                        MATCH 兜底
                      </span>
                    )}
                    {customMeta?.selectedNodes && customMeta.selectedNodes.length > 0 && (
                      <span
                        className="badge badge-primary mono"
                        title={`该分组已手动指定 ${customMeta.selectedNodes.length} 个节点`}
                      >
                        指定 {customMeta.selectedNodes.length} 节点
                      </span>
                    )}
                  </button>

                  <HelpTip
                    title={hitInfo.title}
                    summary={hitInfo.summary}
                    sectionLabel={hitInfo.sectionLabel}
                    tags={hitInfo.tags}
                    note={hitInfo.extraNote}
                    ariaLabel={`${group.name} 命中平台说明`}
                  />

                  <span
                    style={{ color: "var(--text-muted)", opacity: 0.45, flexShrink: 0 }}
                    aria-hidden="true"
                  >
                    ·
                  </span>

                  <span
                    className="group-head-outbound"
                    onClick={() =>
                      setExpanded((prev) => ({ ...prev, [group.name]: !open }))
                    }
                    title={
                      group.resolvedNow && group.resolvedNow !== group.now
                        ? `${group.now} ▸ ${group.resolvedNow}`
                        : group.now || "—"
                    }
                  >
                    <span style={{ color: "var(--text-sub)", flexShrink: 0 }}>
                      {isAuto ? "当前优选：" : "当前出站："}
                    </span>
                    {(() => {
                      const p = splitNodePrefix(group.now || "—");
                      const resolvedLeaf =
                        group.resolvedNow && group.resolvedNow !== group.now
                          ? splitNodePrefix(group.resolvedNow)
                          : null;
                      return (
                        <>
                          <strong className="group-head-outbound-name">
                            {resolvedLeaf ? resolvedLeaf.label : p.label}
                          </strong>
                          {resolvedLeaf ? (
                            <span className="group-head-outbound-src">
                              ({p.label})
                            </span>
                          ) : (
                            p.source && (
                              <span className="group-head-outbound-src">
                                ({p.source})
                              </span>
                            )
                          )}
                        </>
                      );
                    })()}
                  </span>
                </div>

                <div className="group-head-right">
                  {progress ? (
                    <span className="badge badge-primary mono">
                      <Loader2 size={11} className="is-spinning" />
                      测速 {progress.done}/{progress.total}
                    </span>
                  ) : (
                    currentNode?.delay &&
                    currentNode.delay > 0 && (
                      <span className={`${delayBadgeClass(currentNode.delay)} mono`}>
                        {currentNode.delay} ms
                      </span>
                    )
                  )}

                  <span className="group-head-count mono">
                    {open && isFiltered
                      ? `${filteredNodes.length} / ${group.nodes.length} 节点`
                      : `${group.nodes.length} 个节点`}
                  </span>

                  {useClientRules && customMeta && (
                    <button
                      type="button"
                      className="btn btn-secondary btn-icon"
                      onClick={(e) => {
                        e.stopPropagation();
                        onEditGroup(customMeta);
                      }}
                      title={`编辑策略分组 ${group.name}`}
                      aria-label={`编辑 ${group.name} 策略分组`}
                    >
                      <Pencil size={14} style={{ color: "var(--text-sub)" }} />
                    </button>
                  )}

                  <button
                    type="button"
                    className="btn btn-secondary btn-icon"
                    disabled={isTestingThisGroup}
                    onClick={(e) => {
                      e.stopPropagation();
                      if (!open) {
                        setExpanded((prev) => ({ ...prev, [group.name]: true }));
                      }
                      onTestGroup(
                        group.name,
                        open && isFiltered
                          ? filteredNodes.map((n) => n.name)
                          : undefined
                      );
                    }}
                    title={
                      open && isFiltered
                        ? `测试当前筛选出的 ${filteredNodes.length} 个节点`
                        : `测试 ${group.name} 全部节点延迟`
                    }
                    aria-label={`测试 ${group.name} 组延迟`}
                  >
                    {isTestingThisGroup ? (
                      <Loader2
                        size={15}
                        className="is-spinning"
                        style={{ color: "var(--primary)" }}
                      />
                    ) : (
                      <Zap size={15} style={{ color: "var(--primary)" }} />
                    )}
                  </button>
                </div>
              </div>

              {/* Row 2 & 3: Dedicated Filter Bar + Expanded Node Grid */}
              {open && (
                <>
                  {(regionTabs.length > 0 || showSubFilter) && (
                    <div className="group-filter-bar">
                      {regionTabs.length > 0 ? (
                        <SlidingTabs
                          activeKey={activeRegionCode}
                          syncKey={`${subMatchedNodes.length}-${regionTabs.length}`}
                          role="tablist"
                          aria-label="地区筛选"
                          className="seg-tabs"
                        >
                          <button
                            type="button"
                            role="tab"
                            aria-selected={activeRegionCode === "ALL"}
                            className={`seg-btn compact ${activeRegionCode === "ALL" ? "active-white" : ""}`}
                            onClick={() =>
                              setRegionByGroup((prev) => ({
                                ...prev,
                                [group.name]: "ALL",
                              }))
                            }
                          >
                            全部 ({subMatchedNodes.length})
                          </button>
                          {regionTabs.map(({ spec, count }) => (
                            <button
                              key={spec.code}
                              type="button"
                              role="tab"
                              aria-selected={activeRegionCode === spec.code}
                              className={`seg-btn compact ${activeRegionCode === spec.code ? "active-white" : ""}`}
                              title={`${spec.flag} ${spec.nameZh} (${count} 节点)`}
                              onClick={() =>
                                setRegionByGroup((prev) => ({
                                  ...prev,
                                  [group.name]: spec.code,
                                }))
                              }
                            >
                              {shortRegionLabel(spec)}
                            </button>
                          ))}
                        </SlidingTabs>
                      ) : (
                        <span className="mono" style={{ fontSize: 12, color: "var(--text-sub)" }}>
                          共 {subMatchedNodes.length} 个可选项
                        </span>
                      )}

                      {showSubFilter && (
                        <div className="group-filter-right">
                          <span className="group-filter-label">
                            <Rss size={13} />
                            订阅
                          </span>
                          <div style={{ minWidth: 168, maxWidth: 240 }}>
                            <SelectMenu
                              compact
                              ariaLabel={`${group.name} 订阅筛选`}
                              value={activeSubFilter}
                              options={subOptions}
                              onChange={(val) =>
                                setSubFilterByGroup((prev) => ({
                                  ...prev,
                                  [group.name]: val,
                                }))
                              }
                            />
                          </div>
                        </div>
                      )}
                    </div>
                  )}

                  <div className="proxy-node-scroll">
                    {filteredNodes.length === 0 ? (
                      <div
                        style={{
                          padding: "28px 8px",
                          textAlign: "center",
                          color: "var(--text-sub)",
                          fontSize: 13,
                        }}
                      >
                        当前地区或订阅筛选条件下无匹配节点
                      </div>
                    ) : (
                      <div className="node-grid-4">
                        {filteredNodes.map((node) => {
                          const selected = group.now === node.name;
                          const canSelect = group.groupType === "Selector";
                          const isTesting = testingNodes.has(node.name);
                          const parsed = splitNodePrefix(node.name);
                          const sourceLabel = node.subscriptionName || parsed.source;
                          const resolvedTarget = node.resolvedNode
                            ? splitNodePrefix(node.resolvedNode).label
                            : null;
                          const geo = nodeRegionMap.get(node.name);
                          const nodeTooltip = [
                            parsed.label,
                            `协议：${node.nodeType}`,
                            geo ? `地区：${geo.flag} ${geo.nameZh}` : null,
                            resolvedTarget ? `当前优选节点：${resolvedTarget}` : null,
                            sourceLabel ? `订阅来源：${sourceLabel}` : null,
                            isTesting
                              ? "状态：正在测速..."
                              : node.nodeType === "Direct"
                                ? "延迟：1 ms"
                                : node.delay && node.delay > 0
                                  ? `延迟：${node.delay} ms`
                                  : node.alive === false
                                    ? "状态：超时"
                                    : null,
                          ]
                            .filter(Boolean)
                            .join("\n");

                          const strategyItem = isStrategyNode(node.nodeType);

                          return (
                            <button
                              key={node.name}
                              type="button"
                              {...menu.bind(node, group.name, canSelect && !selected)}
                              className={`node-card ${selected ? "selected" : ""}`}
                              onClick={() => {
                                if (canSelect) onSelectProxy(group.name, node.name);
                                else onTestSingle(node.name);
                              }}
                              title={nodeTooltip}
                            >
                              <header className="node-card-head">
                                <span
                                  style={{
                                    display: "inline-flex",
                                    alignItems: "center",
                                    gap: 5,
                                    minWidth: 0,
                                    flex: 1,
                                  }}
                                >
                                  {strategyItem && (
                                    <span className="node-strategy-pill">策略</span>
                                  )}
                                  <span className="node-card-name">
                                    {parsed.label}
                                  </span>
                                </span>
                                <NodeDelayBadge
                                  node={node}
                                  testing={isTesting}
                                  running={running}
                                  onTest={onTestSingle}
                                />
                              </header>
                              <div className="node-card-foot">
                                <span
                                  style={{
                                    minWidth: 0,
                                    overflow: "hidden",
                                    textOverflow: "ellipsis",
                                    whiteSpace: "nowrap",
                                  }}
                                >
                                  {resolvedTarget
                                    ? `${node.nodeType} · ${resolvedTarget}`
                                    : sourceLabel
                                      ? `${node.nodeType} · ${sourceLabel}`
                                      : node.nodeType}
                                </span>
                                <span
                                  style={{
                                    display: "inline-flex",
                                    alignItems: "center",
                                    gap: 6,
                                    flexShrink: 0,
                                  }}
                                >
                                  {!strategyItem &&
                                    node.nodeType !== "Direct" &&
                                    node.nodeType !== "Reject" &&
                                    node.nodeType !== "RejectDrop" &&
                                    onProbeNode &&
                                    running && (
                                      <span
                                        role="button"
                                        tabIndex={0}
                                        className="node-probe-trigger"
                                        title="检测该节点真实出口 IP 与 AI / 流媒体解锁"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          onProbeNode(node.name);
                                        }}
                                        onKeyDown={(e) => {
                                          if (e.key === "Enter" || e.key === " ") {
                                            e.preventDefault();
                                            e.stopPropagation();
                                            onProbeNode(node.name);
                                          }
                                        }}
                                      >
                                        <ShieldCheck size={12} />
                                      </span>
                                    )}
                                  {selected && (
                                    <span
                                      className="mono"
                                      style={{
                                        fontSize: 11,
                                        color: "var(--on-primary-tint)",
                                      }}
                                    >
                                      当前
                                    </span>
                                  )}
                                </span>
                              </div>
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </>
              )}
            </section>
          );
        })
      )}

      {/* Collapsible preview of auto-filtered info / custom-excluded nodes */}
      {subView === "groups" && (proxies.filteredNodes?.length ?? 0) > 0 && (
        <section aria-label="已自动过滤节点" className="card" style={{ padding: "10px 14px" }}>
          <button
            type="button"
            className="filtered-nodes-toggle"
            aria-expanded={filteredPanelOpen}
            style={{
              width: "100%",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              background: "transparent",
              border: "none",
              borderRadius: 6,
              padding: "2px 0",
              cursor: "pointer",
              color: "var(--text)",
              fontSize: 13,
              fontWeight: 600,
              textAlign: "left",
            }}
            onClick={() => setFilteredPanelOpen((v) => !v)}
          >
            <span style={{ display: "inline-flex", alignItems: "center", gap: 8, flexWrap: "wrap", minWidth: 0 }}>
              <Filter size={14} style={{ color: "var(--text-sub)", display: "block", flexShrink: 0 }} />
              <span>
                已自动过滤节点 <span className="mono">({proxies.filteredNodes!.length})</span>
              </span>
              <span style={{ fontSize: 11.5, fontWeight: 400, color: "var(--text-sub)" }}>
                点击展开核对，误杀节点可一键保留
              </span>
            </span>
            <ChevronDown
              size={15}
              style={{
                color: "var(--text-sub)",
                display: "block",
                flexShrink: 0,
                transform: filteredPanelOpen ? "rotate(180deg)" : "none",
                transition: "transform 0.16s ease",
              }}
            />
          </button>
          {filteredPanelOpen && (
            <div
              style={{
                marginTop: 10,
                display: "flex",
                flexDirection: "column",
                gap: 6,
                maxHeight: 280,
                overflowY: "auto",
              }}
            >
              {proxies.filteredNodes!.map((item) => {
                const keeping = keepingFilteredNodes?.has(item.name) ?? false;
                return (
                  <div
                    key={`${item.provider}-${item.name}`}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      padding: "7px 10px",
                      borderRadius: "var(--radius-sm)",
                      background: "var(--surface-tile)",
                      flexWrap: "wrap",
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, flex: 1, flexWrap: "wrap" }}>
                      <span className="mono" style={{ fontSize: 12.5, color: "var(--text)", overflowWrap: "anywhere" }}>
                        {item.name}
                      </span>
                      {item.provider && (
                        <span className="badge badge-neutral" style={{ fontSize: 11 }}>
                          {item.provider}
                        </span>
                      )}
                      <span className="badge badge-neutral" style={{ fontSize: 11, color: "var(--text-sub)" }}>
                        {item.reason}
                      </span>
                    </div>
                    {onKeepFilteredNode && (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        disabled={keeping}
                        title="将该节点加入强制保留列表并重载配置"
                        onClick={() => void onKeepFilteredNode(item.name)}
                      >
                        {keeping ? <Loader2 size={12} className="is-spinning" /> : <RotateCcw size={12} />}
                        <span>{keeping ? "保留中…" : "保留"}</span>
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>
      )}

      {/* Sleek 1x custom floating drag pill */}
      {drag?.active &&
        createPortal(
          <div
            className="drag-ghost-pill"
            style={{ left: drag.x + 14, top: drag.y - 16 }}
          >
            <GripVertical size={14} style={{ color: "var(--primary)" }} />
            <span>{drag.name}</span>
          </div>,
          document.body
        )}
    </div>
  );
}
