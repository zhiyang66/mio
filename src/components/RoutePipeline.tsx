import {
  ChevronRight,
  Compass,
  GitFork,
  Globe,
  Layers,
  Laptop,
  Radar,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
} from "lucide-react";
import { splitNodePrefix } from "../lib/proxyNodes";
import { formatBytes } from "../lib/format";
import type { ConnectionItem, RouteTestResult } from "../types";

export interface PipelineStage {
  id: string;
  step: string;
  title: string;
  primary: string;
  secondary?: string;
  badge?: string;
  tone?: "default" | "focal" | "success" | "danger" | "relay";
  icon: "source" | "context" | "rule" | "group" | "relay" | "exit";
  probeNodeName?: string | null;
}

interface RoutePipelineProps {
  stages: PipelineStage[];
  note?: string | null;
  onProbeNode?: (nodeName: string) => void;
  actions?: React.ReactNode;
}

function formatEndpointHostPort(host: string, dstPort: string): string {
  const h = host.trim();
  const p = dstPort.trim();
  if (!h) return "";
  if (!p) return h;
  if (h.includes(":") && !h.startsWith("[")) return `[${h}]:${p}`;
  return `${h}:${p}`;
}

function classifyBuiltinOutbound(name?: string | null): "direct" | "reject" | "other" {
  const upper = (name || "").trim().toUpperCase();
  if (upper === "DIRECT") return "direct";
  if (upper === "REJECT" || upper === "REJECT-DROP") return "reject";
  return "other";
}

function isRealOutboundNode(name?: string | null): boolean {
  if (!name) return false;
  const upper = name.trim().toUpperCase();
  return (
    upper.length > 0 &&
    upper !== "DIRECT" &&
    upper !== "REJECT" &&
    upper !== "REJECT-DROP" &&
    upper !== "PASS" &&
    upper !== "COMPATIBLE"
  );
}

export function buildRouteTestPipelineStages(
  res: RouteTestResult,
  sourceContext?: string,
  isOpenWrt?: boolean,
  groupNames?: ReadonlySet<string>
): PipelineStage[] {
  const stages: PipelineStage[] = [];
  const ctxLabel = sourceContext?.trim()
    ? `${isOpenWrt ? "设备" : "进程"}: ${sourceContext.trim()}`
    : isOpenWrt
      ? "路由器任意设备"
      : "本机任意进程";

  stages.push({
    id: "source",
    step: "01",
    title: "发起请求",
    primary: res.normalizedTarget,
    secondary: ctxLabel,
    badge: res.targetKind.toUpperCase(),
    tone: "default",
    icon: "source",
  });

  const modeLabel =
    res.proxyMode === "global"
      ? "全局 Global"
      : res.proxyMode === "direct"
        ? "直连 Direct"
        : "规则 Rule";

  stages.push({
    id: "context",
    step: "02",
    title: "运行模式",
    primary: modeLabel,
    secondary:
      res.targetKind === "domain"
        ? "域名分流 / Fake-IP"
        : "IP 直判 / CIDR 匹配",
    tone: "default",
    icon: "context",
  });

  const ruleText =
    res.matchedPayload && res.matchedPayload !== "*"
      ? `${res.matchedRuleType},${res.matchedPayload}`
      : res.matchedRuleType;

  stages.push({
    id: "rule",
    step: "03",
    title: "规则引擎",
    primary: ruleText,
    secondary: res.matchedEntry
      ? `命中条目: ${res.matchedEntry}`
      : res.matchedComment || res.matchedStageLabel,
    badge: res.matchedStageLabel,
    tone: "focal",
    icon: "rule",
  });

  const actionKind = classifyBuiltinOutbound(res.action);
  const resolvedFinal = (res.finalNode || "").trim();
  const finalKind = resolvedFinal ? classifyBuiltinOutbound(resolvedFinal) : actionKind;
  const isDirect = finalKind === "direct";
  const isReject = finalKind === "reject";
  const finalIsGroup = Boolean(
    resolvedFinal && !isDirect && !isReject && groupNames?.has(resolvedFinal)
  );

  // Check whether the policy group resolved to a distinct physical leaf node
  const hasResolvedDistinctNode = Boolean(
    resolvedFinal && resolvedFinal !== res.action.trim() && !finalIsGroup
  );
  const isActionGroup = actionKind === "other";

  // Policy group stage (shown whenever the rule targets a policy group)
  const chainGroups = res.resolvedChain.filter(
    (item) => item && (finalIsGroup || item !== resolvedFinal)
  );
  if (isActionGroup) {
    stages.push({
      id: "group",
      step: String(stages.length + 1).padStart(2, "0"),
      title: "策略组选择",
      primary: res.action,
      secondary:
        chainGroups.length > 1
          ? chainGroups.join(" → ")
          : hasResolvedDistinctNode
            ? "按策略组当前选中项转发"
            : finalIsGroup
              ? "由子策略组动态调度出站"
              : "内核未运行或暂未解析到具体节点",
      tone: "default",
      icon: "group",
    });
  }

  if (res.dialerProxy) {
    stages.push({
      id: "relay",
      step: String(stages.length + 1).padStart(2, "0"),
      title: "前置中转",
      primary: splitNodePrefix(res.dialerProxy).label,
      secondary: "链式代理 Dialer Proxy",
      badge: "中转",
      tone: "relay",
      icon: "relay",
    });
  }

  // Only emit a separate exit stage when it's DIRECT/REJECT, or when resolved to a real leaf node
  // (prevents duplicating the same unresolved group name in stages 04 & 05 and avoids broken probe button)
  if (isDirect || isReject || hasResolvedDistinctNode) {
    const exitName = resolvedFinal || res.action;
    const exitParsed = splitNodePrefix(exitName);
    const canProbe = !isDirect && !isReject && hasResolvedDistinctNode && isRealOutboundNode(exitName);

    stages.push({
      id: "exit",
      step: String(stages.length + 1).padStart(2, "0"),
      title: isReject ? "拦截动作" : isDirect ? "直连出口" : "最终出口",
      primary: isReject ? "REJECT 拦截" : isDirect ? "DIRECT 直连" : exitParsed.label,
      secondary: isReject
        ? "连接已按策略阻断"
        : isDirect
          ? "不经过代理服务器"
          : exitParsed.source || (res.dialerProxy ? "链式落地节点" : "物理代理节点"),
      badge:
        res.finalDelay != null && !isDirect && !isReject
          ? `${res.finalDelay} ms`
          : undefined,
      tone: isReject ? "danger" : isDirect ? "default" : "success",
      icon: "exit",
      probeNodeName: canProbe ? exitName : null,
    });
  }

  return stages;
}

export function buildConnectionPipelineStages(
  conn: ConnectionItem,
  opts?: { deviceLabel?: string; isOpenWrt?: boolean; groupNames?: ReadonlySet<string> }
): PipelineStage[] {
  const stages: PipelineStage[] = [];
  const hostTarget = formatEndpointHostPort(conn.host, conn.dstPort);
  const sourceDesc = opts?.isOpenWrt
    ? opts.deviceLabel || conn.sourceIp || "局域网设备"
    : conn.process || conn.sourceIp || "系统连接";

  stages.push({
    id: "source",
    step: "01",
    title: "发起连接",
    primary: hostTarget || "未知目标",
    secondary: sourceDesc,
    badge: `${(conn.network || "TCP").toUpperCase()}${conn.connType ? ` · ${conn.connType}` : ""}`,
    tone: "default",
    icon: "source",
  });

  const ruleText = conn.rulePayload
    ? `${conn.rule},${conn.rulePayload}`
    : conn.rule || "MATCH";

  stages.push({
    id: "rule",
    step: "02",
    title: "命中规则",
    primary: ruleText,
    secondary: `累计 ↓ ${formatBytes(conn.download)} · ↑ ${formatBytes(conn.upload)}`,
    badge: conn.closedAt ? "历史连接" : "活跃中",
    tone: "focal",
    icon: "rule",
  });

  // Backend `mihomo.rs` already reversed Mihomo's raw chains into [top_group, ..., actual_exit_node]
  const ordered = conn.chains.map((s) => s.trim()).filter(Boolean);
  const leafNode = ordered.length > 0 ? ordered[ordered.length - 1] : "DIRECT";
  const groups = ordered.length > 1 ? ordered.slice(0, -1) : [];
  const leafKind = classifyBuiltinOutbound(leafNode);
  const isDirect = leafKind === "direct";
  const isReject = leafKind === "reject";

  if (groups.length > 0) {
    stages.push({
      id: "group",
      step: String(stages.length + 1).padStart(2, "0"),
      title: "策略链路",
      primary: groups[0],
      secondary: groups.length > 1 ? groups.join(" → ") : "命中的策略分组",
      tone: "default",
      icon: "group",
    });
  }

  const exitParsed = splitNodePrefix(leafNode);
  const leafIsGroup = Boolean(opts?.groupNames?.has(leafNode));
  const canProbe = !isDirect && !isReject && !leafIsGroup && isRealOutboundNode(leafNode);

  stages.push({
    id: "exit",
    step: String(stages.length + 1).padStart(2, "0"),
    title: isReject ? "拦截动作" : isDirect ? "直连出口" : "实际出口",
    primary: isReject ? "REJECT 拦截" : isDirect ? "DIRECT 直连" : exitParsed.label,
    secondary: isReject
      ? "连接已被规则阻断"
      : isDirect
        ? "本地网络直接出站"
        : leafIsGroup
          ? "策略分组出站"
          : exitParsed.source || "出站代理节点",
    tone: isReject ? "danger" : isDirect ? "default" : "success",
    icon: "exit",
    probeNodeName: canProbe ? leafNode : null,
  });

  return stages;
}

function StageIcon({ kind }: { kind: PipelineStage["icon"] }) {
  switch (kind) {
    case "source":
      return <Laptop size={13} />;
    case "context":
      return <SlidersHorizontal size={13} />;
    case "rule":
      return <Compass size={13} />;
    case "group":
      return <Layers size={13} />;
    case "relay":
      return <GitFork size={13} />;
    case "exit":
      return <Globe size={13} />;
  }
}

export function RoutePipeline({
  stages,
  note,
  onProbeNode,
  actions,
}: RoutePipelineProps) {
  return (
    <div className="route-pipeline-wrap">
      <div className="route-pipeline-track" role="list" aria-label="路由流转流水线">
        {stages.map((stage, idx) => (
          <div key={stage.id} className="route-pipeline-item" role="listitem">
            <div className={`route-pipeline-node tone-${stage.tone || "default"}`}>
              <div className="route-pipeline-node-head">
                <span className="route-pipeline-step">
                  <StageIcon kind={stage.icon} />
                  <span>{stage.step}</span>
                  <span className="route-pipeline-title">{stage.title}</span>
                </span>
                {stage.badge && (
                  <span className="route-pipeline-badge mono" title={stage.badge}>
                    {stage.badge}
                  </span>
                )}
              </div>

              <div className="route-pipeline-primary mono" title={stage.primary}>
                {stage.tone === "success" && <ShieldCheck size={13} style={{ flexShrink: 0 }} />}
                {stage.tone === "danger" && <ShieldAlert size={13} style={{ flexShrink: 0 }} />}
                <span className="route-pipeline-primary-text">{stage.primary}</span>
              </div>

              {stage.secondary && (
                <div className="route-pipeline-sub" title={stage.secondary}>
                  {stage.secondary}
                </div>
              )}

              {stage.probeNodeName && onProbeNode && (
                <button
                  type="button"
                  className="route-pipeline-probe-btn"
                  onClick={() => onProbeNode(stage.probeNodeName!)}
                >
                  <Radar size={11.5} />
                  <span>探测出口与解锁</span>
                </button>
              )}
            </div>

            {idx < stages.length - 1 && (
              <div className="route-pipeline-arrow" aria-hidden="true">
                <span className="route-pipeline-line" />
                <ChevronRight size={14} />
              </div>
            )}
          </div>
        ))}
      </div>

      {(note || actions) && (
        <div className="route-pipeline-foot">
          <span className="route-pipeline-note">{note || ""}</span>
          {actions && <div className="route-pipeline-actions">{actions}</div>}
        </div>
      )}
    </div>
  );
}
