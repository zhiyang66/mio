import { useEffect, useState } from "react";
import { Layers3, Server } from "lucide-react";
import { api } from "../lib/api";
import { formatBytes } from "../lib/format";
import { isPhysicalNode, isTestableNode, splitNodePrefix } from "../lib/proxyNodes";
import type { NodeDetails, OutboundResult, ProxyNodeItem } from "../types";
import { Modal } from "./Modal";
import { quality } from "./OutboundInfo";
import styles from "./NodeDetailModal.module.css";

interface Props {
  node: ProxyNodeItem;
  group: string;
  running: boolean;
  testing: boolean;
  selectable: boolean;
  test: () => void;
  select: () => void;
  close: () => void;
}

function relativeTime(at: number | null | undefined, now: number) {
  if (!at) return "—";
  const minutes = Math.floor((now / 1000 - at) / 60);
  if (minutes < 0 || minutes >= 1440) return new Date(at * 1000).toLocaleString();
  if (!minutes) return "刚刚";
  return minutes < 60 ? minutes + " 分钟前" : Math.floor(minutes / 60) + " 小时前";
}

function DelayHistory({
  samples,
  loading,
}: {
  samples: NodeDetails["history"];
  loading?: boolean;
}) {
  const peak = Math.max(1, ...samples.map((s) => s.ms));
  return (
    <div>
      <div className={styles.caption}>
        <span>延迟历史</span>
        <span className="mono">
          {loading && !samples.length
            ? "读取中…"
            : samples.length
              ? "最近 " + samples.length + " 次"
              : "暂无记录"}
        </span>
      </div>
      {samples.length > 0 && (
        <div className={styles.history} role="list" aria-label="从左到右由早到晚">
          {samples.map(({ at, ms }, i) => {
            const label =
              (at ? new Date(at * 1000).toLocaleString() + " · " : "") + (ms ? ms + " ms" : "超时");
            return (
              <span
                role="listitem"
                key={i}
                title={label}
                aria-label={label}
                style={{
                  height: Math.max(4, (ms / peak) * 36),
                  background: ms ? "var(--primary)" : "var(--error)",
                }}
              />
            );
          })}
        </div>
      )}
    </div>
  );
}

export function NodeDetailModal({
  node,
  group,
  running,
  testing,
  selectable,
  test,
  select,
  close,
}: Props) {
  const [details, setDetails] = useState<NodeDetails>();
  const [loadingDetails, setLoadingDetails] = useState(() => isPhysicalNode(node));
  const [exit, setExit] = useState<OutboundResult>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [now, setNow] = useState(Date.now);
  const physical = isPhysicalNode(node);
  const { label, source } = splitNodePrefix(node.name);
  useEffect(() => {
    if (!physical || testing) return;
    let active = true;
    setLoadingDetails(true);
    api
      .nodeDetails(node.name)
      .then((value) => {
        if (active) setDetails(value);
      })
      .catch(() => {
        if (active) setDetails(undefined);
      })
      .finally(() => {
        if (active) setLoadingDetails(false);
      });
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 30000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [physical, node.name, node.delay, node.alive, running, testing]);

  async function checkExit() {
    setBusy(true);
    setError("");
    setExit(undefined);
    try {
      setExit(await api.probeOutbound(node.name, true));
    } catch (err) {
      setError(String(err).replace(/^Error:\s*/i, ""));
    } finally {
      setBusy(false);
    }
  }

  const samples = details?.history.length
    ? details.history
    : node.cachedAt
      ? [{ at: node.cachedAt, ms: node.delay ?? 0 }]
      : [];
  const successful = samples.map((s) => s.ms).filter((ms) => ms > 0);
  const { latency, jitter } = quality(successful);
  const availability = samples.length
    ? Number(((100 * successful.length) / samples.length).toFixed(1)) + "%"
    : "—";
  const current = node.delay ? node.delay + " ms" : node.alive ? "待测" : "超时";
  const metrics = [
    [node.cachedAt ? "缓存延迟" : "当前延迟", testing ? "测速中" : current],
    ["平均延迟", latency],
    ["可用率", availability],
    ["抖动", jitter],
  ];
  const region = [...new Set([exit?.country, exit?.region, exit?.city].filter(Boolean))].join(" ");
  const fields = physical
    ? [
        ["协议", node.nodeType],
        [
          node.subscriptionId === "__custom__" ? "来源" : "所属订阅",
          node.subscriptionName || source || "—",
        ],
        ["出口地区", region || (exit ? "未知" : "未检测")],
        ["运营商", exit?.isp || exit?.asn || (exit ? "未知" : "未检测")],
        ["最近测速", loadingDetails && !samples.length ? "读取中…" : relativeTime(samples.at(-1)?.at, now)],
        [
          "累计流量（近 90 天）",
          loadingDetails && details?.bytes == null
            ? "读取中…"
            : details?.bytes == null
              ? "—"
              : formatBytes(details.bytes),
        ],
      ]
    : [
        ["策略类型", node.nodeType],
        ["所属策略组", group],
        [
          "当前出站",
          node.resolvedNode === "COMPATIBLE" ? "暂无可用节点" : node.resolvedNode || node.name,
        ],
      ];

  return (
    <div className={styles.dialog}>
      <Modal
        open
        title={label}
        size="compact"
        icon={physical ? <Server size={17} /> : <Layers3 size={17} />}
        onClose={close}
        footer={
          <>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={test}
              disabled={!running || testing || !isTestableNode(node.name, node.nodeType)}
            >
              {testing ? "测速中" : "重新测速"}
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={!physical || !running || busy}
              onClick={checkExit}
            >
              {busy ? "检测中" : "速测出口 IP"}
            </button>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={!running || !selectable}
              onClick={() => {
                select();
                close();
              }}
            >
              切换节点
            </button>
          </>
        }
      >
        {physical && (
          <div className="probe-exit-card" aria-live="polite">
            <div
              className={styles.metrics}
              title="可用率按最近测速成功次数计算，平均延迟和抖动只使用有效样本"
            >
              {metrics.map(([key, value]) => (
                <div key={key} className="probe-meta-cell">
                  <span className="probe-meta-k">{key}</span>
                  <strong className="mono">{value}</strong>
                </div>
              ))}
            </div>
            <DelayHistory samples={samples} loading={loadingDetails} />
          </div>
        )}
        <dl className={styles.fields}>
          {fields.map(([key, value]) => (
            <div key={key}>
              <dt>{key}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
        {error && (
          <div className="form-error-banner" role="alert">
            {error}
          </div>
        )}
      </Modal>
    </div>
  );
}
