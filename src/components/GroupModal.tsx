import { useEffect, useMemo, useState } from "react";
import {
  Check,
  CheckSquare,
  FolderPlus,
  ListChecks,
  Search,
  SlidersHorizontal,
  Trash2,
  X,
} from "lucide-react";
import { detectNodeGeoRegion, type GeoRegionSpec } from "../lib/geoNodes";
import {
  delayBadgeClass,
  getNodeSourceKey,
  getNodeSourceLabel,
  splitNodePrefix,
} from "../lib/proxyNodes";
import { Modal } from "./Modal";
import { SelectMenu, type SelectOption } from "./SelectMenu";
import { SlidingTabs } from "./SlidingTabs";
import type { CustomProxyGroup, ProxyNodeItem, Subscription } from "../types";

const STRATEGY_OPTIONS = [
  { value: "select", label: "手动选择 (Selector)" },
  { value: "url-test", label: "自动测速 (URL-Test)" },
  { value: "fallback", label: "故障转移 (Fallback)" },
  { value: "load-balance", label: "负载均衡 (Load-Balance)" },
];

type NodeSourceMode = "nodes" | "rules";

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

interface GroupModalProps {
  open: boolean;
  urlTestInterval: number;
  initial: CustomProxyGroup | null;
  subscriptions: Subscription[];
  providerCounts: Record<string, number>;
  allNodes: ProxyNodeItem[];
  canDelete: boolean;
  onClose: () => void;
  onSave: (group: CustomProxyGroup) => Promise<void>;
  onRequestDelete?: (group: CustomProxyGroup) => void;
}

const EMPTY_GROUP: CustomProxyGroup = {
  id: "",
  name: "",
  groupType: "select",
  testUrl: "https://www.gstatic.com/generate_204",
  interval: 300,
  subscriptionIds: [],
  selectedNodes: [],
  filter: "",
  comment: "",
};

export function GroupModal({
  open,
  urlTestInterval,
  initial,
  subscriptions,
  providerCounts,
  allNodes,
  canDelete,
  onClose,
  onSave,
  onRequestDelete,
}: GroupModalProps) {
  const [draft, setDraft] = useState<CustomProxyGroup>(() =>
    initial
      ? {
          ...initial,
          selectedNodes: [...(initial.selectedNodes ?? [])],
        }
      : { ...EMPTY_GROUP, selectedNodes: [] }
  );
  const [intervalText, setIntervalText] = useState(() => {
    if (!initial) return "300";
    return initial.groupType === "url-test" && !initial.interval
      ? ""
      : String(initial.interval || 300);
  });
  const [sourceMode, setSourceMode] = useState<NodeSourceMode>(() =>
    initial
      ? (initial.selectedNodes?.length ?? 0) > 0
        ? "nodes"
        : "rules"
      : allNodes.length > 0
        ? "nodes"
        : "rules"
  );
  const [nodeSearch, setNodeSearch] = useState("");
  const [subFilter, setSubFilter] = useState("__all__");
  const [regionFilter, setRegionFilter] = useState("ALL");
  const [onlySelected, setOnlySelected] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    const next: CustomProxyGroup = initial
      ? {
          ...initial,
          selectedNodes: [...(initial.selectedNodes ?? [])],
        }
      : { ...EMPTY_GROUP, selectedNodes: [] };
    setDraft(next);
    setIntervalText(next.groupType === "url-test" && !next.interval ? "" : String(next.interval || 300));
    if (initial) {
      setSourceMode((initial.selectedNodes?.length ?? 0) > 0 ? "nodes" : "rules");
    } else {
      setSourceMode(allNodes.length > 0 ? "nodes" : "rules");
    }
    setNodeSearch("");
    setSubFilter("__all__");
    setRegionFilter("ALL");
    setOnlySelected(false);
    setError(null);
  }, [open, initial]);

  const selectedNodes = draft.selectedNodes ?? [];
  const selectedSet = useMemo(() => new Set(selectedNodes), [selectedNodes]);
  const isRejectGroup =
    draft.id === "grp-reject" || draft.name.trim() === "广告拦截";
  const isFinalGroup =
    draft.id === "grp-final" || draft.name.trim() === "Final 兜底";

  useEffect(() => {
    if (selectedNodes.length === 0 && onlySelected) {
      setOnlySelected(false);
    }
  }, [selectedNodes.length, onlySelected]);

  const availableNameSet = useMemo(
    () => new Set(allNodes.map((n) => n.name)),
    [allNodes]
  );

  const staleSelectedNodes = useMemo(
    () => selectedNodes.filter((n) => !availableNameSet.has(n)),
    [selectedNodes, availableNameSet]
  );

  // Distinct subscriptions present in `allNodes`
  const subSourceMeta = useMemo(() => {
    const map = new Map<string, { label: string; count: number }>();
    for (const n of allNodes) {
      const skey = getNodeSourceKey(n);
      const slabel = getNodeSourceLabel(n);
      if (skey && slabel) {
        const cur = map.get(skey);
        if (cur) cur.count += 1;
        else map.set(skey, { label: slabel, count: 1 });
      }
    }
    return map;
  }, [allNodes]);

  const subFilterOptions = useMemo<SelectOption[]>(
    () => [
      { value: "__all__", label: `全部订阅 (${allNodes.length})` },
      ...Array.from(subSourceMeta.entries()).map(([k, v]) => ({
        value: k,
        label: `${v.label} (${v.count})`,
      })),
    ],
    [allNodes.length, subSourceMeta]
  );

  const activeSubFilter = subFilterOptions.some((o) => o.value === subFilter)
    ? subFilter
    : "__all__";

  const subMatchedNodes = useMemo(() => {
    if (activeSubFilter === "__all__") return allNodes;
    return allNodes.filter((n) => getNodeSourceKey(n) === activeSubFilter);
  }, [allNodes, activeSubFilter]);

  const { regionTabs, nodeRegionMap, activeRegion } = useMemo(() => {
    const counts = new Map<string, { spec: GeoRegionSpec; count: number }>();
    const map = new Map<string, GeoRegionSpec | null>();
    for (const n of subMatchedNodes) {
      const spec = detectNodeGeoRegion(n.name);
      map.set(n.name, spec);
      if (spec) {
        const cur = counts.get(spec.code);
        if (cur) cur.count += 1;
        else counts.set(spec.code, { spec, count: 1 });
      }
    }
    const tabs = Array.from(counts.values())
      .sort((a, b) => b.count - a.count)
      .slice(0, 7);
    const active =
      regionFilter !== "ALL" && counts.has(regionFilter) ? regionFilter : "ALL";
    return { regionTabs: tabs, nodeRegionMap: map, activeRegion: active };
  }, [subMatchedNodes, regionFilter]);

  const filteredPickerNodes = useMemo(() => {
    const q = nodeSearch.trim().toLowerCase();
    return subMatchedNodes.filter((n) => {
      if (onlySelected && !selectedSet.has(n.name)) return false;
      const spec = nodeRegionMap.get(n.name) ?? null;
      if (activeRegion !== "ALL" && spec?.code !== activeRegion) return false;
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
  }, [subMatchedNodes, onlySelected, selectedSet, nodeRegionMap, activeRegion, nodeSearch]);

  const togglePickedNode = (nodeName: string) => {
    setDraft((prev) => {
      const cur = prev.selectedNodes ?? [];
      const exists = cur.includes(nodeName);
      const next = exists
        ? cur.filter((x) => x !== nodeName)
        : [...cur, nodeName];
      return { ...prev, selectedNodes: next };
    });
  };

  const handleSelectAllFiltered = () => {
    if (filteredPickerNodes.length === 0) return;
    setDraft((prev) => {
      const cur = prev.selectedNodes ?? [];
      const curSet = new Set(cur);
      const next = [...cur];
      for (const n of filteredPickerNodes) {
        if (!curSet.has(n.name)) {
          curSet.add(n.name);
          next.push(n.name);
        }
      }
      return { ...prev, selectedNodes: next };
    });
  };

  const handleClearPickedNodes = () => {
    setDraft((prev) => ({ ...prev, selectedNodes: [] }));
    setOnlySelected(false);
  };

  const allFilteredSelected =
    filteredPickerNodes.length > 0 &&
    filteredPickerNodes.every((n) => selectedSet.has(n.name));

  // Rules-mode subscription selection helpers
  const enabledSubs = subscriptions.filter((s) => s.enabled);
  const enabledIdSet = new Set(enabledSubs.map((s) => s.id));
  const cleanedSelectedSubs = draft.subscriptionIds.filter((id) =>
    enabledIdSet.has(id)
  );
  const effectiveSubIds =
    cleanedSelectedSubs.length === 0
      ? enabledSubs.map((s) => s.id)
      : cleanedSelectedSubs;

  const selectedNodesTotal = enabledSubs
    .filter((s) => effectiveSubIds.includes(s.id))
    .reduce((sum, s) => sum + (providerCounts[s.id] || 0), 0);

  const toggleSub = (subId: string) => {
    const current = new Set(effectiveSubIds);
    if (current.has(subId)) {
      if (current.size <= 1) return;
      current.delete(subId);
    } else {
      current.add(subId);
    }
    const next = Array.from(current);
    setDraft({
      ...draft,
      subscriptionIds: next.length === enabledSubs.length ? [] : next,
    });
  };

  const canSubmit =
    !saving &&
    Boolean(draft.name.trim()) &&
    (isRejectGroup || isFinalGroup || sourceMode !== "nodes" || selectedNodes.length > 0);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!draft.name.trim()) return;
    if (!isRejectGroup && !isFinalGroup && sourceMode === "nodes" && selectedNodes.length === 0) {
      setError("请至少勾选 1 个节点，或切换为「按订阅与正则筛选」模式");
      return;
    }
    const isSelect = isRejectGroup || isFinalGroup || draft.groupType === "select";
    const parsedInt = Number(intervalText);
    const inherit = !isSelect && draft.groupType === "url-test" && !intervalText;
    const maxInterval = draft.groupType === "url-test" ? 86400 : 3600;
    if (!isSelect && !inherit && (!Number.isInteger(parsedInt) || parsedInt < 30 || parsedInt > maxInterval)) {
      setError(`测速间隔请输入 30 至 ${maxInterval} 之间的整数秒`);
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSave({
        ...draft,
        groupType: isSelect ? "select" : draft.groupType,
        interval: isSelect ? 300 : inherit ? 0 : parsedInt,
        subscriptionIds:
          isRejectGroup || isFinalGroup || sourceMode === "nodes"
            ? []
            : cleanedSelectedSubs.length === 0 ||
                cleanedSelectedSubs.length === enabledSubs.length
              ? []
              : cleanedSelectedSubs,
        selectedNodes: !isRejectGroup && !isFinalGroup && sourceMode === "nodes" ? selectedNodes : [],
        filter: isRejectGroup || isFinalGroup || sourceMode === "nodes" ? "" : draft.filter,
      });
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      open={open}
      title={draft.id ? "编辑代理分组" : "新建代理分组"}
      subtitle="配置策略组调度方式，支持直接勾选指定节点或按订阅正则动态筛选"
      icon={<FolderPlus size={16} />}
      size={!isRejectGroup && !isFinalGroup && sourceMode === "nodes" ? "wide" : "default"}
      onClose={onClose}
      leftFooter={
        draft.id && canDelete && !isFinalGroup && initial && onRequestDelete ? (
          <button
            type="button"
            className="btn btn-text-danger btn-sm"
            onClick={() => {
              onClose();
              onRequestDelete(initial);
            }}
          >
            <Trash2 size={14} />
            <span>删除分组</span>
          </button>
        ) : undefined
      }
      footer={
        <>
          {!isRejectGroup && !isFinalGroup && sourceMode === "nodes" && selectedNodes.length === 0 && (
            <span style={{ fontSize: 11.5, color: "var(--text-muted)", marginRight: 4 }}>
              请至少勾选 1 个节点
            </span>
          )}
          <button type="button" className="btn btn-secondary btn-sm" onClick={onClose}>
            取消
          </button>
          <button
            type="submit"
            form="stitch-group-form"
            className="btn btn-primary btn-sm"
            disabled={!canSubmit}
          >
            {saving ? "保存中..." : "保存分组"}
          </button>
        </>
      }
    >
      <form
        id="stitch-group-form"
        onSubmit={handleSubmit}
        style={{ display: "flex", flexDirection: "column", gap: 12 }}
      >
        {error && (
          <div className="form-error-banner" role="alert">
            {error}
          </div>
        )}

        <div className="form-grid-2">
          <div className="field">
            <label className="field-label">分组名称</label>
            <input
              type="text"
              className="input"
              placeholder="例如：我的专线 / 流媒体自选"
              value={draft.name}
              onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              autoFocus={!draft.id}
              required
            />
          </div>

          <div className="field">
            <label className="field-label">调度策略</label>
            <SelectMenu
              ariaLabel="调度策略"
              value={isRejectGroup || isFinalGroup ? "select" : draft.groupType}
              options={
                isRejectGroup || isFinalGroup
                  ? STRATEGY_OPTIONS.filter((o) => o.value === "select")
                  : STRATEGY_OPTIONS
              }
              onChange={(val) => {
                if (isRejectGroup || isFinalGroup || val === draft.groupType) return;
                if (val === "url-test") setIntervalText("");
                else if (draft.groupType === "url-test") setIntervalText("300");
                setDraft({
                  ...draft,
                  groupType: val as CustomProxyGroup["groupType"],
                });
              }}
            />
          </div>
        </div>

        {/* 3-column inset health-check box for auto strategies */}
        {draft.groupType !== "select" && (
          <div
            className="form-grid-3"
            style={{
              padding: 12,
              borderRadius: "var(--radius-sm)",
              background: "var(--surface-tile)",
            }}
          >
            <div className="field" style={{ gridColumn: "span 2" }}>
              <label className="field-label">测速目标 URL</label>
              <input
                type="url"
                className="input bg-white mono"
                value={draft.testUrl}
                onChange={(e) => setDraft({ ...draft, testUrl: e.target.value })}
              />
            </div>
            <div className="field">
              <label className="field-label">测速间隔 (秒)</label>
              <input
                type="number"
                className="input bg-white mono"
                style={{ textAlign: "right" }}
                min={30}
                max={draft.groupType === "url-test" ? 86400 : 3600}
                placeholder={draft.groupType === "url-test" ? `全局 · ${urlTestInterval}` : undefined}
                title={draft.groupType === "url-test" ? "留空沿用全局 URL-Test 间隔" : undefined}
                value={intervalText}
                onChange={(e) => setIntervalText(e.target.value)}
              />
            </div>
          </div>
        )}

        {/* Node Source Mode Switcher */}
        {isRejectGroup ? (
          <div className="group-picker-empty" style={{ padding: "12px 14px" }}>
            「广告拦截」为内置拦截策略组，固定提供 REJECT（拦截）与 DIRECT（放行），无需单独挑选代理节点。
          </div>
        ) : isFinalGroup ? (
          <div className="group-picker-empty" style={{ padding: "12px 14px" }}>
            「Final 兜底」为全局 MATCH 兜底策略组，自动串联主代理分组、DIRECT 直连与全部可用节点池，固定为手动选择模式且不可删除。
          </div>
        ) : (
        <>
        <div className="field">
          <div className="summary-row" style={{ flexWrap: "wrap", gap: 8 }}>
            <label className="field-label">节点来源方式</label>
            <SlidingTabs
              activeKey={sourceMode}
              syncKey={selectedNodes.length}
              role="tablist"
              aria-label="节点来源方式"
              className="seg-tabs"
            >
              <button
                type="button"
                role="tab"
                aria-selected={sourceMode === "nodes"}
                className={`seg-btn compact ${sourceMode === "nodes" ? "active-blue" : ""}`}
                onClick={() => {
                  setSourceMode("nodes");
                  setError(null);
                }}
              >
                <ListChecks size={12} />
                <span>
                  手动指定节点
                  {selectedNodes.length > 0 ? ` (${selectedNodes.length})` : ""}
                </span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={sourceMode === "rules"}
                className={`seg-btn compact ${sourceMode === "rules" ? "active-blue" : ""}`}
                onClick={() => {
                  setSourceMode("rules");
                  setError(null);
                }}
              >
                <SlidersHorizontal size={12} />
                <span>按订阅与正则筛选</span>
              </button>
            </SlidingTabs>
          </div>
        </div>

        {sourceMode === "nodes" ? (
          <div className="group-node-picker-box">
            {/* Picker Toolbar: Search + Subscription Filter + Quick Actions */}
            <div className="group-picker-toolbar">
              <label className="ruleset-search-box" style={{ flex: 1, minWidth: 160 }}>
                <Search size={13} className="ruleset-search-icon" />
                <input
                  type="text"
                  className="ruleset-search-input"
                  placeholder="搜索节点名称、地区或协议..."
                  value={nodeSearch}
                  onChange={(e) => setNodeSearch(e.target.value)}
                />
                {nodeSearch && (
                  <button
                    type="button"
                    className="topbar-search-clear"
                    aria-label="清空节点搜索"
                    onClick={() => setNodeSearch("")}
                  >
                    <X size={11} />
                  </button>
                )}
              </label>

              {subSourceMeta.size >= 2 && (
                <div style={{ width: 164, flexShrink: 0 }}>
                  <SelectMenu
                    compact
                    ariaLabel="按订阅筛选节点"
                    value={activeSubFilter}
                    options={subFilterOptions}
                    onChange={setSubFilter}
                  />
                </div>
              )}

              <div className="group-picker-actions">
                <button
                  type="button"
                  className={`btn btn-xs ${onlySelected ? "btn-primary" : "btn-secondary"}`}
                  disabled={selectedNodes.length === 0 && !onlySelected}
                  onClick={() => setOnlySelected((v) => !v)}
                  title="仅展示当前已勾选的节点"
                >
                  <span>已选 {selectedNodes.length}</span>
                </button>
                <button
                  type="button"
                  className="btn btn-secondary btn-xs"
                  disabled={filteredPickerNodes.length === 0 || allFilteredSelected}
                  onClick={handleSelectAllFiltered}
                  title="将当前筛选结果中的全部节点加入分组"
                >
                  <CheckSquare size={12} />
                  <span>全选当前</span>
                </button>
                {selectedNodes.length > 0 && (
                  <button
                    type="button"
                    className="btn btn-text-danger btn-xs"
                    onClick={handleClearPickedNodes}
                  >
                    <span>清空</span>
                  </button>
                )}
              </div>
            </div>

            {/* Region Quick Filter Pills */}
            {regionTabs.length >= 2 && (
              <div className="group-picker-regions" role="group" aria-label="按地区快筛">
                <button
                  type="button"
                  className={`health-region-pill ${activeRegion === "ALL" ? "active" : ""}`}
                  onClick={() => setRegionFilter("ALL")}
                >
                  全部 ({subMatchedNodes.length})
                </button>
                {regionTabs.map((t) => (
                  <button
                    key={t.spec.code}
                    type="button"
                    className={`health-region-pill ${activeRegion === t.spec.code ? "active" : ""}`}
                    onClick={() => setRegionFilter(t.spec.code)}
                  >
                    {shortRegionLabel(t.spec)} ({t.count})
                  </button>
                ))}
              </div>
            )}

            {/* Stale/missing previously pinned nodes (allows clean removal) */}
            {staleSelectedNodes.length > 0 && (
              <div className="group-picker-stale-bar">
                <span style={{ fontSize: 11, color: "var(--warning-fg)", fontWeight: 500 }}>
                  以下已指定节点暂未出现在当前订阅中：
                </span>
                <div className="group-picker-stale-chips">
                  {staleSelectedNodes.map((name) => (
                    <span key={name} className="setting-chip mono">
                      <span>{name}</span>
                      <button
                        type="button"
                        className="setting-chip-del"
                        aria-label={`移除 ${name}`}
                        onClick={() => togglePickedNode(name)}
                      >
                        <X size={11} />
                      </button>
                    </span>
                  ))}
                </div>
              </div>
            )}

            {/* Node Multi-Select Grid */}
            {allNodes.length === 0 ? (
              <div className="group-picker-empty">
                暂无可选节点，请先在「订阅」页导入并启用订阅，或切换至「按订阅与正则筛选」模式。
              </div>
            ) : filteredPickerNodes.length === 0 ? (
              <div className="group-picker-empty">
                当前筛选条件下没有匹配的节点
                {(nodeSearch || activeRegion !== "ALL" || onlySelected) && (
                  <button
                    type="button"
                    className="text-link"
                    style={{ marginLeft: 8 }}
                    onClick={() => {
                      setNodeSearch("");
                      setRegionFilter("ALL");
                      setOnlySelected(false);
                    }}
                  >
                    重置筛选
                  </button>
                )}
              </div>
            ) : (
              <div
                className="group-node-picker-grid"
                role="listbox"
                aria-multiselectable="true"
                aria-label="选择要放入分组的节点"
              >
                {filteredPickerNodes.map((node) => {
                  const checked = selectedSet.has(node.name);
                  const parsed = splitNodePrefix(node.name);
                  const sourceLabel = getNodeSourceLabel(node);
                  const hasDelay = typeof node.delay === "number" && node.delay > 0;
                  const showDead = !hasDelay && node.alive === false;

                  return (
                    <button
                      key={node.name}
                      type="button"
                      role="option"
                      aria-selected={checked}
                      className={`group-node-pick-item ${checked ? "selected" : ""}`}
                      onClick={() => togglePickedNode(node.name)}
                      title={node.name}
                    >
                      <span
                        className={`group-pick-check ${checked ? "checked" : ""}`}
                        aria-hidden="true"
                      >
                        {checked && <Check size={11} strokeWidth={2.8} />}
                      </span>
                      <span className="group-pick-main">
                        <span className="group-pick-name">{parsed.label}</span>
                        <span className="group-pick-meta mono">
                          {subSourceMeta.size >= 2 && sourceLabel ? (
                            <>
                              <span className="group-pick-sub">{sourceLabel}</span>
                              <span>·</span>
                            </>
                          ) : null}
                          <span>{node.nodeType}</span>
                        </span>
                      </span>
                      {(hasDelay || showDead) && (
                        <span
                          className={`${delayBadgeClass(node.delay, node.alive)} mono`}
                          style={{ fontSize: 10.5, padding: "1px 6px", flexShrink: 0 }}
                        >
                          {hasDelay ? `${node.delay} ms` : "超时"}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            )}

            <div className="group-picker-footnote">
              分组将严格仅包含你勾选的节点；若订阅刷新导致节点名前缀变化，系统会自动兼容匹配。
            </div>
          </div>
        ) : (
          <>
            <div className="field">
              <div className="summary-row">
                <label className="field-label">包含订阅节点池（多合一模式）</label>
                <span className="mono" style={{ fontSize: 11, color: "var(--primary)" }}>
                  已选 {effectiveSubIds.length} 个订阅 · 共 {selectedNodesTotal} 节点
                </span>
              </div>
              {enabledSubs.length === 0 ? (
                <div
                  style={{
                    padding: "9px 12px",
                    borderRadius: "var(--radius-sm)",
                    background: "var(--surface-tile)",
                    fontSize: 12,
                    color: "var(--text-sub)",
                  }}
                >
                  暂无已启用订阅，将自动包含后续启用的全部订阅节点
                </div>
              ) : (
                <div className="form-grid-2">
                  {enabledSubs.map((sub) => {
                    const checked = effectiveSubIds.includes(sub.id);
                    return (
                      <label
                        key={sub.id}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                          padding: "8px 12px",
                          borderRadius: "var(--radius-sm)",
                          border: `1px solid ${
                            checked ? "var(--primary-border)" : "transparent"
                          }`,
                          background: checked
                            ? "var(--primary-tint)"
                            : "var(--surface-tile)",
                          cursor: "pointer",
                          fontSize: 13,
                        }}
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 6,
                            minWidth: 0,
                          }}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={checked && effectiveSubIds.length <= 1}
                            title={
                              checked && effectiveSubIds.length <= 1
                                ? "至少保留 1 个订阅"
                                : undefined
                            }
                            onChange={() => toggleSub(sub.id)}
                          />
                          <span
                            style={{
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {sub.name}
                          </span>
                        </span>
                        <span
                          className="mono"
                          style={{
                            fontSize: 11,
                            color: checked ? "var(--on-primary-tint)" : "var(--text-sub)",
                            flexShrink: 0,
                          }}
                        >
                          {providerCounts[sub.id] ?? 0} 节点
                        </span>
                      </label>
                    );
                  })}
                </div>
              )}
            </div>

            <div className="field">
              <label className="field-label">节点名称筛选正则 (Filter)</label>
              <input
                type="text"
                className="input mono"
                placeholder="例如：(?i)(HK|香港|SG|新加坡|TW|台湾)"
                value={draft.filter}
                onChange={(e) => setDraft({ ...draft, filter: e.target.value })}
              />
            </div>
          </>
        )}
        </>
        )}

        <div className="field">
          <label className="field-label">备注 / 说明</label>
          <input
            type="text"
            className="input"
            placeholder="例如：香港 / 新加坡流媒体解锁专用节点池"
            value={draft.comment}
            onChange={(e) => setDraft({ ...draft, comment: e.target.value })}
          />
        </div>
      </form>
    </Modal>
  );
}
