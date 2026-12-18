import { useCallback, useEffect, useRef, useState } from "react";
import { Layers3, Loader2, RefreshCw, Server } from "lucide-react";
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

const EXIT_CACHE_TTL_MS = 15_000;
const AUTO_TEST_DEDUP_MS = 1_500;
const exitProbeCache = new Map<string, { at: number; result: OutboundResult }>();
const exitProbeInflight = new Map<string, Promise<OutboundResult>>();
const autoTestStamp = new Map<string, number>();

function relativeTime(at: number | null | undefined, now: number) {
  if (!at) return "—";
  const minutes = Math.floor((now / 1000 - at) / 60);
  if (minutes < 0 || minutes >= 1440) return new Date(at * 1000).toLocaleString();
  if (!minutes) return "刚刚";
  return minutes < 60 ? minutes + " 分钟前" : Math.floor(minutes / 60) + " 小时前";
}

function pad2(n: number) {
  return String(n).padStart(2, "0");
}

function formatClock(at: number | null | undefined, includeSeconds: boolean) {
  if (!at) return "";
  const d = new Date(at * 1000);
  const hh = pad2(d.getHours());
  const mm = pad2(d.getMinutes());
  return includeSeconds ? `${hh}:${mm}:${pad2(d.getSeconds())}` : `${hh}:${mm}`;
}

function formatFullTime(at: number | null | undefined) {
  if (!at) return "";
  const d = new Date(at * 1000);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const clock = `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
  return sameDay ? clock : `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${clock}`;
}

function DelayHistory({
  samples,
  loading,
}: {
  samples: NodeDetails["history"];
  loading?: boolean;
}) {
  const [activeIdx, setActiveIdx] = useState<number | null>(null);
  const peak = Math.max(1, ...samples.map((s) => s.ms));
  const validDelays = samples.map((s) => s.ms).filter((ms) => ms > 0);
  const minMs = validDelays.length ? Math.min(...validDelays) : 0;
  const maxMs = validDelays.length ? Math.max(...validDelays) : 0;

  const safeActive =
    activeIdx !== null && activeIdx >= 0 && activeIdx < samples.length ? activeIdx : null;
  const activeSample = safeActive !== null ? samples[safeActive] : null;

  const compact = samples.length > 8;
  const showAllTimes = samples.length <= 6;
  const showUnit = samples.length <= 6;
  const hasSameMinute = samples.some((s, i) => {
    if (i === 0 || !s.at || !samples[i - 1].at) return false;
    return Math.floor(s.at / 60) === Math.floor((samples[i - 1].at as number) / 60);
  });

  const captionRight = (() => {
    if (activeSample) {
      const time = formatFullTime(activeSample.at);
      const val = activeSample.ms > 0 ? `${activeSample.ms} ms` : "超时";
      return time ? `${time} · ${val}` : `第 ${(safeActive ?? 0) + 1} 次 · ${val}`;
    }
    if (loading && !samples.length) return "读取中…";
    if (!samples.length) return "暂无记录";
    if (validDelays.length >= 2 && minMs !== maxMs) {
      return `最近 ${samples.length} 次 · ${minMs}–${maxMs} ms`;
    }
    return `最近 ${samples.length} 次`;
  })();

  return (
    <div>
      <div className={styles.caption}>
        <span>延迟历史</span>
        <span
          className={`mono ${
            activeSample
              ? activeSample.ms > 0
                ? styles.captionActive
                : styles.captionError
              : ""
          }`}
        >
          {captionRight}
        </span>
      </div>
      {samples.length > 0 && (
        <>
          <div
            className={`${styles.history} ${compact ? styles.historyCompact : ""}`}
            role="list"
            aria-label="从左到右由早到晚"
            onMouseLeave={() => setActiveIdx(null)}
          >
            {samples.map(({ at, ms }, i) => {
              const isLatest = i === samples.length - 1;
              const isActive = safeActive === i;
              const showValue = !compact || isActive || (safeActive === null && isLatest);
              const fullTime = formatFullTime(at);
              const label = (fullTime ? `${fullTime} · ` : `第 ${i + 1} 次 · `) + (ms ? `${ms} ms` : "超时");
              const timeTick = at ? formatClock(at, hasSameMinute) : `#${i + 1}`;
              const barHeight = ms > 0 ? Math.max(6, Math.round((ms / peak) * 38)) : 10;

              return (
                <button
                  type="button"
                  role="listitem"
                  key={`${at ?? "na"}-${i}`}
                  className={`${styles.barSlot} ${isActive ? styles.barSlotActive : ""}`}
                  title={label}
                  aria-label={label}
                  onMouseEnter={() => setActiveIdx(i)}
                  onFocus={() => setActiveIdx(i)}
                  onBlur={() => setActiveIdx((cur) => (cur === i ? null : cur))}
                  onClick={() => setActiveIdx((cur) => (cur === i ? null : i))}
                >
                  <span
                    className={`${styles.barValue} mono ${ms === 0 ? styles.barValueError : ""} ${
                      showValue ? "" : styles.barValueHidden
                    }`}
                  >
                    {ms > 0 ? (showUnit ? `${ms}ms` : `${ms}`) : "超时"}
                  </span>
                  <span className={styles.barTrack}>
                    <span
                      className={`${styles.barFill} ${isLatest || isActive ? styles.barFillStrong : ""}`}
                      style={{
                        height: barHeight,
                        background: ms > 0 ? "var(--primary)" : "var(--error)",
                      }}
                    />
                  </span>
                  {showAllTimes && <span className={`${styles.barTime} mono`}>{timeTick}</span>}
                </button>
              );
            })}
          </div>
          {!showAllTimes && (
            <div className={`${styles.timeAxis} mono`}>
              <span>{formatClock(samples[0]?.at, hasSameMinute) || "#1"}</span>
              <span>{formatClock(samples.at(-1)?.at, hasSameMinute) || `#${samples.length}`}</span>
            </div>
          )}
        </>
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
  const physical = isPhysicalNode(node);
  const testable = isTestableNode(node.name, node.nodeType);
  const [details, setDetails] = useState<NodeDetails>();
  const [loadingDetails, setLoadingDetails] = useState(() => physical);
  const [exit, setExit] = useState<OutboundResult | undefined>(() => {
    const cached = exitProbeCache.get(node.name);
    return cached && Date.now() - cached.at < EXIT_CACHE_TTL_MS ? cached.result : undefined;
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [now, setNow] = useState(Date.now);
  const mountedRef = useRef(true);
  const testRef = useRef(test);
  testRef.current = test;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const { label, source } = splitNodePrefix(node.name);

  // Load delay history + 90d traffic on open and whenever a delay test finishes
  useEffect(() => {
    if (!physical) return;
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

  const runExitProbe = useCallback(async (nodeName: string) => {
    const cached = exitProbeCache.get(nodeName);
    if (cached && Date.now() - cached.at < EXIT_CACHE_TTL_MS) {
      if (mountedRef.current) {
        setExit(cached.result);
        setError("");
      }
      return;
    }

    if (mountedRef.current) {
      setBusy(true);
      setError("");
    }

    let req = exitProbeInflight.get(nodeName);
    if (!req) {
      req = api.probeOutbound(nodeName, true).then((res) => {
        exitProbeCache.set(nodeName, { at: Date.now(), result: res });
        return res;
      });
      exitProbeInflight.set(nodeName, req);
      void req.finally(() => {
        if (exitProbeInflight.get(nodeName) === req) {
          exitProbeInflight.delete(nodeName);
        }
      });
    }

    try {
      const res = await req;
      if (mountedRef.current) {
        setExit(res);
        setError("");
      }
    } catch (err) {
      if (mountedRef.current) {
        const msg = String(err).replace(/^Error:\s*/i, "");
        setError(msg);
      }
    } finally {
      if (mountedRef.current) {
        setBusy(false);
      }
    }
  }, []);

  const triggerCheck = useCallback(
    (manual: boolean) => {
      if (!running) return;
      const nowMs = Date.now();
      if (testable) {
        const lastAuto = autoTestStamp.get(node.name) ?? 0;
        if (manual || nowMs - lastAuto >= AUTO_TEST_DEDUP_MS) {
          autoTestStamp.set(node.name, nowMs);
          testRef.current();
        }
      }
      if (physical) {
        void runExitProbe(node.name);
      }
    },
    [running, testable, physical, node.name, runExitProbe],
  );

  // Auto-trigger one unified check when opening NodeDetailModal
  useEffect(() => {
    if (!running || (!physical && !testable)) return;
    triggerCheck(false);
  }, [running, physical, testable, node.name, triggerCheck]);

  const checking = testing || busy;
  const matchedExit = exit?.node === node.name ? exit : undefined;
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
  const region = [
    ...new Set([matchedExit?.country, matchedExit?.region, matchedExit?.city].filter(Boolean)),
  ].join(" ");
  const exitPendingText = busy ? "检测中…" : matchedExit ? "未知" : "未检测";
  const fields: Array<[string, string, boolean?]> = physical
    ? [
        ["协议", node.nodeType],
        [
          node.subscriptionId === "__custom__" ? "来源" : "所属订阅",
          node.subscriptionName || source || "—",
        ],
        ["出口 IP", matchedExit?.ip || exitPendingText, Boolean(matchedExit?.ip)],
        ["出口地区", region || exitPendingText],
        ["运营商", matchedExit?.isp || matchedExit?.asn || exitPendingText],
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
              onClick={() => triggerCheck(true)}
              disabled={!running || checking || (!physical && !testable)}
            >
              {checking ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />}
              <span>
                {physical
                  ? checking
                    ? "检测中…"
                    : "重新检测"
                  : checking
                    ? "测速中…"
                    : "重新测速"}
              </span>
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
          {fields.map(([key, value, mono]) => (
            <div key={key}>
              <dt>{key}</dt>
              <dd className={mono ? "mono" : undefined}>{value}</dd>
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
