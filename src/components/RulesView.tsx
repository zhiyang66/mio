import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  ArrowUpRight,
  CheckCircle2,
  Compass,
  Database,
  Eye,
  Loader2,
  MonitorSmartphone,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { api } from "../lib/api";
import { formatProviderTime } from "../lib/format";
import type {
  CustomProxyGroup,
  CustomRule,
  DevicePolicy,
  LeakTestResult,
  RouteTestResult,
  RuleProviderItem,
  RuleSetGlobalMatch,
  RuntimeMode,
  Subscription,
  SubscriptionInspection,
} from "../types";
import { HelpTip } from "./HelpTip";
import { SlidingTabs } from "./SlidingTabs";
import {
  BUILTIN_PROVIDER_LABELS,
  convertRulesetEntryToRuleDraft,
  findExistingManualRule,
} from "../lib/rulesets";
import {
  resolveFallbackTarget,
  resolvePrimaryProxyTarget,
} from "../lib/proxyNodes";
import { SelectMenu } from "./SelectMenu";
import { RoutePipeline, buildRouteTestPipelineStages } from "./RoutePipeline";

interface RulesViewProps {
  runtimeMode?: RuntimeMode;
  useClientRules: boolean;
  subscriptions: Subscription[];
  activeSingleSubId?: string | null;
  proxyGroups: CustomProxyGroup[];
  proxyGroupNames?: ReadonlySet<string>;
  rules: CustomRule[];
  devicePolicies?: DevicePolicy[];
  ruleProviders: RuleProviderItem[];
  updatingProvider: string | null;
  searchQuery: string;
  onGoSettings: () => void;
  onGoDevices?: () => void;
  onApplyBuiltinRuleset: () => void;
  onUpdateRuleProvider: (name: string) => void;
  onInspectRuleset: (name: string, currentAction?: string | null, initialQuery?: string) => void;
  onMigrateRulesetEntry: (draft: CustomRule) => void;
  onCreateRule: () => void;
  onEditRule: (rule: CustomRule) => void;
  onDeleteRule?: (rule: CustomRule) => void;
  onToggleRule: (id: string, enabled: boolean) => void;
  onProbeNode?: (nodeName: string) => void;
}

type RulesSubTab = "manual" | "builtin" | "providers";

const MANUAL_FILTER_TABS = [
  { id: "ALL", label: "全部" },
  { id: "PROCESS-NAME", label: "进程应用" },
  { id: "DOMAIN_ALL", label: "域名" },
  { id: "IP_ALL", label: "IP / 归属地" },
  { id: "RULE-SET", label: "内置规则集" },
] as const;

const FEATURED_PROVIDER_NAMES = [
  "geosite-cn",
  "geoip-cn",
  "reject-ads",
  "ai-intl",
  "google",
];

function isBuiltinRule(r: CustomRule): boolean {
  return r.id.startsWith("builtin-");
}

function ruleTypeZh(ruleType: string): string {
  switch (ruleType) {
    case "PROCESS-NAME":
      return "进程应用";
    case "DOMAIN":
      return "精确域名";
    case "DOMAIN-SUFFIX":
      return "域名后缀";
    case "DOMAIN-KEYWORD":
      return "域名关键字";
    case "IP-CIDR":
      return "IPv4 网段";
    case "IP-CIDR6":
      return "IPv6 网段";
    case "GEOIP":
      return "IP 归属地";
    case "GEOSITE":
      return "站点集合";
    case "RULE-SET":
      return "内置规则集";
    case "MATCH":
      return "兜底";
    default:
      return ruleType;
  }
}

function matchesManualCategory(ruleType: string, filterId: string): boolean {
  if (filterId === "ALL") return true;
  if (filterId === "DOMAIN_ALL") {
    return (
      ruleType === "DOMAIN" ||
      ruleType === "DOMAIN-SUFFIX" ||
      ruleType === "DOMAIN-KEYWORD"
    );
  }
  if (filterId === "IP_ALL") {
    return (
      ruleType === "IP-CIDR" ||
      ruleType === "IP-CIDR6" ||
      ruleType === "GEOIP" ||
      ruleType === "GEOSITE"
    );
  }
  return ruleType === filterId;
}

function sceneCategoryForRule(
  r: CustomRule
): { key: string; title: string; order: number } {
  if (r.action === "DIRECT") {
    if (r.payload.includes("private")) {
      return { key: "lan-direct", title: "内网与局域网直连", order: 1 };
    }
    return { key: "cn-direct", title: "国内服务与网站直连", order: 8 };
  }
  if (r.action === "REJECT" || r.action === "广告拦截") {
    return { key: "reject", title: "广告与隐私拦截", order: 2 };
  }
  if (r.action === "AI 服务") {
    return { key: "ai", title: "AI 服务与 Google", order: 3 };
  }
  if (r.action === "Streaming 流媒体") {
    return { key: "streaming", title: "流媒体影音解锁", order: 4 };
  }
  if (r.action === "社交与通讯") {
    return { key: "social", title: "社交与即时通讯", order: 5 };
  }
  if (r.action === "开发与 GitHub") {
    return { key: "dev", title: "开发与 GitHub", order: 6 };
  }
  if (r.action === "苹果与微软" || r.action === "游戏平台") {
    return { key: "ecosystem", title: "苹果、微软与游戏平台", order: 7 };
  }
  return { key: "proxy-other", title: "海外通用代理", order: 9 };
}

export function RulesView({
  runtimeMode = "desktop",
  useClientRules,
  subscriptions,
  activeSingleSubId,
  proxyGroups,
  proxyGroupNames,
  rules,
  devicePolicies = [],
  ruleProviders,
  updatingProvider,
  searchQuery,
  onGoSettings,
  onGoDevices,
  onApplyBuiltinRuleset,
  onUpdateRuleProvider,
  onInspectRuleset,
  onMigrateRulesetEntry,
  onCreateRule,
  onEditRule,
  onDeleteRule,
  onToggleRule,
  onProbeNode,
}: RulesViewProps) {
  const [subTab, setSubTab] = useState<RulesSubTab>("manual");
  const [manualFilter, setManualFilter] = useState<string>("ALL");
  const isOpenWrt = runtimeMode === "openwrt";
  const canInspectRulesets = !isOpenWrt;
  const effectiveGroupNames = useMemo(() => {
    if (proxyGroupNames && proxyGroupNames.size > 0) return proxyGroupNames;
    return new Set(proxyGroups.map((g) => g.name));
  }, [proxyGroupNames, proxyGroups]);

  const [selectedSubId, setSelectedSubId] = useState<string>(
    activeSingleSubId || subscriptions[0]?.id || ""
  );
  const [inspection, setInspection] = useState<SubscriptionInspection | null>(null);

  // Cross-ruleset reverse lookup state (Tab 3)
  const [lookupInput, setLookupInput] = useState("");
  const [lookupDebounced, setLookupDebounced] = useState("");
  const [lookupResults, setLookupResults] = useState<RuleSetGlobalMatch[]>([]);
  const [lookupLoading, setLookupLoading] = useState(false);
  const [lookupError, setLookupError] = useState<string | null>(null);
  const lookupSeqRef = useRef(0);

  // Route simulation diagnostics state
  const [routeOpen, setRouteOpen] = useState(false);
  const [routeTarget, setRouteTarget] = useState("");
  const [routeContext, setRouteContext] = useState("");
  const [routeTesting, setRouteTesting] = useState(false);
  const [routeResult, setRouteResult] = useState<RouteTestResult | null>(null);
  const [testedContext, setTestedContext] = useState<string>("");
  const [routeError, setRouteError] = useState<string | null>(null);
  const routeSeqRef = useRef(0);

  // DNS / IPv6 / WebRTC leak test state
  const [leakOpen, setLeakOpen] = useState(false);
  const [leakTesting, setLeakTesting] = useState(false);
  const [leakResult, setLeakResult] = useState<LeakTestResult | null>(null);
  const [leakError, setLeakError] = useState<string | null>(null);
  const leakSeqRef = useRef(0);

  useEffect(() => {
    return () => {
      leakSeqRef.current += 1;
    };
  }, []);

  const runLeakCheck = async () => {
    const seq = ++leakSeqRef.current;
    setLeakOpen(true);
    setLeakTesting(true);
    setLeakError(null);
    try {
      const res = await api.runLeakTest();
      if (leakSeqRef.current === seq) {
        setLeakResult(res);
      }
    } catch (e) {
      if (leakSeqRef.current === seq) {
        const msg = (e instanceof Error ? e.message : String(e)).replace(/^Error:\s*/i, "");
        setLeakError(msg);
        setLeakResult(null);
      }
    } finally {
      if (leakSeqRef.current === seq) {
        setLeakTesting(false);
      }
    }
  };

  const runRouteTest = async (overrideTarget?: string) => {
    const target = (overrideTarget ?? routeTarget).trim();
    if (!target) return;
    const seq = ++routeSeqRef.current;
    if (overrideTarget !== undefined) setRouteTarget(overrideTarget);
    setRouteOpen(true);
    setRouteTesting(true);
    setRouteError(null);
    try {
      const res = await api.testRoute({
        target,
        processName: !isOpenWrt && routeContext.trim() ? routeContext.trim() : null,
        sourceIp: isOpenWrt && routeContext.trim() ? routeContext.trim() : null,
      });
      if (routeSeqRef.current !== seq) return;
      setTestedContext(routeContext.trim());
      setRouteResult(res);
    } catch (e) {
      if (routeSeqRef.current !== seq) return;
      setRouteError(String(e));
      setRouteResult(null);
    } finally {
      if (routeSeqRef.current === seq) {
        setRouteTesting(false);
      }
    }
  };

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setLookupDebounced(lookupInput.trim());
    }, 200);
    return () => window.clearTimeout(timer);
  }, [lookupInput]);

  useEffect(() => {
    if (subTab !== "providers" || !canInspectRulesets) return;
    if (!lookupDebounced) {
      setLookupResults([]);
      setLookupError(null);
      setLookupLoading(false);
      return;
    }
    const seq = ++lookupSeqRef.current;
    setLookupLoading(true);
    setLookupError(null);
    api
      .searchAllRulesets(lookupDebounced, 4)
      .then((res) => {
        if (seq !== lookupSeqRef.current) return;
        setLookupResults(res);
      })
      .catch((err) => {
        if (seq !== lookupSeqRef.current) return;
        setLookupError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (seq === lookupSeqRef.current) setLookupLoading(false);
      });
  }, [subTab, lookupDebounced, canInspectRulesets]);

  useEffect(() => {
    const exists = subscriptions.some((s) => s.id === selectedSubId);
    if (!exists && subscriptions.length > 0) {
      const preferred =
        subscriptions.find((s) => s.id === activeSingleSubId)?.id ||
        subscriptions[0].id;
      setSelectedSubId(preferred);
    } else if (subscriptions.length === 0 && selectedSubId) {
      setSelectedSubId("");
    }
  }, [activeSingleSubId, subscriptions, selectedSubId]);

  useEffect(() => {
    if (useClientRules || !selectedSubId) return;
    let alive = true;
    api
      .inspectSubscriptionConfig(selectedSubId)
      .then((res) => {
        if (alive) setInspection(res);
      })
      .catch(() => {
        if (alive) setInspection(null);
      });
    return () => {
      alive = false;
    };
  }, [useClientRules, selectedSubId]);

  const providerMap = useMemo(
    () => new Map(ruleProviders.map((p) => [p.name, p])),
    [ruleProviders]
  );

  // Map enabled builtin RULE-SET payload -> action for quick status display in Tab 3
  const providerActionMap = useMemo(() => {
    const m = new Map<string, string>();
    for (const r of rules) {
      if (r.enabled && r.ruleType === "RULE-SET" && !m.has(r.payload)) {
        m.set(r.payload, r.action);
      }
    }
    return m;
  }, [rules]);

  const manualRules = useMemo(
    () => rules.filter((r) => !isBuiltinRule(r)),
    [rules]
  );
  const builtinRules = useMemo(
    () => rules.filter((r) => isBuiltinRule(r)),
    [rules]
  );

  const activeDevicePolicyCount = useMemo(
    () =>
      devicePolicies.filter((d) => d.enabled && d.action && d.action !== "FOLLOW")
        .length,
    [devicePolicies]
  );

  const singleSubGroupNameSet = useMemo(
    () => new Set((inspection?.groups || []).map((g) => g.name)),
    [inspection]
  );

  const q = searchQuery.trim().toLowerCase();

  // Search-filtered manual rules (BEFORE sub-category filter) so top tab & sub-tab counts always match 100%
  const searchMatchedManualRules = useMemo(() => {
    if (!q) return manualRules;
    return manualRules.filter(
      (r) =>
        r.payload.toLowerCase().includes(q) ||
        r.action.toLowerCase().includes(q) ||
        r.comment.toLowerCase().includes(q) ||
        r.ruleType.toLowerCase().includes(q) ||
        ruleTypeZh(r.ruleType).includes(q)
    );
  }, [manualRules, q]);

  const visibleManualFilterTabs = useMemo(
    () =>
      isOpenWrt
        ? MANUAL_FILTER_TABS.filter((t) => t.id !== "PROCESS-NAME")
        : MANUAL_FILTER_TABS,
    [isOpenWrt]
  );

  const effectiveManualFilter =
    isOpenWrt && manualFilter === "PROCESS-NAME" ? "ALL" : manualFilter;

  const manualCategoryCounts = useMemo(() => {
    const counts: Record<string, number> = {};
    for (const t of visibleManualFilterTabs) {
      counts[t.id] = searchMatchedManualRules.filter((r) =>
        matchesManualCategory(r.ruleType, t.id)
      ).length;
    }
    return counts;
  }, [searchMatchedManualRules, visibleManualFilterTabs]);

  const filteredManualRules = useMemo(
    () =>
      searchMatchedManualRules.filter((r) =>
        matchesManualCategory(r.ruleType, effectiveManualFilter)
      ),
    [searchMatchedManualRules, effectiveManualFilter]
  );

  const builtinSceneGroups = useMemo(() => {
    const filtered = builtinRules.filter((r) => {
      if (!q) return true;
      return (
        r.payload.toLowerCase().includes(q) ||
        r.action.toLowerCase().includes(q) ||
        r.comment.toLowerCase().includes(q) ||
        r.ruleType.toLowerCase().includes(q) ||
        ruleTypeZh(r.ruleType).includes(q)
      );
    });
    const buckets = new Map<
      string,
      { key: string; title: string; order: number; items: CustomRule[] }
    >();
    for (const r of filtered) {
      const cat = sceneCategoryForRule(r);
      const entry = buckets.get(cat.key);
      if (entry) {
        entry.items.push(r);
      } else {
        buckets.set(cat.key, { ...cat, items: [r] });
      }
    }
    return Array.from(buckets.values()).sort((a, b) => a.order - b.order);
  }, [builtinRules, q]);

  const filteredBuiltinCount = useMemo(
    () => builtinSceneGroups.reduce((acc, g) => acc + g.items.length, 0),
    [builtinSceneGroups]
  );

  const inspectedRules = useMemo(() => {
    const list = inspection?.rules || [];
    if (!q) return list;
    return list.filter(
      (r) =>
        r.payload.toLowerCase().includes(q) ||
        r.target.toLowerCase().includes(q) ||
        r.ruleType.toLowerCase().includes(q)
    );
  }, [inspection, q]);

  const allProvidersList = useMemo(() => {
    const list: {
      name: string;
      label: string;
      live?: RuleProviderItem;
      action?: string;
    }[] = [];
    const seen = new Set<string>();
    for (const name of FEATURED_PROVIDER_NAMES) {
      seen.add(name);
      list.push({
        name,
        label: BUILTIN_PROVIDER_LABELS[name] || name,
        live: providerMap.get(name),
        action: providerActionMap.get(name),
      });
    }
    for (const p of ruleProviders) {
      if (seen.has(p.name)) continue;
      seen.add(p.name);
      list.push({
        name: p.name,
        label: BUILTIN_PROVIDER_LABELS[p.name] || p.name,
        live: p,
        action: providerActionMap.get(p.name),
      });
    }
    return list;
  }, [ruleProviders, providerMap, providerActionMap]);

  const displayedProviders = useMemo(() => {
    if (!q) return allProvidersList;
    return allProvidersList.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        p.label.toLowerCase().includes(q) ||
        (p.action || "").toLowerCase().includes(q)
    );
  }, [allProvidersList, q]);

  const totalEffectiveRuleCount = useMemo(() => {
    let total = 0;
    for (const r of rules) {
      if (!r.enabled) continue;
      if (r.ruleType === "RULE-SET") {
        total += providerMap.get(r.payload)?.ruleCount ?? 0;
      } else {
        total += 1;
      }
    }
    return total;
  }, [rules, providerMap]);

  const renderTargetBadge = (action: string) => {
    if (action === "DIRECT") {
      return <span className="badge badge-success">Direct 本地直连</span>;
    }
    if (action === "REJECT" || action === "广告拦截") {
      return (
        <span className="badge badge-error">
          {action === "REJECT" ? "REJECT 拦截" : action}
        </span>
      );
    }
    return <span className="badge badge-primary">{action}</span>;
  };

  const defaultFallbackTarget = useClientRules
    ? resolveFallbackTarget(proxyGroups)
    : inspection?.groups[0]?.name || "DIRECT";

  const primaryProxyTarget = useClientRules
    ? resolvePrimaryProxyTarget(proxyGroups)
    : inspection?.groups[0]?.name || "DIRECT";

  return (
    <div className="workspace-inner">
      {/* Row 1: Compact Match Priority Strip + Mode Capsule */}
      <section aria-label="规则匹配优先级" className="card rule-priority-bar">
        <div className="rule-priority-flow">
          <span className="rule-priority-label">匹配顺序</span>

          {isOpenWrt && (
            <>
              <button
                type="button"
                className="rule-priority-step clickable"
                onClick={() => onGoDevices?.()}
                title="点击前往管理 OpenWrt 局域网设备策略"
              >
                <MonitorSmartphone size={12} />
                <span>① 局域网设备策略</span>
                {activeDevicePolicyCount > 0 && (
                  <span className="mono" style={{ opacity: 0.85 }}>
                    ({activeDevicePolicyCount})
                  </span>
                )}
              </button>
              <span className="rule-priority-arrow">→</span>
            </>
          )}

          <button
            type="button"
            className={`rule-priority-step clickable ${subTab === "manual" ? "primary" : ""}`}
            onClick={() => setSubTab("manual")}
          >
            <span>{isOpenWrt ? "②" : "①"} 我的手动规则</span>
          </button>
          <span className="rule-priority-arrow">→</span>

          <button
            type="button"
            className={`rule-priority-step clickable ${subTab === "builtin" ? "primary" : ""}`}
            onClick={() => setSubTab("builtin")}
          >
            <span>
              {isOpenWrt ? "③" : "②"}{" "}
              {useClientRules ? "内置场景规则" : "订阅自带规则"}
            </span>
          </button>
          <span className="rule-priority-arrow">→</span>

          <span className="rule-priority-step muted">
            <span>
              {isOpenWrt ? "④" : "③"} 兜底 ({defaultFallbackTarget})
            </span>
          </span>
        </div>

        <div className="rule-priority-actions">
          {!isOpenWrt && (
            <button
              type="button"
              className={`mode-status-pill ${leakOpen ? "active" : ""}`}
              onClick={() => {
                if (!leakOpen && !leakResult && !leakTesting) {
                  void runLeakCheck();
                } else {
                  setLeakOpen((v) => !v);
                }
              }}
              title="一键检测 DNS、IPv6 与 WebRTC (UDP STUN) 是否存在泄露风险"
            >
              <ShieldCheck size={13} style={{ color: "var(--primary)" }} />
              <span>隐私泄露检测</span>
            </button>
          )}
          <button
            type="button"
            className={`mode-status-pill ${routeOpen ? "active" : ""}`}
            onClick={() => setRouteOpen((v) => !v)}
            title="输入任意域名或 IP，1 秒模拟查看命中哪条规则、走哪个策略组与最终出口节点"
          >
            <Compass size={13} style={{ color: "var(--primary)" }} />
            <span>分流模拟测试</span>
          </button>
          <button
            type="button"
            className="mode-status-pill"
            onClick={onGoSettings}
            title="前往「设置」页切换多合一合并 / 单订阅独占模式"
          >
            <span
              className={`mode-status-dot ${useClientRules ? "multi" : "single"}`}
            />
            <span>{useClientRules ? "多合一模式" : "单订阅模式"}</span>
            <ArrowRight size={12} style={{ opacity: 0.7 }} />
          </button>
        </div>
      </section>

      {/* Expandable Privacy / Leak Check Card */}
      {!isOpenWrt && leakOpen && (
        <section aria-label="DNS / IPv6 / WebRTC 泄露检测" className="card route-tester-card">
          <div className="route-tester-head">
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <ShieldCheck size={15} style={{ color: "var(--primary)", display: "block", flexShrink: 0 }} />
              <span style={{ fontWeight: 600, fontSize: 13.5 }}>DNS / IPv6 / WebRTC 泄露检测</span>
              {leakResult && !leakTesting && (
                <>
                  <span
                    className={`badge ${
                      leakResult.riskLevel === "safe"
                        ? "badge-success"
                        : leakResult.riskLevel === "warn"
                          ? "badge-warning"
                          : "badge-neutral"
                    }`}
                  >
                    {leakResult.riskLevel === "safe"
                      ? "未发现泄露"
                      : leakResult.riskLevel === "warn"
                        ? "存在泄露风险"
                        : "结果不完整"}
                  </span>
                  {leakResult.testedAt > 0 && (
                    <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      检测于 {new Date(leakResult.testedAt * 1000).toTimeString().slice(0, 8)}
                    </span>
                  )}
                </>
              )}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={leakTesting}
                onClick={() => void runLeakCheck()}
              >
                {leakTesting ? (
                  <Loader2 size={13} className="is-spinning" />
                ) : (
                  <RefreshCw size={13} />
                )}
                <span>{leakTesting ? "探测中…" : "重新检测"}</span>
              </button>
              <button
                type="button"
                className="btn btn-secondary btn-icon btn-sm"
                aria-label="收起泄露检测"
                onClick={() => setLeakOpen(false)}
              >
                <X size={13} />
              </button>
            </div>
          </div>

          {leakError && (
            <div className="form-error-banner" role="alert">
              {leakError}
            </div>
          )}

          {leakTesting && !leakResult && (
            <div
              className="sub-inset-box"
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                color: "var(--text-sub)",
                fontSize: 12.5,
              }}
            >
              <Loader2 size={14} className="is-spinning" style={{ flexShrink: 0 }} />
              <span>正在并行探测代理出口、直连出口、递归 DNS、IPv6 与 WebRTC UDP STUN…</span>
            </div>
          )}

          {leakResult && (
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 10,
                opacity: leakTesting ? 0.6 : 1,
                transition: "opacity 160ms ease",
              }}
            >
              <div style={{ fontSize: 12.5, color: "var(--text-sub)", lineHeight: 1.5 }}>
                {leakResult.summary}
              </div>
              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(auto-fit, minmax(210px, 1fr))",
                  gap: 8,
                }}
              >
                <div className="sub-inset-box" style={{ gap: 4 }}>
                  <div style={{ fontSize: 11.5, color: "var(--text-sub)" }}>代理出口 / 直连出口</div>
                  <div className="mono" style={{ fontSize: 12.5, overflowWrap: "anywhere" }}>
                    代理：{leakResult.proxyExitIp || "未获取"}
                    {leakResult.proxyExitCountry ? ` (${leakResult.proxyExitCountry})` : ""}
                  </div>
                  <div className="mono" style={{ fontSize: 12, color: "var(--text-sub)", overflowWrap: "anywhere" }}>
                    直连：{leakResult.directExitIp || "未获取"}
                    {leakResult.directExitCountry ? ` (${leakResult.directExitCountry})` : ""}
                  </div>
                </div>

                <div className="sub-inset-box" style={{ gap: 4 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                    <span style={{ fontSize: 11.5, color: "var(--text-sub)" }}>DNS 解析器</span>
                    <span
                      className={`badge ${
                        leakResult.dnsLeak === false
                          ? "badge-success"
                          : leakResult.dnsLeak === true
                            ? "badge-warning"
                            : "badge-neutral"
                      }`}
                      style={{ fontSize: 10.5 }}
                    >
                      {leakResult.dnsLeak === false
                        ? "正常"
                        : leakResult.dnsLeak === true
                          ? "疑似泄露"
                          : "仅参考"}
                    </span>
                  </div>
                  {leakResult.dnsServers.length > 0 ? (
                    leakResult.dnsServers.map((s) => (
                      <div key={s.ip} className="mono" style={{ fontSize: 12.5, overflowWrap: "anywhere" }}>
                        {s.ip}
                        {s.country ? ` · ${s.country}` : ""}
                      </div>
                    ))
                  ) : (
                    <div style={{ fontSize: 12, color: "var(--text-sub)" }}>未探测到 DNS 解析器</div>
                  )}
                  {leakResult.dnsNote && (
                    <div style={{ fontSize: 11.5, color: "var(--text-sub)", lineHeight: 1.45 }}>
                      {leakResult.dnsNote}
                    </div>
                  )}
                </div>

                <div className="sub-inset-box" style={{ gap: 4 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                    <span style={{ fontSize: 11.5, color: "var(--text-sub)" }}>IPv6 泄露</span>
                    <span
                      className={`badge ${
                        leakResult.ipv6Leak === false
                          ? "badge-success"
                          : leakResult.ipv6Leak === true
                            ? "badge-warning"
                            : "badge-neutral"
                      }`}
                      style={{ fontSize: 10.5 }}
                    >
                      {leakResult.ipv6Leak === false
                        ? "未泄露"
                        : leakResult.ipv6Leak === true
                          ? "疑似绕过"
                          : "仅参考"}
                    </span>
                  </div>
                  <div className="mono" style={{ fontSize: 12, overflowWrap: "anywhere" }}>
                    直连：{leakResult.ipv6AddressDirect || "无公网 IPv6"}
                  </div>
                  <div className="mono" style={{ fontSize: 12, color: "var(--text-sub)", overflowWrap: "anywhere" }}>
                    代理：{leakResult.ipv6AddressProxy || "无公网 IPv6"}
                  </div>
                </div>

                <div className="sub-inset-box" style={{ gap: 4 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                    <span style={{ fontSize: 11.5, color: "var(--text-sub)" }}>WebRTC (UDP STUN)</span>
                    <span
                      className={`badge ${
                        leakResult.webrtcLeak === false
                          ? "badge-success"
                          : leakResult.webrtcLeak === true
                            ? "badge-warning"
                            : "badge-neutral"
                      }`}
                      style={{ fontSize: 10.5 }}
                    >
                      {leakResult.webrtcLeak === false
                        ? "一致"
                        : leakResult.webrtcLeak === true
                          ? "暴露直连"
                          : "未知"}
                    </span>
                  </div>
                  <div className="mono" style={{ fontSize: 12.5, overflowWrap: "anywhere" }}>
                    {leakResult.webrtcMappedIp || "未获取"}
                  </div>
                  {leakResult.webrtcNote && (
                    <div style={{ fontSize: 11.5, color: "var(--text-sub)", lineHeight: 1.45 }}>
                      {leakResult.webrtcNote}
                    </div>
                  )}
                </div>
              </div>
            </div>
          )}
        </section>
      )}

      {/* Expandable Route Simulation Diagnostics Bar */}
      {routeOpen && (
        <section aria-label="分流模拟诊断" className="card route-tester-card">
          <div className="route-tester-head">
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <Compass size={15} style={{ color: "var(--primary)" }} />
              <span style={{ fontWeight: 600, fontSize: 13.5 }}>分流模拟诊断器</span>
              <span style={{ fontSize: 12, color: "var(--text-sub)" }}>
                输入域名、网址或 IP，按真实优先级模拟命中规则与当前出口节点
              </span>
            </div>
            <div className="route-tester-presets">
              {["claude.ai", "antigravity.google", "github.com", "baidu.com"].map((sample) => (
                <button
                  key={sample}
                  type="button"
                  className="route-sample-chip mono"
                  onClick={() => void runRouteTest(sample)}
                >
                  {sample}
                </button>
              ))}
            </div>
          </div>

          <div className="route-tester-inputs">
            <div className="ruleset-search-box" style={{ flex: 2, minWidth: 220 }}>
              <Search size={14} className="ruleset-search-icon" />
              <input
                className="ruleset-search-input mono"
                placeholder="输入域名、URL 或 IP（如 claude.ai / 114.114.114.114）..."
                value={routeTarget}
                onChange={(e) => setRouteTarget(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void runRouteTest();
                }}
              />
            </div>

            {isOpenWrt && devicePolicies.length > 0 ? (
              <div style={{ width: 200 }}>
                <SelectMenu
                  compact
                  ariaLabel="可选模拟局域网设备"
                  value={routeContext}
                  onChange={setRouteContext}
                  options={[
                    { value: "", label: "不指定来源设备" },
                    ...devicePolicies.map((d) => ({
                      value: d.ip.split("/")[0],
                      label: `${d.name || d.ip} (${d.ip})`,
                    })),
                  ]}
                />
              </div>
            ) : (
              <input
                className="input mono"
                style={{ width: 196 }}
                placeholder={isOpenWrt ? "可选：来源设备 IP" : "可选：模拟进程名（如 chrome）"}
                value={routeContext}
                onChange={(e) => setRouteContext(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void runRouteTest();
                }}
              />
            )}

            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={routeTesting || !routeTarget.trim()}
              onClick={() => void runRouteTest()}
            >
              {routeTesting ? (
                <Loader2 size={13} className="is-spinning" />
              ) : (
                <Compass size={13} />
              )}
              <span>测试命中</span>
            </button>
          </div>

          {routeError && <div className="form-error-banner">{routeError}</div>}

          {routeResult && (
            <div className="route-result-box">
              <RoutePipeline
                stages={buildRouteTestPipelineStages(
                  routeResult,
                  testedContext,
                  isOpenWrt,
                  effectiveGroupNames
                )}
                note={
                  [
                    routeResult.matchedComment || `目标：${routeResult.normalizedTarget}`,
                    routeResult.notes.length > 0 ? routeResult.notes[0] : "",
                  ]
                    .filter(Boolean)
                    .join(" · ")
                }
                onProbeNode={onProbeNode}
                actions={
                  <button
                    type="button"
                    className="btn btn-tint btn-xs"
                    onClick={() => {
                      const isV4 = routeResult.targetKind === "ipv4";
                      const isV6 = routeResult.targetKind === "ipv6";
                      onMigrateRulesetEntry({
                        id: "",
                        ruleType: isV4 ? "IP-CIDR" : isV6 ? "IP-CIDR6" : "DOMAIN-SUFFIX",
                        payload: isV4
                          ? `${routeResult.normalizedTarget}/32`
                          : isV6
                            ? `${routeResult.normalizedTarget}/128`
                            : routeResult.normalizedTarget,
                        action: routeResult.action === "DIRECT" ? primaryProxyTarget : "DIRECT",
                        enabled: true,
                        comment: `从分流诊断覆写（原命中 ${routeResult.action}）`,
                        noResolve: isV4 || isV6,
                      });
                    }}
                  >
                    <Plus size={12} />
                    <span>覆写为我的规则</span>
                  </button>
                }
              />
            </div>
          )}
        </section>
      )}

      {/* Row 2: Tab Switcher Bar */}
      <section aria-label="规则分类切换" className="card proxies-util-bar">
        <SlidingTabs
          activeKey={subTab}
          syncKey={`${searchMatchedManualRules.length}-${useClientRules ? filteredBuiltinCount : inspectedRules.length}-${displayedProviders.length}`}
          role="tablist"
          aria-label="规则分区"
          className="seg-tabs"
        >
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "manual"}
            className={`seg-btn ${subTab === "manual" ? "active-blue" : ""}`}
            onClick={() => setSubTab("manual")}
          >
            <Sparkles size={14} />
            <span>我的规则 ({searchMatchedManualRules.length})</span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={subTab === "builtin"}
            className={`seg-btn ${subTab === "builtin" ? "active-blue" : ""}`}
            onClick={() => setSubTab("builtin")}
          >
            <ShieldCheck size={14} />
            <span>
              {useClientRules
                ? `内置场景规则 (${filteredBuiltinCount})`
                : `订阅自带规则 (${inspectedRules.length})`}
            </span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={subTab === "providers"}
            className={`seg-btn ${subTab === "providers" ? "active-blue" : ""}`}
            onClick={() => setSubTab("providers")}
          >
            <Database size={14} />
            <span>内置规则集 ({displayedProviders.length})</span>
          </button>
        </SlidingTabs>

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          {subTab === "manual" && (
            <button type="button" className="btn btn-primary btn-sm" onClick={onCreateRule}>
              <Plus size={14} />
              <span>新增规则</span>
            </button>
          )}

          {subTab === "builtin" && useClientRules && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={onApplyBuiltinRuleset}
              title="恢复客户端内置策略分组与推荐规则（保留你的手动规则）"
            >
              <RotateCcw size={13} />
              <span>恢复推荐内置</span>
            </button>
          )}

          {subTab === "builtin" && !useClientRules && (
            <div style={{ width: 184 }}>
              <SelectMenu
                compact
                ariaLabel="查看订阅自带规则"
                value={selectedSubId}
                onChange={setSelectedSubId}
                options={
                  subscriptions.length > 0
                    ? subscriptions.map((s) => ({ value: s.id, label: s.name }))
                    : [{ value: "", label: "暂无订阅" }]
                }
              />
            </div>
          )}
        </div>
      </section>

      {/* Tab 1: My Manual Rules */}
      {subTab === "manual" && (
        <section aria-label="我的手动规则" className="card rule-section-card">
          <div className="rule-section-head">
            <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <h2 className="section-title">我的规则（手动添加）</h2>
                <span className="badge badge-primary mono">
                  {manualRules.filter((r) => r.enabled).length} / {manualRules.length} 条启用
                </span>
                <span className="badge badge-neutral" style={{ fontSize: 11 }}>
                  多合一与单订阅均置顶生效
                </span>
              </div>
              <p className="section-sub">
                {isOpenWrt
                  ? "手动新增的域名或 IP 规则始终优先于内置与订阅规则命中，也可在「连接」页一键按域名添加。"
                  : "手动新增的域名、进程或 IP 规则始终优先命中；支持从「连接」页按域名/进程建规则，或从「内置规则集」单条迁入覆写。"}
              </p>
            </div>
          </div>

          {manualRules.length > 0 && (
            <div className="rule-sub-toolbar">
              <SlidingTabs
                activeKey={effectiveManualFilter}
                syncKey={visibleManualFilterTabs.map((t) => `${t.id}:${manualCategoryCounts[t.id] ?? 0}`).join(",")}
                role="tablist"
                aria-label="我的规则筛选"
                className="seg-tabs"
              >
                {visibleManualFilterTabs.map((t) => (
                  <button
                    key={t.id}
                    type="button"
                    role="tab"
                    aria-selected={effectiveManualFilter === t.id}
                    className={`seg-btn compact ${effectiveManualFilter === t.id ? "active-white" : ""}`}
                    onClick={() => setManualFilter(t.id)}
                  >
                    <span>
                      {t.label} ({manualCategoryCounts[t.id] ?? 0})
                    </span>
                  </button>
                ))}
              </SlidingTabs>
            </div>
          )}

          {manualRules.length === 0 ? (
            <div className="empty-state-box" style={{ padding: "36px 16px" }}>
              <div style={{ fontWeight: 600, fontSize: 14, color: "var(--text)" }}>
                还没有手动添加的分流规则
              </div>
              <div style={{ fontSize: 12.5 }}>
                {isOpenWrt
                  ? "点击上方「新增规则」，或在「连接」页点击任意目标域名一键创建专属直连或代理规则。"
                  : "点击上方「新增规则」，或在「连接」页点击任意目标域名 / 进程一键创建专属直连或代理规则。"}
              </div>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                style={{ marginTop: 4 }}
                onClick={onCreateRule}
              >
                <Plus size={14} />
                <span>新增第一条规则</span>
              </button>
            </div>
          ) : filteredManualRules.length === 0 ? (
            <div className="empty-state-box" style={{ padding: "28px 16px" }}>
              <div style={{ fontSize: 13 }}>当前筛选条件下没有匹配的手动规则</div>
            </div>
          ) : (
            <div className="rule-row-list">
              {filteredManualRules.map((r) => {
                const inactiveInSingle =
                  !useClientRules &&
                  (r.ruleType === "RULE-SET" ||
                    (r.action !== "DIRECT" &&
                      r.action !== "REJECT" &&
                      !singleSubGroupNameSet.has(r.action)));

                return (
                  <div
                    key={r.id}
                    className={`rule-item-row ${r.enabled ? "" : "disabled"}`}
                    onClick={() => onEditRule(r)}
                  >
                    <div className="rule-item-main">
                      <div className="rule-item-primary">
                        <span className="rule-item-payload mono">{r.payload}</span>
                        <span className="tag-square badge-primary" style={{ fontSize: 10.5 }}>
                          {ruleTypeZh(r.ruleType)}
                        </span>
                        <span className="rule-syntax-pill mono">{r.ruleType}</span>
                        {r.noResolve && (
                          <span className="rule-syntax-pill mono">no-resolve</span>
                        )}
                        {inactiveInSingle && (
                          <span
                            className="tag-square badge-warning"
                            style={{ fontSize: 10 }}
                            title="当前单订阅中不含该目标策略组，切回多合一模式或改为 DIRECT/订阅内分组后生效"
                          >
                            单订阅下未匹配目标组
                          </span>
                        )}
                      </div>
                      <div className="rule-item-desc">
                        {r.comment || `按${ruleTypeZh(r.ruleType)}定向分流至 ${r.action}`}
                      </div>
                    </div>

                    <div
                      className="rule-item-right"
                      onClick={(e) => e.stopPropagation()}
                    >
                      {renderTargetBadge(r.action)}
                      <button
                        type="button"
                        className="win-btn"
                        title="编辑规则"
                        aria-label={`编辑 ${r.payload}`}
                        onClick={() => onEditRule(r)}
                      >
                        <Pencil size={13} />
                      </button>
                      {onDeleteRule && (
                        <button
                          type="button"
                          className="win-btn close"
                          title="删除规则"
                          aria-label={`删除 ${r.payload}`}
                          onClick={() => onDeleteRule(r)}
                        >
                          <Trash2 size={13} />
                        </button>
                      )}
                      <button
                        type="button"
                        role="switch"
                        aria-checked={r.enabled}
                        aria-label={`开关 ${r.payload}`}
                        className="switch sm"
                        onClick={() => onToggleRule(r.id, !r.enabled)}
                      >
                        <span className="switch-thumb" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      )}

      {/* Tab 2: Builtin Scene Rules (Multi-Sub) OR Subscription Native Rules (Single-Sub) */}
      {subTab === "builtin" && (
        <section aria-label="内置场景或订阅规则" className="card rule-section-card">
          <div className="rule-section-head">
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <h2 className="section-title">
                {useClientRules ? "内置场景规则（多合一）" : "订阅自带规则（只读）"}
              </h2>
              {useClientRules ? (
                <>
                  <span className="badge badge-neutral mono">
                    {builtinRules.filter((r) => r.enabled).length} / {builtinRules.length} 项启用
                  </span>
                  {totalEffectiveRuleCount > rules.length && (
                    <span className="badge badge-primary mono">
                      含 {totalEffectiveRuleCount.toLocaleString()} 条域名/IP
                    </span>
                  )}
                </>
              ) : (
                <span className="badge badge-neutral mono">
                  共 {inspection?.totalRules ?? 0} 条
                </span>
              )}
            </div>
          </div>

          <div className="rule-builtin-body">
            {useClientRules ? (
              builtinSceneGroups.length === 0 ? (
                <div className="empty-state-box" style={{ padding: "28px 16px" }}>
                  <div style={{ fontSize: 13 }}>没有匹配的内置场景规则</div>
                </div>
              ) : (
                builtinSceneGroups.map((group) => (
                  <div key={group.key} className="rule-scene-block">
                    <div className="rule-scene-header">
                      <span className="rule-scene-title">{group.title}</span>
                      <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {group.items.filter((i) => i.enabled).length}/{group.items.length}
                      </span>
                    </div>
                    <div className="rule-row-list">
                      {group.items.map((r) => {
                        const liveCnt =
                          r.ruleType === "RULE-SET"
                            ? providerMap.get(r.payload)?.ruleCount ?? 0
                            : 0;
                        return (
                          <div
                            key={r.id}
                            className={`rule-item-row compact ${r.enabled ? "" : "disabled"}`}
                            onClick={() => onEditRule(r)}
                            title={`${r.ruleType},${r.payload},${r.action}${r.noResolve ? ",no-resolve" : ""}`}
                          >
                            <div className="rule-item-main">
                              <div className="rule-item-primary">
                                <span className="rule-item-title-zh">
                                  {r.comment || r.payload}
                                </span>
                                {liveCnt > 0 && (
                                  <span className="rule-syntax-pill mono">
                                    {liveCnt.toLocaleString()} 条
                                  </span>
                                )}
                              </div>
                              <div className="rule-item-syntax-sub mono">
                                <span>{ruleTypeZh(r.ruleType)}</span>
                                <span>·</span>
                                <span>
                                  {r.ruleType},{r.payload}
                                  {r.noResolve ? ",no-resolve" : ""}
                                </span>
                              </div>
                            </div>

                            <div
                              className="rule-item-right"
                              onClick={(e) => e.stopPropagation()}
                            >
                              {canInspectRulesets && r.ruleType === "RULE-SET" && (
                                <button
                                  type="button"
                                  className="btn btn-secondary btn-xs"
                                  title={`查看内置规则集 ${r.payload} 内的域名 / IP 明细`}
                                  onClick={() => onInspectRuleset(r.payload, r.action)}
                                >
                                  <Eye size={12} />
                                  <span>查看名单</span>
                                </button>
                              )}
                              {renderTargetBadge(r.action)}
                              <button
                                type="button"
                                role="switch"
                                aria-checked={r.enabled}
                                aria-label={`开关 ${r.comment || r.payload}`}
                                className="switch sm"
                                onClick={() => onToggleRule(r.id, !r.enabled)}
                              >
                                <span className="switch-thumb" />
                              </button>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                ))
              )
            ) : inspectedRules.length === 0 ? (
              <div className="empty-state-box" style={{ padding: "28px 16px" }}>
                <div style={{ fontSize: 13 }}>当前订阅暂未解析到匹配规则</div>
              </div>
            ) : (
              <div className="rule-row-list">
                {inspectedRules.map((ir, idx) => (
                  <div
                    key={`${ir.ruleType}-${ir.payload}-${idx}`}
                    className="rule-item-row compact readonly"
                  >
                    <div className="rule-item-main">
                      <div className="rule-item-primary">
                        <span className="rule-item-payload mono">{ir.payload}</span>
                        <span className="rule-syntax-pill mono">{ir.ruleType}</span>
                      </div>
                    </div>
                    <div className="rule-item-right">
                      {renderTargetBadge(ir.target)}
                      <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        只读
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            )}

            {useClientRules && (
              <div className="rule-fallback-row">
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <span className="tag-square badge-primary mono">MATCH</span>
                  <span style={{ fontSize: 12.5, fontWeight: 500, color: "var(--text)" }}>
                    兜底策略：未命中以上任何规则时默认走
                  </span>
                </div>
                {renderTargetBadge(defaultFallbackTarget)}
              </div>
            )}
          </div>
        </section>
      )}

      {/* Tab 3: Builtin Rule Sets (Unified Terminology + Cross-Ruleset Reverse Lookup + Viewer) */}
      {subTab === "providers" && (
        <section aria-label="内置规则集" className="card rule-section-card">
          <div className="rule-section-head">
            <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <h2 className="section-title">内置规则集</h2>
                <span className="badge badge-neutral mono">
                  {q
                    ? `匹配 ${displayedProviders.length} / ${allProvidersList.length} 份规则集`
                    : `共 ${allProvidersList.length} 份规则集`}
                </span>
                {!useClientRules && (
                  <span className="badge badge-warning">
                    {canInspectRulesets
                      ? "当前为单订阅模式 · 仍可反查并迁入「我的规则」"
                      : "当前为单订阅模式 · 仅多合一模式下生效"}
                  </span>
                )}
                <HelpTip
                  title="内置规则集说明"
                  summary="已内置于客户端，支持离线生效与在线同步更新；规则集是域名/IP 名单，『内置场景规则』负责引用这些名单并指定分流策略。"
                  scenario={
                    canInspectRulesets
                      ? `点击任意规则集可按需检索十万级域名/IP 条目，也可在下方输入框跨全部 ${allProvidersList.length} 份规则集反查单个域名或 IP 的归属与策略。`
                      : "OpenWrt 端为控制路由器内存占用，默认直接由 Mihomo 内核加载二进制规则集，界面提供同步更新与状态展示。"
                  }
                  recommend={
                    canInspectRulesets
                      ? "如需修改个别网站或 IP 的分流，直接点击条目右侧「迁入我的规则」覆写即可，无需改写只读规则集。"
                      : "如需覆写个别域名或 IP 的分流，直接在「我的规则」页手动新增高优先级规则即可。"
                  }
                />
              </div>
              <p className="section-sub">
                {canInspectRulesets
                  ? "已内置于客户端，支持离线生效与在线同步更新；规则集是域名/IP 名单，点击任意卡片可查阅检索并一键迁入「我的规则」覆写。"
                  : "已内置于客户端，支持离线生效与在线同步更新；OpenWrt 端为节省路由器内存，仅提供状态展示与在线同步。"}
              </p>
            </div>
          </div>

          <div className="rule-manage-body">
            {/* Cross-All-Rulesets Reverse Lookup (Desktop Only) */}
            {canInspectRulesets && (
            <div className="ruleset-global-search-box">
              <div className="ruleset-global-search-row">
                <label className="ruleset-search-box" style={{ flex: 1 }}>
                  <Search size={14} className="ruleset-search-icon" />
                  <input
                    type="text"
                    className="ruleset-search-input mono"
                    placeholder={`跨全部 ${allProvidersList.length} 份内置规则集反查域名或 IP（如 api.openai.com、baidu.com、114.114.114.114）...`}
                    value={lookupInput}
                    onChange={(e) => setLookupInput(e.target.value)}
                  />
                  {lookupInput && (
                    <button
                      type="button"
                      className="topbar-search-clear"
                      aria-label="清空跨规则集反查"
                      onClick={() => setLookupInput("")}
                    >
                      <X size={12} />
                    </button>
                  )}
                </label>
                {lookupLoading && (
                  <span className="badge badge-neutral">
                    <Loader2 size={12} className="is-spinning" />
                    <span>检索中...</span>
                  </span>
                )}
              </div>

              {lookupError && (
                <div className="form-error-banner" role="alert">
                  {lookupError}
                </div>
              )}

              {lookupDebounced && !lookupLoading && !lookupError && (
                <div className="ruleset-global-results">
                  {lookupResults.length === 0 ? (
                    <div className="ruleset-global-empty">
                      全部 {allProvidersList.length} 份内置规则集中均未找到匹配「{lookupDebounced}」的条目（将按兜底策略{" "}
                      <strong>{defaultFallbackTarget}</strong> 处理）。
                    </div>
                  ) : (
                    lookupResults.map((hit) => {
                      const hitLabel = BUILTIN_PROVIDER_LABELS[hit.name] || hit.name;
                      return (
                        <div key={hit.name} className="ruleset-global-hit">
                          <div className="ruleset-global-hit-head">
                            <div className="ruleset-global-hit-title">
                              <span style={{ fontWeight: 600, fontSize: 13, color: "var(--text)" }}>
                                {hitLabel}
                              </span>
                              <span className="rule-syntax-pill mono">{hit.name}</span>
                              <span className="badge badge-neutral mono">
                                命中 {hit.matchedCount.toLocaleString()} 条
                              </span>
                              {hit.action ? (
                                renderTargetBadge(hit.action)
                              ) : (
                                <span className="badge badge-neutral">未绑定场景规则</span>
                              )}
                            </div>
                            <button
                              type="button"
                              className="btn btn-secondary btn-xs"
                              onClick={() =>
                                onInspectRuleset(hit.name, hit.action, lookupDebounced)
                              }
                            >
                              <Eye size={12} />
                              <span>查看全部 ({hit.matchedCount})</span>
                            </button>
                          </div>

                          <div className="ruleset-global-samples">
                            {hit.sampleEntries.map((entry) => {
                              const draft = convertRulesetEntryToRuleDraft(
                                entry,
                                hit.behavior,
                                hit.name,
                                hit.action,
                                primaryProxyTarget
                              );
                              const existing = findExistingManualRule(
                                manualRules,
                                draft.ruleType,
                                draft.payload
                              );
                              return (
                                <div key={`${hit.name}-${entry}`} className="ruleset-sample-chip">
                                  <span className="mono" style={{ fontSize: 12 }}>
                                    {entry}
                                  </span>
                                  {existing ? (
                                    <button
                                      type="button"
                                      className={`ruleset-sample-act ${existing.enabled ? "done" : "muted"}`}
                                      title={
                                        existing.enabled
                                          ? `已在我的规则中（${existing.action}），点击编辑`
                                          : `已在我的规则中但当前已停用（${existing.action}），点击编辑`
                                      }
                                      onClick={() => onEditRule(existing)}
                                    >
                                      {existing.enabled && <CheckCircle2 size={11} />}
                                      <span>
                                        {existing.enabled
                                          ? `已有（${existing.action}）`
                                          : `已停用（${existing.action}）`}
                                      </span>
                                    </button>
                                  ) : (
                                    <button
                                      type="button"
                                      className="ruleset-sample-act"
                                      title="迁入我的规则并覆写策略"
                                      onClick={() => onMigrateRulesetEntry(draft)}
                                    >
                                      <ArrowUpRight size={11} />
                                      <span>迁入</span>
                                    </button>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        </div>
                      );
                    })
                  )}
                </div>
              )}
            </div>
            )}

            {/* Builtin Rule Set Cards Grid */}
            {displayedProviders.length === 0 ? (
              <div className="empty-state-box" style={{ padding: "24px 16px" }}>
                <div style={{ fontSize: 13 }}>没有匹配的内置规则集</div>
                {canInspectRulesets && q && (
                  <button
                    type="button"
                    className="btn btn-tint btn-sm"
                    style={{ marginTop: 6 }}
                    onClick={() => setLookupInput(searchQuery.trim())}
                  >
                    <Search size={13} />
                    <span>跨内置规则集反查「{searchQuery.trim()}」</span>
                  </button>
                )}
              </div>
            ) : (
              <div className="rule-provider-strip">
                {displayedProviders.map((item) => {
                  const behaviorTag =
                    item.live?.behavior === "ipcidr" ||
                    (!item.live?.behavior && item.name.includes("ip"))
                      ? "IP 网段"
                      : "域名";
                  return (
                    <div
                      key={item.name}
                      className={`rule-provider-pill ${canInspectRulesets ? "clickable" : ""}`}
                      role={canInspectRulesets ? "button" : undefined}
                      tabIndex={canInspectRulesets ? 0 : undefined}
                      onClick={
                        canInspectRulesets
                          ? () => onInspectRuleset(item.name, item.action)
                          : undefined
                      }
                      onKeyDown={
                        canInspectRulesets
                          ? (e) => {
                              if (e.key === "Enter" || e.key === " ") {
                                e.preventDefault();
                                onInspectRuleset(item.name, item.action);
                              }
                            }
                          : undefined
                      }
                      title={
                        canInspectRulesets
                          ? `点击查看与搜索内置规则集 ${item.name} 的全部条目`
                          : item.name
                      }
                    >
                      <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: 1 }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                          <span
                            style={{
                              fontSize: 12.5,
                              fontWeight: 600,
                              color: "var(--text)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {item.label}
                          </span>
                          <span className="rule-syntax-pill mono" style={{ flexShrink: 0 }}>
                            {behaviorTag}
                          </span>
                        </div>
                        <span className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                          {item.live && item.live.ruleCount > 0
                            ? `${item.live.ruleCount.toLocaleString()} 条 · ${formatProviderTime(item.live.updatedAt)}`
                            : `${item.name} · ${formatProviderTime(item.live?.updatedAt)}`}
                        </span>
                      </div>

                      <div
                        style={{ display: "inline-flex", alignItems: "center", gap: 4, flexShrink: 0 }}
                        onClick={(e) => e.stopPropagation()}
                      >
                        {canInspectRulesets && (
                          <button
                            type="button"
                            className="win-btn"
                            title={`查看 ${item.label} 明细`}
                            aria-label={`查看 ${item.name}`}
                            onClick={() => onInspectRuleset(item.name, item.action)}
                          >
                            <Eye size={13} />
                          </button>
                        )}
                        <button
                          type="button"
                          className="win-btn"
                          disabled={updatingProvider === item.name}
                          title={`在线同步更新内置规则集 ${item.name}`}
                          aria-label={`更新 ${item.name}`}
                          onClick={() => onUpdateRuleProvider(item.name)}
                        >
                          <RefreshCw
                            size={13}
                            className={updatingProvider === item.name ? "is-spinning" : ""}
                          />
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </section>
      )}
    </div>
  );
}
