import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUpRight,
  CheckCircle2,
  Database,
  Loader2,
  Pencil,
  RefreshCw,
  Search,
  X,
} from "lucide-react";
import { api } from "../lib/api";
import { formatProviderTime } from "../lib/format";
import {
  BUILTIN_PROVIDER_LABELS,
  convertRulesetEntryToRuleDraft,
  findExistingManualRule,
} from "../lib/rulesets";
import { Modal } from "./Modal";
import type { CustomRule, RuleSetEntriesPage } from "../types";

export {
  BUILTIN_PROVIDER_LABELS,
  convertRulesetEntryToRuleDraft,
  findExistingManualRule,
};

function entryKindBadge(entry: string, behavior: string): string {
  if (behavior === "ipcidr" || entry.includes("/")) {
    return entry.includes(":") ? "IPv6" : "IPv4";
  }
  if (entry.startsWith("+.") || entry.startsWith(".")) {
    return "域名后缀";
  }
  return "精确域名";
}

interface RuleSetViewerModalProps {
  open: boolean;
  rulesetName: string | null;
  currentAction?: string | null;
  initialQuery?: string;
  manualRules: CustomRule[];
  defaultProxyAction: string;
  updatingProvider: string | null;
  onUpdateProvider: (name: string) => Promise<boolean> | boolean;
  onMigrateEntry: (draft: CustomRule) => void;
  onEditExistingRule: (rule: CustomRule) => void;
  onClose: () => void;
}

const PAGE_SIZE = 100;

export function RuleSetViewerModal({
  open,
  rulesetName,
  currentAction,
  initialQuery = "",
  manualRules,
  defaultProxyAction,
  updatingProvider,
  onUpdateProvider,
  onMigrateEntry,
  onEditExistingRule,
  onClose,
}: RuleSetViewerModalProps) {
  const [searchInput, setSearchInput] = useState("");
  const [debouncedQuery, setDebouncedQuery] = useState("");
  const [page, setPage] = useState<RuleSetEntriesPage | null>(null);
  const [entries, setEntries] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const reqSeqRef = useRef(0);
  const activeRulesetRef = useRef<string | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);

  activeRulesetRef.current = open ? rulesetName : null;

  // Reset search & pagination state cleanly on open/close or ruleset switch
  useEffect(() => {
    if (!open || !rulesetName) {
      reqSeqRef.current += 1;
      setSearchInput("");
      setDebouncedQuery("");
      setPage(null);
      setEntries([]);
      setError(null);
      setLoading(false);
      setLoadingMore(false);
      return;
    }
    setSearchInput(initialQuery);
    setDebouncedQuery(initialQuery);
    setPage(null);
    setEntries([]);
    setError(null);
    setLoadingMore(false);
    const focusTimer = window.setTimeout(() => {
      searchInputRef.current?.focus();
    }, 60);
    return () => window.clearTimeout(focusTimer);
  }, [open, rulesetName, initialQuery]);

  // 200ms debounce for high-speed search over 100k+ entries
  useEffect(() => {
    if (!open) return;
    const timer = window.setTimeout(() => {
      setDebouncedQuery(searchInput);
    }, 200);
    return () => window.clearTimeout(timer);
  }, [open, searchInput]);

  // Load first page whenever ruleset, debounced query, or reloadTick changes
  useEffect(() => {
    if (!open || !rulesetName) return;
    const seq = ++reqSeqRef.current;
    setLoading(true);
    setLoadingMore(false);
    setError(null);
    api
      .queryRulesetEntries(rulesetName, debouncedQuery, 0, PAGE_SIZE)
      .then((res) => {
        if (seq !== reqSeqRef.current) return;
        setPage(res);
        setEntries(res.entries);
      })
      .catch((err) => {
        if (seq !== reqSeqRef.current) return;
        setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (seq === reqSeqRef.current) setLoading(false);
      });
  }, [open, rulesetName, debouncedQuery, reloadTick]);

  const handleLoadMore = async () => {
    if (!rulesetName || !page || loading || loadingMore) return;
    if (entries.length >= page.matchedCount) return;
    const seq = ++reqSeqRef.current;
    setLoadingMore(true);
    try {
      const next = await api.queryRulesetEntries(
        rulesetName,
        debouncedQuery,
        entries.length,
        PAGE_SIZE
      );
      if (seq !== reqSeqRef.current) return;
      setPage(next);
      setEntries((prev) => [...prev, ...next.entries]);
    } catch (err) {
      if (seq === reqSeqRef.current) {
        setError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (seq === reqSeqRef.current) setLoadingMore(false);
    }
  };

  const handleSyncAndReload = async () => {
    if (!rulesetName) return;
    const targetName = rulesetName;
    const ok = await onUpdateProvider(targetName);
    if (ok && activeRulesetRef.current === targetName) {
      setReloadTick((t) => t + 1);
    }
  };

  const label = rulesetName
    ? BUILTIN_PROVIDER_LABELS[rulesetName] || rulesetName
    : "";
  const behaviorLabel =
    page?.behavior === "ipcidr" ? "IP 网段名单" : "域名名单";
  const isUpdating = Boolean(rulesetName && updatingProvider === rulesetName);
  const remainingCount = page
    ? Math.max(0, page.matchedCount - entries.length)
    : 0;

  const manualIndex = useMemo(() => {
    const map = new Map<string, CustomRule>();
    for (const r of manualRules) {
      map.set(`${r.ruleType}::${r.payload.trim().toLowerCase()}`, r);
    }
    return map;
  }, [manualRules]);

  return (
    <Modal
      open={open && Boolean(rulesetName)}
      title={rulesetName ? `内置规则集 · ${label}` : ""}
      subtitle={
        page
          ? `${rulesetName} · ${behaviorLabel} · 共 ${page.totalCount.toLocaleString()} 条 · ${formatProviderTime(page.updatedAt)}`
          : rulesetName || undefined
      }
      icon={<Database size={16} />}
      size="wide"
      onClose={onClose}
      leftFooter={
        rulesetName && (
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={isUpdating}
            onClick={() => void handleSyncAndReload()}
          >
            <RefreshCw size={13} className={isUpdating ? "is-spinning" : ""} />
            <span>{isUpdating ? "同步更新中..." : "在线同步更新"}</span>
          </button>
        )
      }
      footer={
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={onClose}
        >
          关闭
        </button>
      }
    >
      <div className="ruleset-viewer-body">
        {/* Top Meta Strip + Debounced Search Input */}
        <div className="ruleset-viewer-toolbar">
          <label className="ruleset-search-box">
            <Search size={14} className="ruleset-search-icon" />
            <input
              ref={searchInputRef}
              type="text"
              className="ruleset-search-input mono"
              placeholder={
                page?.behavior === "ipcidr"
                  ? "搜索 IP 或网段（如 114.114.114.114 或 192.168）..."
                  : "搜索域名（如 baidu.com、openai.com、google）..."
              }
              value={searchInput}
              onChange={(e) => setSearchInput(e.target.value)}
            />
            {searchInput && (
              <button
                type="button"
                className="topbar-search-clear"
                aria-label="清空规则集搜索"
                onClick={() => {
                  setSearchInput("");
                  searchInputRef.current?.focus();
                }}
              >
                <X size={12} />
              </button>
            )}
          </label>

          <div className="ruleset-viewer-meta">
            {currentAction && (
              <span className="badge badge-primary">
                当前策略：{currentAction}
              </span>
            )}
            {page && (
              <span className="badge badge-neutral mono">
                {debouncedQuery.trim()
                  ? `命中 ${page.matchedCount.toLocaleString()} / ${page.totalCount.toLocaleString()} 条`
                  : `共 ${page.totalCount.toLocaleString()} 条`}
              </span>
            )}
          </div>
        </div>

        <div className="ruleset-viewer-hint">
          点击单条右侧「迁入我的规则」可将其转为高优先级手动规则并自由改走直连、代理或拦截，不会修改只读内置规则集。
        </div>

        {error && (
          <div className="form-error-banner" role="alert">
            {error}
          </div>
        )}

        {/* Paginated Entry List */}
        <div className="ruleset-entry-list">
          {loading ? (
            <div className="ruleset-entry-empty">
              <Loader2 size={18} className="is-spinning" style={{ color: "var(--primary)" }} />
              <span>正在按需解码并检索规则集...</span>
            </div>
          ) : entries.length === 0 ? (
            <div className="ruleset-entry-empty">
              <span>
                {debouncedQuery.trim()
                  ? `在 ${rulesetName} 中未找到匹配「${debouncedQuery.trim()}」的条目`
                  : "该规则集暂无条目"}
              </span>
            </div>
          ) : (
            <>
              {entries.map((entry, idx) => {
                const behavior = page?.behavior || "domain";
                const draft = convertRulesetEntryToRuleDraft(
                  entry,
                  behavior,
                  rulesetName || "",
                  currentAction,
                  defaultProxyAction
                );
                const existing = manualIndex.get(
                  `${draft.ruleType}::${draft.payload.trim().toLowerCase()}`
                );

                return (
                  <div key={`${entry}-${idx}`} className="ruleset-entry-row">
                    <div className="ruleset-entry-left">
                      <span className="ruleset-entry-value mono" title={entry}>
                        {entry}
                      </span>
                      <span className="rule-syntax-pill mono">
                        {entryKindBadge(entry, behavior)}
                      </span>
                    </div>

                    <div className="ruleset-entry-right">
                      {existing ? (
                        <>
                          {existing.enabled ? (
                            <span
                              className="badge badge-success"
                              title={`已在「我的规则」中生效：${existing.ruleType},${existing.payload},${existing.action}`}
                            >
                              <CheckCircle2 size={12} />
                              <span>已在我的规则中（{existing.action}）</span>
                            </span>
                          ) : (
                            <span
                              className="badge badge-neutral"
                              title={`已在「我的规则」中但当前已停用：${existing.ruleType},${existing.payload},${existing.action}`}
                            >
                              <span>已停用（{existing.action}）</span>
                            </span>
                          )}
                          <button
                            type="button"
                            className="btn btn-secondary btn-xs"
                            onClick={() => onEditExistingRule(existing)}
                          >
                            <Pencil size={12} />
                            <span>编辑</span>
                          </button>
                        </>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-tint btn-xs"
                          onClick={() => onMigrateEntry(draft)}
                        >
                          <ArrowUpRight size={12} />
                          <span>迁入我的规则</span>
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}

              {remainingCount > 0 && (
                <div className="ruleset-load-more">
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={loadingMore}
                    onClick={() => void handleLoadMore()}
                  >
                    {loadingMore ? (
                      <>
                        <Loader2 size={13} className="is-spinning" />
                        <span>加载中...</span>
                      </>
                    ) : (
                      <span>
                        加载更多（已显示 {entries.length.toLocaleString()} /{" "}
                        {page!.matchedCount.toLocaleString()}，剩余{" "}
                        {remainingCount.toLocaleString()} 条）
                      </span>
                    )}
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}
