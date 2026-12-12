import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  CheckCircle2,
  GitFork,
  Globe2,
  Laptop,
  Link2,
  Loader2,
  Search,
  Server,
  Sparkles,
  Zap,
} from "lucide-react";
import { api } from "../lib/api";
import { detectNodeGeoRegion } from "../lib/geoNodes";
import {
  delayBadgeClass,
  getNodeSourceKey,
  getNodeSourceLabel,
  isPhysicalNode,
  splitNodePrefix,
} from "../lib/proxyNodes";
import type {
  CustomNode,
  ParsedNodePreview,
  ProxiesOverview,
  ProxyNodeItem,
  Subscription,
} from "../types";
import { HelpTip } from "./HelpTip";
import { Modal } from "./Modal";
import { SelectMenu, type SelectOption } from "./SelectMenu";
import { SlidingTabs } from "./SlidingTabs";

export type ChainPresetKind = "ai" | "streaming" | "standalone" | null;

interface CustomNodeModalProps {
  open: boolean;
  editing: CustomNode | null;
  preset?: ChainPresetKind;
  proxies: ProxiesOverview;
  subscriptions: Subscription[];
  groupNames: string[];
  existingCustomNodes: CustomNode[];
  onClose: () => void;
  onSave: (node: CustomNode, selectAfterSave: boolean) => Promise<void>;
}

const DEFAULT_AI_GROUPS = ["AI 服务"];
const DEFAULT_STREAMING_GROUPS = ["Streaming 流媒体"];

export function CustomNodeModal({
  open,
  editing,
  preset = null,
  proxies,
  subscriptions,
  groupNames,
  existingCustomNodes,
  onClose,
  onSave,
}: CustomNodeModalProps) {
  const [source, setSource] = useState<"existing" | "uri">("existing");
  const [name, setName] = useState("");
  const [uriInput, setUriInput] = useState("");
  const [manualMode, setManualMode] = useState(false);
  const [manualProto, setManualProto] = useState<"socks5" | "http">("socks5");
  const [manualHost, setManualHost] = useState("");
  const [manualPort, setManualPort] = useState("1080");
  const [manualUser, setManualUser] = useState("");
  const [manualPass, setManualPass] = useState("");

  const [parsedList, setParsedList] = useState<ParsedNodePreview[]>([]);
  const [parsing, setParsing] = useState(false);

  // Existing node picker state
  const [nodeSearch, setNodeSearch] = useState("");
  const [nodeSubFilter, setNodeSubFilter] = useState("__all__");
  const [selectedExistingNode, setSelectedExistingNode] = useState<string>("");
  const [selectedExistingSubId, setSelectedExistingSubId] = useState<string | null>(null);

  // Step 2: Chain relay (dialer-proxy)
  const [useChain, setUseChain] = useState(true);
  const [dialerProxy, setDialerProxy] = useState("");

  // Step 3: Target groups & options
  const [targetGroups, setTargetGroups] = useState<string[]>([]);
  const [selectAfterSave, setSelectAfterSave] = useState(true);
  const [comment, setComment] = useState("");

  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // All physical subscription nodes available as landing OR front relay
  const subscriptionNodes = useMemo<ProxyNodeItem[]>(() => {
    const map = new Map<string, ProxyNodeItem>();
    const rawList =
      proxies.allNodes && proxies.allNodes.length > 0
        ? proxies.allNodes
        : proxies.groups.flatMap((g) => g.nodes);
    for (const n of rawList) {
      if (!isPhysicalNode(n)) continue;
      if (n.subscriptionId === "__custom__") continue;
      if (!map.has(n.name)) map.set(n.name, n);
    }
    return Array.from(map.values());
  }, [proxies]);

  const selectableGroups = useMemo(() => {
    const filtered = groupNames.filter(
      (g) => g !== "DIRECT" && g !== "REJECT" && g !== "广告拦截" && !g.startsWith("__Mio")
    );
    return filtered.length > 0 ? filtered : ["Proxy 节点选择", "AI 服务"];
  }, [groupNames]);

  const frontRelayOptions = useMemo<SelectOption[]>(() => {
    const opts: SelectOption[] = [];
    // Strategy groups first (dynamic auto-switching front relay)
    for (const g of selectableGroups) {
      opts.push({
        value: g,
        label: `[策略组] ${g}`,
      });
    }
    // Fastest physical subscription nodes (excluding currently chosen existing landing node)
    const sortedNodes = [...subscriptionNodes]
      .filter((n) => !(source === "existing" && n.name === selectedExistingNode))
      .sort((a, b) => (a.delay ?? 99999) - (b.delay ?? 99999));
    for (const n of sortedNodes) {
      const p = splitNodePrefix(n.name);
      const delayStr = n.delay && n.delay > 0 ? ` · ${n.delay}ms` : "";
      opts.push({
        value: n.name,
        label: `${p.source ? `[${p.source}] ` : ""}${p.label}${delayStr}`,
      });
    }
    // Also allow chaining through another existing custom node
    for (const cn of existingCustomNodes) {
      if (cn.enabled && cn.id !== editing?.id && cn.name !== name.trim()) {
        opts.push({
          value: cn.name,
          label: `[自建节点] ${cn.name}`,
        });
      }
    }
    return opts;
  }, [
    selectableGroups,
    subscriptionNodes,
    source,
    selectedExistingNode,
    existingCustomNodes,
    editing,
    name,
  ]);

  const subFilterOptions = useMemo<SelectOption[]>(() => {
    const counts = new Map<string, { label: string; count: number }>();
    for (const n of subscriptionNodes) {
      const k = getNodeSourceKey(n);
      const l = getNodeSourceLabel(n);
      if (k && l) {
        const cur = counts.get(k);
        if (cur) cur.count += 1;
        else counts.set(k, { label: l, count: 1 });
      }
    }
    return [
      { value: "__all__", label: `全部订阅 (${subscriptionNodes.length})` },
      ...Array.from(counts.entries()).map(([k, v]) => ({
        value: k,
        label: `${v.label} (${v.count})`,
      })),
    ];
  }, [subscriptionNodes]);

  const filteredExistingNodes = useMemo(() => {
    const q = nodeSearch.trim().toLowerCase();
    return subscriptionNodes.filter((n) => {
      if (nodeSubFilter !== "__all__" && getNodeSourceKey(n) !== nodeSubFilter) {
        return false;
      }
      if (!q) return true;
      const geo = detectNodeGeoRegion(n.name);
      const hay = `${n.name} ${n.nodeType} ${geo?.nameZh || ""} ${geo?.code || ""}`.toLowerCase();
      return hay.includes(q);
    });
  }, [subscriptionNodes, nodeSubFilter, nodeSearch]);

  const wasOpenRef = useRef(false);

  // Reset form ONLY when modal transitions from closed -> open (avoid wiping unsaved inputs on background poll)
  useEffect(() => {
    const justOpened = open && !wasOpenRef.current;
    wasOpenRef.current = open;
    if (!justOpened) return;
    setError(null);
    setSubmitting(false);
    setParsing(false);
    setNodeSearch("");
    setNodeSubFilter("__all__");
    setManualMode(false);
    setManualHost("");
    setManualPort("1080");
    setManualUser("");
    setManualPass("");

    if (editing) {
      setSource(editing.source === "existing" ? "existing" : "uri");
      setName(editing.name);
      setUriInput(editing.uri || "");
      setSelectedExistingNode(editing.sourceNodeName || "");
      setSelectedExistingSubId(editing.sourceSubscriptionId ?? null);
      const hasDialer = Boolean(editing.dialerProxy?.trim());
      setUseChain(hasDialer);
      setDialerProxy(editing.dialerProxy || selectableGroups[0] || "");
      setTargetGroups(editing.targetGroups || []);
      setSelectAfterSave(false);
      setComment(editing.comment || "");
      return;
    }

    const defaultRelay =
      selectableGroups.find((g) => g.includes("Proxy") || g.includes("Auto")) ||
      selectableGroups[0] ||
      "";
    const pickGroups = (preferred: string[]) => {
      const matched = preferred.filter((g) => selectableGroups.includes(g));
      return matched.length > 0 ? matched : selectableGroups.slice(0, 1);
    };

    if (preset === "ai") {
      setSource(subscriptionNodes.length > 0 ? "existing" : "uri");
      setUseChain(true);
      setDialerProxy(defaultRelay);
      setTargetGroups(pickGroups(DEFAULT_AI_GROUPS));
      setComment("AI 纯净落地出口");
    } else if (preset === "streaming") {
      setSource(subscriptionNodes.length > 0 ? "existing" : "uri");
      setUseChain(true);
      setDialerProxy(defaultRelay);
      setTargetGroups(pickGroups(DEFAULT_STREAMING_GROUPS));
      setComment("流媒体原生落地出口");
    } else if (preset === "standalone") {
      setSource("uri");
      setUseChain(false);
      setDialerProxy(defaultRelay);
      setTargetGroups(selectableGroups.slice(0, 1));
      setComment("自建独立节点");
    } else {
      setSource(subscriptionNodes.length > 0 ? "existing" : "uri");
      setUseChain(subscriptionNodes.length > 0);
      setDialerProxy(defaultRelay);
      setTargetGroups(pickGroups(DEFAULT_AI_GROUPS));
      setComment("");
    }
    setName("");
    setUriInput("");
    setSelectedExistingNode("");
    setSelectedExistingSubId(null);
    setParsedList([]);
    setSelectAfterSave(true);
  }, [open, editing, preset, selectableGroups, subscriptionNodes.length]);

  // Assemble URI from manual residential proxy fields when manualMode is active
  const effectiveUriInput = useMemo(() => {
    if (!manualMode) return uriInput;
    const host = manualHost.trim();
    const port = manualPort.trim();
    if (!host || !port) return "";
    const u = manualUser.trim();
    const p = manualPass;
    const auth = u
      ? `${encodeURIComponent(u)}${p ? `:${encodeURIComponent(p)}` : ""}@`
      : "";
    return `${manualProto}://${auth}${host}:${port}`;
  }, [manualMode, uriInput, manualProto, manualHost, manualPort, manualUser, manualPass]);

  // Live URI parsing with 180ms debounce
  useEffect(() => {
    if (!open || source !== "uri") {
      setParsing(false);
      return;
    }
    const text = effectiveUriInput.trim();
    if (!text) {
      setParsedList([]);
      setParsing(false);
      return;
    }
    let cancelled = false;
    setParsing(true);
    const t = window.setTimeout(() => {
      void api
        .parseNodeUris(text)
        .then((res) => {
          if (cancelled) return;
          setParsedList(res);
          const firstOk = res.find((x) => x.ok);
          if (firstOk && !editing) {
            setName((cur) => (cur.trim() ? cur : firstOk.name));
          }
        })
        .catch((err) => {
          if (!cancelled) {
            setParsedList([
              {
                ok: false,
                rawLine: text,
                name: "",
                protocol: "",
                server: "",
                port: 0,
                normalizedUri: "",
                summary: "",
                error: `节点解析调用失败：${String(err)}`,
              },
            ]);
          }
        })
        .finally(() => {
          if (!cancelled) setParsing(false);
        });
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(t);
    };
  }, [open, source, effectiveUriInput, editing]);

  const toggleTargetGroup = (g: string) => {
    setTargetGroups((prev) =>
      prev.includes(g) ? prev.filter((x) => x !== g) : [...prev, g]
    );
  };

  const handlePickExisting = (node: ProxyNodeItem) => {
    setSelectedExistingNode(node.name);
    setSelectedExistingSubId(node.subscriptionId ?? null);
    if (!editing || !name.trim()) {
      const p = splitNodePrefix(node.name);
      setName(`${p.label} · 链式`);
    }
    // If dialer was pointing to the same node, switch dialer to a safe default group
    if (dialerProxy === node.name) {
      setDialerProxy(selectableGroups[0] || "");
    }
    setError(null);
  };

  const firstParsedOk = parsedList.find((x) => x.ok) || null;
  const firstParsedErr = parsedList.find((x) => !x.ok) || null;

  const handleSubmit = async () => {
    setError(null);
    const cleanName = name.trim();
    if (!cleanName) {
      setError("请给这个节点起一个易识别的名称（例如「🇺🇸 美国住宅 · 链式」）");
      return;
    }
    if (source === "existing" && !selectedExistingNode) {
      setError("请先在第一步选择一个已有订阅节点作为落地节点");
      return;
    }
    if (source === "uri") {
      if (!effectiveUriInput.trim()) {
        setError("请先粘贴节点分享链接或填写住宅代理 IP 与端口");
        return;
      }
      if (!firstParsedOk) {
        setError(firstParsedErr?.error || "节点链接格式解析失败，请检查后重试");
        return;
      }
    }
    if (useChain && !dialerProxy.trim()) {
      setError("已开启链式前置中转，请选择第 1 跳前置中转节点或策略组");
      return;
    }

    const payload: CustomNode = {
      id: editing?.id || "",
      name: cleanName,
      source,
      uri: source === "uri" ? firstParsedOk!.normalizedUri : "",
      protocol: source === "uri" ? firstParsedOk!.protocol : editing?.protocol || "proxy",
      server: source === "uri" ? firstParsedOk!.server : editing?.server || "",
      port: source === "uri" ? firstParsedOk!.port : editing?.port || 0,
      sourceSubscriptionId: source === "existing" ? selectedExistingSubId : null,
      sourceNodeName: source === "existing" ? selectedExistingNode : null,
      dialerProxy: useChain ? dialerProxy.trim() : null,
      targetGroups: targetGroups.length > 0 ? targetGroups : selectableGroups.slice(0, 1),
      enabled: editing ? editing.enabled : true,
      comment: comment.trim(),
    };

    setSubmitting(true);
    try {
      await onSave(payload, selectAfterSave);
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setSubmitting(false);
    }
  };

  const previewLandingLabel =
    name.trim() ||
    (source === "existing" && selectedExistingNode
      ? splitNodePrefix(selectedExistingNode).label
      : firstParsedOk?.name || "待选择落地节点");
  const previewRelayLabel = useChain
    ? dialerProxy
      ? splitNodePrefix(dialerProxy).label
      : "待选前置中转"
    : null;

  return (
    <Modal
      open={open}
      title={editing ? "编辑自建 / 链式节点" : "新增自建 / 链式代理节点"}
      subtitle="三步完成配置，无需手写 YAML；支持复用已有订阅节点或导入独立住宅/VPS 节点"
      onClose={onClose}
      size="wide"
      footer={
        <>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={onClose}
            disabled={submitting}
          >
            取消
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void handleSubmit()}
            disabled={submitting || (source === "uri" && parsing)}
          >
            {submitting ? (
              <>
                <Loader2 size={14} className="is-spinning" />
                <span>保存并重载内核...</span>
              </>
            ) : (
              <>
                <Check size={14} />
                <span>{editing ? "保存修改" : "保存并生效"}</span>
              </>
            )}
          </button>
        </>
      }
    >
      <div className="chain-wizard">
        {error && <div className="form-error-banner">{error}</div>}

        {/* STEP 1: Choose Exit / Landing Node */}
        <div className="chain-step-card">
          <div className="chain-step-head">
            <div className="chain-step-title-row">
              <span className="chain-step-num mono">1</span>
              <span className="chain-step-title">选择第 2 跳「落地节点」（最终出口 IP）</span>
              <HelpTip
                title="什么是落地节点？"
                summary="目标网站（如 ChatGPT / Claude / Netflix）最终看到的 IP 就是这个节点的 IP。你可以直接选已有订阅里的原生节点，也可以导入自己买的静态住宅代理或 VPS。"
              />
            </div>

            <SlidingTabs
              activeKey={source}
              role="tablist"
              aria-label="落地节点来源"
              className="seg-tabs"
            >
              <button
                type="button"
                role="tab"
                aria-selected={source === "existing"}
                className={`seg-btn compact ${source === "existing" ? "active-blue" : ""}`}
                onClick={() => setSource("existing")}
              >
                <Server size={12} />
                <span>从已有订阅节点挑选</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={source === "uri"}
                className={`seg-btn compact ${source === "uri" ? "active-blue" : ""}`}
                onClick={() => setSource("uri")}
              >
                <Link2 size={12} />
                <span>粘贴链接 / 填住宅代理</span>
              </button>
            </SlidingTabs>
          </div>

          {source === "existing" ? (
            <div className="chain-existing-picker">
              <div className="chain-step-tip">
                直接挑选一个现有订阅节点作为干净落地（如美国/日本原生节点）；Mio 会自动克隆其完整协议配置并套用前置中转，原订阅刷新后自动跟随最新参数，不破坏原节点。
              </div>

              {subscriptionNodes.length === 0 ? (
                <div className="chain-empty-hint">
                  当前尚未加载订阅节点，请先切到「粘贴链接 / 填住宅代理」导入独立节点，或先在订阅页导入机场订阅。
                </div>
              ) : (
                <>
                  <div className="chain-picker-toolbar">
                    <div className="ruleset-search-box" style={{ flex: 1, height: 32 }}>
                      <Search size={13} className="ruleset-search-icon" />
                      <input
                        className="ruleset-search-input"
                        placeholder="搜索节点名称、国家或协议（如 美国 / 日本 / 原生）..."
                        value={nodeSearch}
                        onChange={(e) => setNodeSearch(e.target.value)}
                      />
                    </div>
                    {subscriptions.length > 1 && (
                      <div style={{ width: 170 }}>
                        <SelectMenu
                          compact
                          ariaLabel="按订阅筛选"
                          value={nodeSubFilter}
                          options={subFilterOptions}
                          onChange={setNodeSubFilter}
                        />
                      </div>
                    )}
                  </div>

                  <div className="chain-node-list">
                    {filteredExistingNodes.slice(0, 60).map((n) => {
                      const active = selectedExistingNode === n.name;
                      const parsed = splitNodePrefix(n.name);
                      const geo = detectNodeGeoRegion(n.name);
                      return (
                        <button
                          key={n.name}
                          type="button"
                          className={`chain-node-pick-item ${active ? "selected" : ""}`}
                          onClick={() => handlePickExisting(n)}
                        >
                          <span className="chain-node-pick-left">
                            <span className={`group-pick-check ${active ? "checked" : ""}`}>
                              {active && <Check size={11} strokeWidth={3} />}
                            </span>
                            <span className="chain-node-pick-name" title={n.name}>
                              {parsed.label}
                            </span>
                            {parsed.source && (
                              <span className="badge badge-neutral" style={{ fontSize: 10 }}>
                                {parsed.source}
                              </span>
                            )}
                          </span>
                          <span className="chain-node-pick-right mono">
                            {geo && <span style={{ fontSize: 11 }}>{geo.nameZh}</span>}
                            <span className={delayBadgeClass(n.delay ?? null, n.alive)}>
                              {n.delay && n.delay > 0 ? `${n.delay}ms` : "待测"}
                            </span>
                          </span>
                        </button>
                      );
                    })}
                    {filteredExistingNodes.length === 0 && (
                      <div className="chain-empty-hint">未找到匹配的已有节点</div>
                    )}
                  </div>
                </>
              )}
            </div>
          ) : (
            <div className="chain-uri-box">
              <div className="chain-uri-mode-row">
                <span className="chain-step-tip" style={{ margin: 0 }}>
                  支持 <code>vless://</code>、<code>vmess://</code>、<code>trojan://</code>、
                  <code>ss://</code>、<code>hy2://</code>、<code>socks5://</code> 及静态住宅常见格式{" "}
                  <code>IP:端口:账号:密码</code>
                </span>
                <button
                  type="button"
                  className="text-link"
                  style={{ fontSize: 12, flexShrink: 0 }}
                  onClick={() => setManualMode((v) => !v)}
                >
                  {manualMode ? "改用粘贴链接" : "手动填住宅 IP/账号密码"}
                </button>
              </div>

              {manualMode ? (
                <div className="chain-manual-grid">
                  <div className="field">
                    <label className="field-label">协议</label>
                    <SelectMenu
                      compact
                      ariaLabel="代理协议"
                      value={manualProto}
                      onChange={(v) => setManualProto(v as "socks5" | "http")}
                      options={[
                        { value: "socks5", label: "SOCKS5（推荐，支持 UDP）" },
                        { value: "http", label: "HTTP 代理" },
                      ]}
                    />
                  </div>
                  <div className="field">
                    <label className="field-label">服务器 IP / 域名</label>
                    <input
                      className="input mono"
                      placeholder="例如 198.51.100.88"
                      value={manualHost}
                      onChange={(e) => setManualHost(e.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label className="field-label">端口</label>
                    <input
                      className="input mono"
                      placeholder="1080"
                      value={manualPort}
                      onChange={(e) => setManualPort(e.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label className="field-label">用户名（可选）</label>
                    <input
                      className="input mono"
                      placeholder="无认证可留空"
                      value={manualUser}
                      onChange={(e) => setManualUser(e.target.value)}
                    />
                  </div>
                  <div className="field" style={{ gridColumn: "1 / -1" }}>
                    <label className="field-label">密码（可选）</label>
                    <input
                      type="password"
                      className="input mono"
                      placeholder="无认证可留空"
                      value={manualPass}
                      onChange={(e) => setManualPass(e.target.value)}
                    />
                  </div>
                </div>
              ) : (
                <textarea
                  className="textarea mono"
                  rows={3}
                  placeholder={
                    "粘贴单个节点分享链接，例如：\nvless://uuid@us.example.com:443?security=reality&pbk=...#美国落地\n或直接粘贴静态住宅格式：198.51.100.88:10808:username:password"
                  }
                  value={uriInput}
                  onChange={(e) => setUriInput(e.target.value)}
                />
              )}

              {/* Live Parse Feedback */}
              {parsing ? (
                <div className="chain-parse-status">
                  <Loader2 size={13} className="is-spinning" />
                  <span>正在识别节点协议与参数...</span>
                </div>
              ) : firstParsedOk ? (
                <div className="chain-parse-status ok">
                  <CheckCircle2 size={14} />
                  <span>
                    已识别：<strong>{firstParsedOk.summary}</strong> ·{" "}
                    <span className="mono">
                      {firstParsedOk.server}:{firstParsedOk.port}
                    </span>
                  </span>
                </div>
              ) : firstParsedErr ? (
                <div className="chain-parse-status err">{firstParsedErr.error}</div>
              ) : null}
            </div>
          )}

          {/* Node display name + remark */}
          <div className="chain-name-row">
            <div className="field" style={{ flex: 1 }}>
              <label className="field-label">节点显示名称 *</label>
              <input
                className="input"
                placeholder="例如：🇺🇸 美国静态住宅 · AI专用"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            <div className="field" style={{ flex: 1 }}>
              <label className="field-label">用途备注（可选）</label>
              <input
                className="input"
                placeholder="例如：ChatGPT / Claude 纯净家宽"
                value={comment}
                onChange={(e) => setComment(e.target.value)}
              />
            </div>
          </div>
        </div>

        {/* STEP 2: Front Relay (dialer-proxy) */}
        <div className="chain-step-card">
          <div className="chain-step-head">
            <div className="chain-step-title-row">
              <span className="chain-step-num mono">2</span>
              <span className="chain-step-title">配置第 1 跳「前置中转」（可选链式加速）</span>
              <HelpTip
                title="什么时候需要开启前置中转？"
                summary="如果你的落地节点国内直连慢、丢包或易被干扰，开启后 Mio 会先走机场高速节点连出去，再转发给落地节点（Mihomo dialer-proxy）。如果落地节点直连本身很快，选「直接连接」即可。"
                recommend="住宅 IP / 慢速美西小鸡强烈推荐开启，前置选香港/日本高速线"
              />
            </div>
          </div>

          <div className="chain-mode-cards">
            <button
              type="button"
              className={`chain-mode-card ${useChain ? "active" : ""}`}
              onClick={() => setUseChain(true)}
            >
              <div className="chain-mode-card-head">
                <GitFork size={15} />
                <span>借用前置中转（链式双跳）</span>
                <span className="badge badge-primary">推荐</span>
              </div>
              <p className="chain-mode-card-desc">
                先经机场高速节点转发，再由落地节点出网——兼具高速稳定与纯净落地 IP。
              </p>
            </button>

            <button
              type="button"
              className={`chain-mode-card ${!useChain ? "active" : ""}`}
              onClick={() => setUseChain(false)}
            >
              <div className="chain-mode-card-head">
                <Zap size={15} />
                <span>直接连接（单跳直连）</span>
              </div>
              <p className="chain-mode-card-desc">
                本机直接连接该自建节点，不经过任何中转，适合优化直连线路 VPS。
              </p>
            </button>
          </div>

          {useChain && (
            <div className="chain-relay-picker">
              <div className="field">
                <label className="field-label">选择第 1 跳前置中转（支持选策略组或具体高速节点）</label>
                <SelectMenu
                  ariaLabel="前置中转节点或策略组"
                  value={dialerProxy}
                  onChange={setDialerProxy}
                  options={
                    frontRelayOptions.length > 0
                      ? frontRelayOptions
                      : [{ value: "", label: "暂无可选中转节点（请先导入订阅）" }]
                  }
                />
                <span className="field-hint">
                  选<strong>具体节点</strong>（如香港/日本 IEPL）链路最固定稳定；选<strong>策略组</strong>（如「Proxy 节点选择」）时，切换该组节点会自动联动更换中转入口。
                </span>
              </div>
            </div>
          )}
        </div>

        {/* STEP 3: Target Groups + Live Path Preview */}
        <div className="chain-step-card">
          <div className="chain-step-head">
            <div className="chain-step-title-row">
              <span className="chain-step-num mono">3</span>
              <span className="chain-step-title">选择要加入的策略分组</span>
            </div>
          </div>

          <div className="chain-target-pills">
            {selectableGroups.map((g) => {
              const picked = targetGroups.includes(g);
              return (
                <button
                  key={g}
                  type="button"
                  className={`health-region-pill ${picked ? "active" : ""}`}
                  onClick={() => toggleTargetGroup(g)}
                >
                  {picked && <Check size={12} />}
                  <span>{g}</span>
                </button>
              );
            })}
          </div>

          <label className="chain-select-now-row">
            <button
              type="button"
              role="switch"
              aria-checked={selectAfterSave}
              className="switch sm"
              onClick={() => setSelectAfterSave((v) => !v)}
            >
              <span className="switch-thumb" />
            </button>
            <span>保存后立刻在所选分组中切换到该节点</span>
          </label>
        </div>

        {/* Live Visual Traffic Path Preview */}
        <div className="chain-live-preview" aria-label="实时流量链路预览">
          <div className="chain-live-preview-label">
            <Sparkles size={13} />
            <span>生效后的真实流量路径预览</span>
          </div>
          <div className="chain-path-flow">
            <span className="chain-hop-pill origin">
              <Laptop size={12} />
              <span>本机设备</span>
            </span>
            <ArrowRight size={13} className="chain-hop-arrow" />
            {previewRelayLabel && (
              <>
                <span className="chain-hop-pill relay">
                  <Zap size={12} />
                  <span>{previewRelayLabel}</span>
                </span>
                <ArrowRight size={13} className="chain-hop-arrow" />
              </>
            )}
            <span className="chain-hop-pill landing">
              <Server size={12} />
              <span>{previewLandingLabel}</span>
            </span>
            <ArrowRight size={13} className="chain-hop-arrow" />
            <span className="chain-hop-pill dest">
              <Globe2 size={12} />
              <span>
                {targetGroups.length > 0 ? targetGroups.slice(0, 2).join(" / ") : "目标网站"}
              </span>
            </span>
          </div>
        </div>
      </div>
    </Modal>
  );
}
