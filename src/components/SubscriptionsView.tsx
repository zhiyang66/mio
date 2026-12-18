import { SubscriptionSummary } from "./SubscriptionSummary";
import { useMemo, useState } from "react";
import {
  ArrowRight,
  ChevronDown,
  ChevronUp,
  Code2,
  Copy,
  Download,
  FolderOpen,
  GitFork,
  Globe2,
  Laptop,
  Link2,
  Loader2,
  Pencil,
  Plus,
  RefreshCw,
  Route,
  Rss,
  Server,
  ShieldCheck,
  Sparkles,
  Trash2,
  Zap,
} from "lucide-react";
import { formatBytes, formatExpireDetail, maskUrl } from "../lib/format";
import {
  buildSubscriptionUpdateProxyOptions,
  isProxyGroupTarget,
  normalizeUpdateProxyValue,
  splitNodePrefix,
  withSavedUpdateProxyOption,
} from "../lib/proxyNodes";
import type {
  CustomNode,
  ProxiesOverview,
  Subscription,
  SubscriptionTrafficInfo,
} from "../types";
import type { ChainPresetKind } from "./CustomNodeModal";
import { HelpTip } from "./HelpTip";
import { SelectMenu } from "./SelectMenu";
import { SlidingTabs } from "./SlidingTabs";

interface SubscriptionsViewProps {
  subscriptions: Subscription[];
  customNodes?: CustomNode[];
  proxies: ProxiesOverview;
  testingNodes: Set<string>;
  healthTestProgress: { done: number; total: number } | null;
  onTestSingle: (name: string) => void;
  changes?: import("../types").AppConfig["subscriptionChanges"];
  providerCounts: Record<string, number>;
  subscriptionInfos?: Record<string, SubscriptionTrafficInfo>;
  useClientRules: boolean;
  activeSingleSubId?: string | null;
  running?: boolean;
  searchQuery: string;
  refreshing: boolean;
  refreshingSubId: string | null;
  onImportUrl: (url: string, updateProxy?: string | null) => Promise<boolean>;
  onOpenLocalImport: () => void;
  onRefreshAll: () => void;
  onRefreshOne: (id: string) => void;
  onSetUpdateProxy: (id: string, updateProxy: string | null) => void;
  onToggleMultiSub: (id: string, enabled: boolean) => void;
  onActivateSingleSub: (id: string) => void;
  onEditYaml: (sub: Subscription) => void;
  onRequestDelete: (sub: Subscription) => void;
  onCopyUrl?: (url: string, name: string) => void;
  onOpenAddCustomNode?: (preset?: ChainPresetKind) => void;
  onEditCustomNode?: (node: CustomNode) => void;
  onToggleCustomNode?: (id: string, enabled: boolean) => void;
  onDeleteCustomNode?: (node: CustomNode) => void;
  onProbeNode?: (nodeName: string) => void;
}

const CHAIN_GUIDE_STORAGE_KEY = "mio:chain-guide-collapsed";

export function SubscriptionsView({
  subscriptions,
  customNodes = [],
  proxies,
  testingNodes,
  healthTestProgress,
  onTestSingle,
  changes, providerCounts,
  subscriptionInfos = {},
  useClientRules,
  activeSingleSubId,
  running = false,
  searchQuery,
  refreshing,
  refreshingSubId,
  onImportUrl,
  onOpenLocalImport,
  onRefreshAll,
  onRefreshOne,
  onSetUpdateProxy,
  onToggleMultiSub,
  onActivateSingleSub,
  onEditYaml,
  onRequestDelete,
  onCopyUrl,
  onOpenAddCustomNode,
  onEditCustomNode,
  onToggleCustomNode,
  onDeleteCustomNode,
  onProbeNode,
}: SubscriptionsViewProps) {
  const [subTab, setSubTab] = useState<"subs" | "chain">("subs");
  const [urlInput, setUrlInput] = useState("");
  const [importUpdateProxy, setImportUpdateProxy] = useState("");
  const [importing, setImporting] = useState(false);

  const sharedUpdateProxyOptions = useMemo(
    () => buildSubscriptionUpdateProxyOptions(proxies),
    [proxies]
  );
  const importUpdateProxyOptions = useMemo(
    () => withSavedUpdateProxyOption(sharedUpdateProxyOptions, importUpdateProxy),
    [sharedUpdateProxyOptions, importUpdateProxy]
  );
  const [guideCollapsed, setGuideCollapsed] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem(CHAIN_GUIDE_STORAGE_KEY) === "1";
    } catch {
      return false;
    }
  });

  const toggleGuide = () => {
    setGuideCollapsed((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem(CHAIN_GUIDE_STORAGE_KEY, next ? "1" : "0");
      } catch {
        // ignore storage errors
      }
      return next;
    });
  };

  const effectiveSingleId =
    subscriptions.find((s) => s.id === activeSingleSubId)?.id ||
    subscriptions.find((s) => s.enabled)?.id ||
    subscriptions[0]?.id;

  const hasRefreshableSub = useClientRules
    ? subscriptions.some((s) => s.enabled && s.kind === "http")
    : subscriptions.some((s) => s.id === effectiveSingleId && s.kind === "http");

  const filtered = subscriptions.filter((s) => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return true;
    return (
      s.name.toLowerCase().includes(q) || s.url.toLowerCase().includes(q)
    );
  });

  const filteredCustomNodes = customNodes.filter((n) => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return true;
    return `${n.name} ${n.protocol} ${n.server} ${n.dialerProxy || ""} ${n.comment} ${n.targetGroups.join(" ")}`
      .toLowerCase()
      .includes(q);
  });

  const handleImport = async () => {
    const trimmed = urlInput.trim();
    if (!trimmed) return;
    setImporting(true);
    try {
      const ok = await onImportUrl(trimmed, importUpdateProxy.trim() || null);
      if (ok) setUrlInput("");
    } finally {
      setImporting(false);
    }
  };

  return (
    <div className="workspace-inner">
      {/* Top Sub-View Bar: Subscriptions | Custom & Chained Nodes */}
      <section aria-label="订阅与链式节点切换" className="card proxies-util-bar">
        <SlidingTabs
          activeKey={subTab}
          syncKey={`${subscriptions.length}-${customNodes.length}`}
          role="tablist"
          aria-label="订阅分区切换"
          className="seg-tabs"
        >
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "subs"}
            className={`seg-btn ${subTab === "subs" ? "active-blue" : ""}`}
            onClick={() => setSubTab("subs")}
          >
            <Rss size={14} />
            <span>订阅管理 ({subscriptions.length})</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "chain"}
            className={`seg-btn ${subTab === "chain" ? "active-blue" : ""}`}
            onClick={() => setSubTab("chain")}
          >
            <GitFork size={14} />
            <span>自建与链式节点 ({customNodes.length})</span>
          </button>
        </SlidingTabs>

        {healthTestProgress && (
          <span className="badge badge-primary mono" role="status" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
            <Loader2 size={12} className="is-spinning" />
            <span>全局测速 {healthTestProgress.done}/{healthTestProgress.total}</span>
          </span>
        )}

        {subTab === "chain" && onOpenAddCustomNode && (
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={toggleGuide}
            >
              {guideCollapsed ? <ChevronDown size={13} /> : <ChevronUp size={13} />}
              <span>{guideCollapsed ? "查看链式代理图解" : "收起图解说明"}</span>
            </button>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => onOpenAddCustomNode(null)}
            >
              <Plus size={14} />
              <span>新增链式 / 自建节点</span>
            </button>
          </div>
        )}
      </section>

      {subTab === "subs" ? (
        <>
          {/* Section 1: Import Subscription Bar (Stitch 03_subscriptions exact) */}
          <section aria-label="导入与更新订阅" className="card sub-import-bar">
        <label
          style={{
            flex: "1 1 240px",
            minWidth: "min(240px, 100%)",
            position: "relative",
            display: "flex",
            alignItems: "center",
          }}
        >
          <Link2
            size={16}
            style={{
              position: "absolute",
              left: 12,
              color: "var(--text-sub)",
              pointerEvents: "none",
            }}
          />
          <input
            type="url"
            className="input"
            style={{ width: "100%", paddingLeft: 36 }}
            value={urlInput}
            onChange={(e) => setUrlInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void handleImport();
            }}
            placeholder="输入订阅链接 (支持 Clash / Mihomo YAML 配置文件)..."
          />
        </label>

        <div className="sub-import-proxy" title="指定导入与后续更新此订阅所用的网络通道；若选择代理组，将自动挨个轮询组内节点直到拉取成功">
          <SelectMenu
            ariaLabel="导入订阅所用更新通道"
            value={importUpdateProxy}
            options={importUpdateProxyOptions}
            onChange={setImportUpdateProxy}
            searchable
            searchPlaceholder="搜索代理组或节点..."
          />
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-primary"
            disabled={importing || !urlInput.trim()}
            onClick={() => void handleImport()}
          >
            <Download size={15} />
            <span>
              {importing
                ? isProxyGroupTarget(proxies, importUpdateProxy)
                  ? "轮询导入中..."
                  : "导入中..."
                : "导入订阅"}
            </span>
          </button>

          <button
            type="button"
            className="btn btn-secondary"
            onClick={onOpenLocalImport}
          >
            <FolderOpen size={15} style={{ color: "var(--text-sub)" }} />
            <span>本地配置</span>
          </button>

          <button
            type="button"
            className="btn btn-secondary"
            disabled={refreshing || !hasRefreshableSub}
            onClick={onRefreshAll}
            title={hasRefreshableSub ? "刷新当前已启用的远程订阅" : "暂无可刷新的已启用远程订阅"}
          >
            <RefreshCw
              size={15}
              className={refreshing ? "is-spinning" : ""}
              style={{ color: "var(--primary)" }}
            />
            <span>全部更新</span>
          </button>
        </div>
      </section>

      {/* Section 2: 2-Column Subscription Cards Grid */}
      {filtered.length === 0 ? (
        <section className="card empty-state-box">
          <span className="empty-state-icon">
            <Rss size={22} />
          </span>
          <div style={{ fontWeight: 600, fontSize: 15, color: "var(--text)" }}>
            {subscriptions.length === 0 ? "尚未导入任何订阅" : "没有匹配的订阅配置"}
          </div>
          <div style={{ fontSize: 13 }}>
            在上方输入 Clash / Mihomo 订阅链接点击「导入订阅」，或点击「本地配置」上传本地 YAML 文件
          </div>
          <button
            type="button"
            className="btn btn-primary"
            style={{ marginTop: 4 }}
            onClick={onOpenLocalImport}
          >
            <FolderOpen size={15} />
            <span>上传本地 YAML 配置</span>
          </button>
        </section>
      ) : (
        <section aria-label="订阅列表" className="sub-grid">
          {filtered.map((sub) => {
            const isActive = useClientRules
              ? sub.enabled
              : sub.id === effectiveSingleId;
            const nodeCount = providerCounts[sub.id] ?? 0;
            const info = subscriptionInfos[sub.id] ?? sub.trafficInfo ?? undefined;
            const usedBytes = info ? info.upload + info.download : 0;
            const totalBytes = info?.total ?? 0;
            const hasQuota = totalBytes > 0;
            const remainingBytes = hasQuota
              ? Math.max(0, totalBytes - usedBytes)
              : typeof info?.remainingBytes === "number"
                ? Math.max(0, info.remainingBytes)
                : 0;
            const hasRemainingOnly =
              !hasQuota && typeof info?.remainingBytes === "number";
            const hasUsedUnlimited = !hasQuota && !hasRemainingOnly && usedBytes > 0;
            const hasExpire = Boolean(info && info.expire > 0);
            const hasAnyTraffic = hasQuota || hasRemainingOnly || hasUsedUnlimited || hasExpire;
            const usedPct = hasQuota
              ? Math.min(100, Number(((usedBytes / totalBytes) * 100).toFixed(1)))
              : 0;
            const expireMeta = info ? formatExpireDetail(info.expire) : null;
            const trafficTooltip = info
              ? [
                  info.upload > 0 ? `已上传：${formatBytes(info.upload)}` : null,
                  info.download > 0 ? `已下载：${formatBytes(info.download)}` : null,
                  hasQuota ? `套餐总量：${formatBytes(totalBytes)}` : null,
                  hasQuota || hasRemainingOnly
                    ? `剩余可用：${formatBytes(remainingBytes)}`
                    : null,
                  expireMeta ? `有效期：${expireMeta.text}` : null,
                ]
                  .filter(Boolean)
                  .join("\n")
              : undefined;
            const intervalHours = Math.max(1, Math.round(sub.interval / 3600));
            const barPct = hasQuota
              ? Math.max(2, usedPct)
              : nodeCount > 0
                ? Math.min(100, Math.max(18, nodeCount * 2))
                : isActive
                  ? 25
                  : 8;
            const pctTone =
              usedPct >= 95 ? "danger" : usedPct >= 80 ? "warn" : "normal";

            return (
              <article
                key={sub.id}
                style={{ minWidth: 0 }}
                className={`card sub-card ${isActive ? "active" : ""}`}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                  <header
                    style={{
                      display: "flex",
                      alignItems: "flex-start",
                      justifyContent: "space-between",
                      gap: 12,
                    }}
                  >
                    <div
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 3,
                        minWidth: 0,
                        flex: 1,
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 8,
                          flexWrap: "wrap",
                        }}
                      >
                        <h2
                          style={{
                            margin: 0,
                            fontSize: 18,
                            fontWeight: 600,
                            lineHeight: "26px",
                            color: "var(--text)",
                          }}
                        >
                          {sub.name}
                        </h2>
                        {isActive && (
                          <span className="badge badge-success">
                            {useClientRules ? "已启用" : "使用中"}
                          </span>
                        )}
                        {sub.kind === "file" && (
                          <span className="badge badge-neutral">本地文件</span>
                        )}
                        {sub.role === "backup" && (
                          <span className="badge badge-primary">备用池</span>
                        )}
                      </div>
                      <p
                        className="mono"
                        style={{
                          margin: 0,
                          fontSize: 11,
                          color: "var(--text-sub)",
                          whiteSpace: "nowrap",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                        }}
                        title={sub.url}
                      >
                        {maskUrl(sub.url)}
                      </p>
                    </div>

                    <span
                      className={`tag-square mono ${
                        isActive ? "badge-white-outline" : "badge-neutral"
                      }`}
                      style={{ flexShrink: 0 }}
                    >
                      {nodeCount > 0 ? `${nodeCount} 节点` : "待加载"}
                    </span>
                  </header>

                  <SubscriptionSummary id={sub.id} change={changes?.[sub.id]} running={running}
                    proxies={proxies} testing={testingNodes} single={!useClientRules && isActive} />
                  {/* Subscription Traffic & Metadata Inset Box */}
                  {sub.kind === "file" && !hasAnyTraffic ? (
                    <div className="sub-inset-box">
                      <div className="summary-row">
                        <span style={{ fontSize: 13, color: "var(--text-sub)" }}>
                          配置类型：
                          <strong style={{ color: "var(--text)", fontWeight: 600 }}>
                            本地自定义 YAML
                          </strong>
                        </span>
                        <span className="mono" style={{ fontSize: 11, color: "var(--text-sub)" }}>
                          {sub.role === "backup" ? "备用订阅" : "主力订阅"}
                        </span>
                      </div>
                      <div className="summary-row" style={{ paddingTop: 2 }}>
                        <span style={{ fontSize: 11, color: "var(--text-sub)" }}>
                          未检测到流量配额信息
                        </span>
                        <span style={{ fontSize: 11, color: "var(--text-sub)" }}>
                          更新于 {sub.updatedAt || "刚刚"}
                        </span>
                      </div>
                    </div>
                  ) : (
                    <div className="sub-inset-box" title={trafficTooltip}>
                      <div className="summary-row">
                        <span style={{ fontSize: 13, color: "var(--text-sub)" }}>
                          {hasQuota ? (
                            <>
                              已用{" "}
                              <strong
                                className="mono"
                                style={{ color: "var(--text)", fontWeight: 600 }}
                              >
                                {formatBytes(usedBytes)}
                              </strong>{" "}
                              <span className="mono">/ {formatBytes(totalBytes)}</span>
                            </>
                          ) : hasRemainingOnly ? (
                            <>
                              剩余流量{" "}
                              <strong
                                className="mono"
                                style={{ color: "var(--text)", fontWeight: 600 }}
                              >
                                {formatBytes(remainingBytes)}
                              </strong>
                            </>
                          ) : hasUsedUnlimited ? (
                            <>
                              已用流量{" "}
                              <strong
                                className="mono"
                                style={{ color: "var(--text)", fontWeight: 600 }}
                              >
                                {formatBytes(usedBytes)}
                              </strong>{" "}
                              <span style={{ fontSize: 11.5 }}>(不限总量)</span>
                            </>
                          ) : (
                            <>
                              节点池状态{" "}
                              <strong
                                className="mono"
                                style={{ color: "var(--text)", fontWeight: 600 }}
                              >
                                {nodeCount > 0
                                  ? `${nodeCount} 个节点`
                                  : isActive
                                    ? "待加载"
                                    : "未启用"}
                              </strong>
                            </>
                          )}
                        </span>
                        <div className="sub-traffic-right">
                          {hasQuota && (
                            <span
                              className={`sub-remaining-pill mono ${pctTone !== "normal" ? pctTone : ""}`}
                            >
                              剩 {formatBytes(remainingBytes)}
                            </span>
                          )}
                          <span
                            className="mono"
                            style={{
                              fontSize: 11,
                              fontWeight: 600,
                              color:
                                hasQuota && pctTone === "danger"
                                  ? "var(--error-fg)"
                                  : hasQuota && pctTone === "warn"
                                    ? "var(--warning-fg)"
                                    : "var(--primary)",
                            }}
                          >
                            {hasQuota
                              ? `${usedPct}%`
                              : sub.kind === "file"
                                ? "本地"
                                : sub.role === "backup"
                                  ? "备用"
                                  : "主力"}
                          </span>
                        </div>
                      </div>
                      {(hasQuota || (!hasRemainingOnly && !hasUsedUnlimited && sub.kind === "http")) && (
                        <div className="progress-track lg">
                          <div
                            className={`progress-fill ${
                              hasQuota && pctTone === "danger"
                                ? "danger"
                                : hasQuota && pctTone === "warn"
                                  ? "warn"
                                  : ""
                            }`}
                            style={{ width: `${barPct}%` }}
                          />
                        </div>
                      )}
                      <div className="summary-row" style={{ paddingTop: 2 }}>
                        <span
                          className={`sub-expire-text ${expireMeta && expireMeta.tone !== "normal" ? expireMeta.tone : ""}`}
                        >
                          {hasAnyTraffic && expireMeta
                            ? expireMeta.text
                            : isActive
                              ? "参与节点池调度"
                              : "已暂停节点池调度"}
                        </span>
                        <span style={{ fontSize: 11, color: "var(--text-sub)" }}>
                          更新于 {sub.updatedAt || "刚刚"}
                          {sub.kind === "http"
                            ? ` · ${sub.interval > 0 ? `自动 ${intervalHours}h` : "手动"}`
                            : " · 本地 YAML"}
                        </span>
                      </div>
                    </div>
                  )}
                </div>

                {/* Per-subscription Update Proxy Selector (HTTP subs only) */}
                {sub.kind === "http" && (
                  <div className="sub-update-proxy-row">
                    <div className="sub-update-proxy-label">
                      <Route size={13} style={{ color: "var(--text-sub)", flexShrink: 0 }} />
                      <span>更新通道</span>
                      <HelpTip
                        title="订阅更新通道"
                        summary="可指定直连、单个节点或代理组用于拉取本订阅。选择代理组时，更新会按「当前活跃 → 低延迟优先」逐个轮询组内节点，直到拉取成功即停。"
                        note="全程复用隔离探测通道，不会切换或打断你当前的上网线路。"
                        ariaLabel="更新通道说明"
                      />
                      {isProxyGroupTarget(proxies, sub.updateProxy) && (
                        <span className="badge badge-primary" style={{ fontSize: 10.5, padding: "1px 6px" }}>
                          组内轮询
                        </span>
                      )}
                    </div>
                    <div className="sub-update-proxy-select">
                      <SelectMenu
                        compact
                        searchable
                        searchPlaceholder="搜索代理组或节点..."
                        ariaLabel={`${sub.name} 更新通道`}
                        value={normalizeUpdateProxyValue(sub.updateProxy)}
                        options={withSavedUpdateProxyOption(sharedUpdateProxyOptions, sub.updateProxy)}
                        onChange={(val) => onSetUpdateProxy(sub.id, val || null)}
                      />
                    </div>
                  </div>
                )}

                {/* Card Footer Actions */}
                <footer className="sub-card-foot">
                  <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                    {sub.kind === "http" && (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        disabled={refreshing || refreshingSubId === sub.id}
                        onClick={() => onRefreshOne(sub.id)}
                      >
                        <RefreshCw
                          size={14}
                          className={
                            refreshing || refreshingSubId === sub.id ? "is-spinning" : ""
                          }
                          style={{ color: "var(--primary)" }}
                        />
                        <span>
                          {refreshingSubId === sub.id
                            ? isProxyGroupTarget(proxies, sub.updateProxy)
                              ? "轮询更新中..."
                              : "更新中..."
                            : "更新"}
                        </span>
                      </button>
                    )}

                    {sub.kind === "http" && onCopyUrl && (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm btn-icon"
                        title="复制原始订阅链接"
                        aria-label={`复制 ${sub.name} 链接`}
                        onClick={() => onCopyUrl(sub.url, sub.name)}
                      >
                        <Copy size={13} style={{ color: "var(--text-sub)" }} />
                      </button>
                    )}

                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      onClick={() => onEditYaml(sub)}
                    >
                      <Code2 size={14} style={{ color: "var(--text-sub)" }} />
                      <span>编辑 YAML</span>
                    </button>

                    <button
                      type="button"
                      className="btn btn-outline-danger btn-sm"
                      onClick={() => onRequestDelete(sub)}
                    >
                      <Trash2 size={14} />
                      <span>删除</span>
                    </button>
                  </div>

                  {useClientRules ? (
                    <button
                      type="button"
                      className={
                        isActive
                          ? "btn btn-outline-danger btn-sm"
                          : "btn btn-tint btn-sm"
                      }
                      onClick={() => onToggleMultiSub(sub.id, !sub.enabled)}
                    >
                      {isActive ? "停用" : "启用"}
                    </button>
                  ) : isActive ? (
                    <button
                      type="button"
                      disabled
                      className="btn btn-sm"
                      style={{
                        background: "transparent",
                        color: "var(--on-primary-tint)",
                        opacity: 1,
                        cursor: "default",
                      }}
                    >
                      当前激活配置
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-tint btn-sm"
                      onClick={() => onActivateSingleSub(sub.id)}
                    >
                      切换使用
                    </button>
                  )}
                </footer>
              </article>
            );
          })}
        </section>
      )}
        </>
      ) : (
        <>
          {/* Beginner-friendly Chain Proxy Diagram & Guide — ONLY shown here when user opens Chain Proxy */}
          {!guideCollapsed && (
            <section aria-label="链式代理使用指南" className="card chain-guide-card">
              <div className="chain-guide-head">
                <div>
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <Sparkles size={15} style={{ color: "var(--primary)" }} />
                    <h2 className="section-title">30 秒看懂链式代理（前置中转 + 干净落地）</h2>
                  </div>
                  <p className="section-sub">
                    不知道什么时候该用？看下面这张路径图和 3 个常见场景即可，全程无需手写 YAML。
                  </p>
                </div>
              </div>

              {/* Visual 3-Hop Diagram */}
              <div className="chain-diagram-track" role="img" aria-label="本机到前置中转再到落地节点最终访问目标网站的链式代理路径图">
                <div className="chain-diagram-node origin">
                  <div className="chain-diagram-icon">
                    <Laptop size={16} />
                  </div>
                  <div className="chain-diagram-label">你的设备</div>
                  <div className="chain-diagram-sub">电脑 / 路由器</div>
                </div>

                <div className="chain-diagram-connector">
                  <span className="chain-diagram-edge-tag">第 1 跳 · 高速加密</span>
                  <ArrowRight size={15} />
                </div>

                <div className="chain-diagram-node relay">
                  <div className="chain-diagram-icon">
                    <Zap size={16} />
                  </div>
                  <div className="chain-diagram-label">前置中转</div>
                  <div className="chain-diagram-sub">机场高速线（港/日/新），负责快和稳</div>
                </div>

                <div className="chain-diagram-connector">
                  <span className="chain-diagram-edge-tag">第 2 跳 · 借道转发</span>
                  <ArrowRight size={15} />
                </div>

                <div className="chain-diagram-node landing">
                  <div className="chain-diagram-icon">
                    <Server size={16} />
                  </div>
                  <div className="chain-diagram-label">落地节点</div>
                  <div className="chain-diagram-sub">已有原生节点 / 干净住宅 IP / 自建 VPS</div>
                </div>

                <div className="chain-diagram-connector">
                  <span className="chain-diagram-edge-tag">仅见落地 IP</span>
                  <ArrowRight size={15} />
                </div>

                <div className="chain-diagram-node dest">
                  <div className="chain-diagram-icon">
                    <Globe2 size={16} />
                  </div>
                  <div className="chain-diagram-label">目标网站</div>
                  <div className="chain-diagram-sub">AI / 流媒体不风控</div>
                </div>
              </div>

              {/* Plain-Chinese When to use / When NOT to use */}
              <div className="chain-when-grid">
                <div className="chain-when-box good">
                  <div className="chain-when-title">什么时候适合用？</div>
                  <p>
                    你手里有干净的美国/日本住宅 IP、自建小鸡，或某个订阅里的原生节点（IP 纯净但直连慢、丢包），用机场高速线路帮它“搭桥中转”，既享受低延迟速度，又让 ChatGPT / Claude / Gemini / Netflix 只看到你的纯净落地 IP。
                  </p>
                </div>
                <div className="chain-when-box neutral">
                  <div className="chain-when-title">什么时候不需要用？</div>
                  <p>
                    如果机场自带的节点已经很快，且 AI 和流媒体都能正常访问，直接用普通订阅即可，没必要多绕一跳；也支持在这里只导入独立自建节点（不套中转，单跳直连）。
                  </p>
                </div>
              </div>

              {/* 3 One-Click Scenario Preset Triggers */}
              {onOpenAddCustomNode && (
                <div className="chain-preset-row">
                  <button
                    type="button"
                    className="chain-preset-btn"
                    onClick={() => onOpenAddCustomNode("ai")}
                  >
                    <span className="chain-preset-title">AI 纯净落地配置</span>
                    <span className="chain-preset-sub">
                      自动套用前置中转，并置顶加入「AI 服务」分组
                    </span>
                  </button>
                  <button
                    type="button"
                    className="chain-preset-btn"
                    onClick={() => onOpenAddCustomNode("streaming")}
                  >
                    <span className="chain-preset-title">流媒体家宽落地配置</span>
                    <span className="chain-preset-sub">
                      自动套用前置中转，并置顶加入「Streaming 流媒体」分组
                    </span>
                  </button>
                  <button
                    type="button"
                    className="chain-preset-btn"
                    onClick={() => onOpenAddCustomNode("standalone")}
                  >
                    <span className="chain-preset-title">导入普通自建单节点</span>
                    <span className="chain-preset-sub">
                      直接粘贴 vless/vmess/hy2/ss/socks5 链接，不绕中转
                    </span>
                  </button>
                </div>
              )}
            </section>
          )}

          {/* Custom & Chained Nodes List */}
          {filteredCustomNodes.length === 0 ? (
            <section className="card empty-state-box">
              <span className="empty-state-icon">
                <GitFork size={22} />
              </span>
              <div style={{ fontWeight: 600, fontSize: 15, color: "var(--text)" }}>
                {customNodes.length === 0
                  ? "还没有添加自建或链式代理节点"
                  : "没有匹配搜索关键词的自建/链式节点"}
              </div>
              <div style={{ fontSize: 13 }}>
                可直接从已有订阅中挑选落地节点套用前置中转，或粘贴单个节点链接 / 住宅代理 IP 导入。
              </div>
              {onOpenAddCustomNode && (
                <button
                  type="button"
                  className="btn btn-primary"
                  style={{ marginTop: 4 }}
                  onClick={() => onOpenAddCustomNode("ai")}
                >
                  <Plus size={15} />
                  <span>新建第一个链式 / 自建节点</span>
                </button>
              )}
            </section>
          ) : (
            <section aria-label="自建与链式节点列表" className="chain-list-grid">
              {filteredCustomNodes.map((node) => {
                const isChained = Boolean(node.dialerProxy?.trim());
                const testing = testingNodes.has(node.name);
                const current = proxies.allNodes?.find((item) => item.name === node.name);
                const relayLabel = node.dialerProxy
                  ? splitNodePrefix(node.dialerProxy).label
                  : "";
                return (
                  <article
                    key={node.id}
                    className={`card chain-item-card ${node.enabled ? "" : "disabled"}`}
                  >
                    <div className="chain-item-top">
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 7, flexWrap: "wrap" }}>
                          <h3 className="sub-card-title">{node.name}</h3>
                          <span className="badge badge-neutral mono">
                            {node.protocol.toUpperCase()}
                          </span>
                          <span
                            className={`badge ${isChained ? "badge-primary" : "badge-neutral"}`}
                          >
                            {isChained ? "链式双跳" : "单跳直连"}
                          </span>
                          {node.source === "existing" && (
                            <span className="badge badge-success">复用订阅节点</span>
                          )}
                        </div>
                        {node.comment && (
                          <div style={{ fontSize: 12, color: "var(--text-sub)", marginTop: 4 }}>
                            {node.comment}
                          </div>
                        )}
                      </div>

                      {onToggleCustomNode && (
                        <button
                          type="button"
                          role="switch"
                          aria-checked={node.enabled}
                          aria-label={`启用或停用 ${node.name}`}
                          className="switch sm"
                          onClick={() => onToggleCustomNode(node.id, !node.enabled)}
                        >
                          <span className="switch-thumb" />
                        </button>
                      )}
                    </div>

                    {/* Crisp Visual Path Strip */}
                    <div className="chain-item-route">
                      <span className="chain-mini-hop">本机</span>
                      <ArrowRight size={12} style={{ opacity: 0.5, flexShrink: 0 }} />
                      {isChained && (
                        <>
                          <span className="chain-mini-hop relay" title={`前置中转：${node.dialerProxy}`}>
                            <Zap size={11} />
                            <span>{relayLabel}</span>
                          </span>
                          <ArrowRight size={12} style={{ opacity: 0.5, flexShrink: 0 }} />
                        </>
                      )}
                      <span className="chain-mini-hop landing" title={`${node.server}:${node.port}`}>
                        <Server size={11} />
                        <span>
                          {node.source === "existing" && node.sourceNodeName
                            ? splitNodePrefix(node.sourceNodeName).label
                            : `${node.server}:${node.port}`}
                        </span>
                      </span>
                    </div>

                    {node.targetGroups.length > 0 && (
                      <div className="chain-item-groups">
                        <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                          已加入分组：
                        </span>
                        {node.targetGroups.map((g) => (
                          <span key={g} className="tag-square" style={{ background: "var(--surface-container)", color: "var(--text-sub)" }}>
                            {g}
                          </span>
                        ))}
                      </div>
                    )}

                    <footer className="sub-card-foot">
                      <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                        {node.enabled && (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm mono"
                            disabled={!running || testing}
                            aria-label={`测速 ${node.name}`}
                            onClick={() => onTestSingle(node.name)}
                          >
                            {testing ? (
                              <Loader2 size={13} className="is-spinning" />
                            ) : (
                              <Zap size={13} style={{ color: "var(--primary)" }} />
                            )}
                            <span>
                              {testing
                                ? "测速中"
                                : current?.delay
                                  ? `${current.delay} ms`
                                  : current?.alive === false
                                    ? "超时"
                                    : "测速"}
                            </span>
                          </button>
                        )}
                        {onProbeNode && node.enabled && (
                          <button
                            type="button"
                            className="btn btn-tint btn-sm"
                            disabled={!running}
                            title={running ? "检测真实出口 IP 与 AI/流媒体解锁" : "内核未运行"}
                            onClick={() => onProbeNode(node.name)}
                          >
                            <ShieldCheck size={13} />
                            <span>检测出口 / AI</span>
                          </button>
                        )}
                        {onEditCustomNode && (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            onClick={() => onEditCustomNode(node)}
                          >
                            <Pencil size={13} />
                            <span>编辑</span>
                          </button>
                        )}
                      </div>
                      {onDeleteCustomNode && (
                        <button
                          type="button"
                          className="btn btn-outline-danger btn-sm"
                          onClick={() => onDeleteCustomNode(node)}
                        >
                          <Trash2 size={13} />
                          <span>删除</span>
                        </button>
                      )}
                    </footer>
                  </article>
                );
              })}
            </section>
          )}
        </>
      )}
    </div>
  );
}
