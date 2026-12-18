import { ChevronRight, Globe, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import type { OutboundResult } from "../types";
import { api } from "../lib/api";
import { Modal } from "./Modal";

export function quality(samples: number[]) {
  const valid = samples.filter((s) => Number.isFinite(s) && s >= 0);
  const mean = (list: number[]) =>
    list.length ? Math.round(list.reduce((s, n) => s + n, 0) / list.length) + " ms" : "—";
  return {
    latency: mean(valid),
    jitter: mean(valid.slice(1).map((s, i) => Math.abs(s - valid[i]))),
  };
}

export function OutboundInfo({
  node,
  copy,
}: {
  node: string;
  copy: (text: string, label: string) => unknown;
}) {
  const [result, setResult] = useState<OutboundResult>();
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");

  // Reset cached summary when outbound node changes while modal is closed,
  // WITHOUT unmounting an open modal if background auto-test switches nodes.
  useEffect(() => {
    if (!open && result && result.node !== node) {
      setResult(undefined);
      setError("");
    }
  }, [node, open, result]);

  async function run() {
    setBusy(true);
    setError("");
    try {
      setResult(await api.probeOutbound(node));
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/i, ""));
    } finally {
      setBusy(false);
    }
  }

  const region = [...new Set([result?.country, result?.region, result?.city].filter(Boolean))].join(" ");
  const { latency, jitter } = quality(result?.samples ?? []);
  const summary =
    result && result.node === node
      ? [result.direct ? "直连" : "代理", result.ip, region, result.isp, latency]
          .filter(Boolean)
          .join(" · ")
      : "检测出口 IP 与网络质量";

  return (
    <div
      className="kpi-sub"
      onClick={(e) => e.stopPropagation()}
      onMouseDown={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        title={summary}
        className="text-link"
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 4,
          fontSize: 12,
          maxWidth: "100%",
        }}
        onClick={() => {
          setOpen(true);
          if ((!result || result.node !== node) && !busy) void run();
        }}
      >
        <Globe size={13} style={{ display: "block", flexShrink: 0 }} />
        <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
          {busy ? "正在检测出口…" : summary}
        </span>
        <ChevronRight size={12} style={{ display: "block", flexShrink: 0 }} />
      </button>
      {open &&
        createPortal(
          <Modal
            open
            title="当前出站详情"
            icon={<Globe size={16} />}
            subtitle={node}
            size="compact"
            onClose={() => setOpen(false)}
            footer={
              <>
                {result && (
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => copy(result.ip, "已复制出口 IP")}
                  >
                    复制 IP
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={busy}
                  onClick={run}
                >
                  {busy ? "检测中…" : "重新检测"}
                </button>
              </>
            }
          >
            <div className="probe-modal-body">
              {busy && !result && (
                <div className="probe-loading-box">
                  <Loader2 size={18} className="is-spinning" />
                  <span>正在检测出口与网络质量</span>
                </div>
              )}
              {error && (
                <div className="form-error-banner" role="alert">
                  {error}
                </div>
              )}
              {result && (
                <div className="probe-exit-card">
                  <div className="probe-exit-top">
                    <div style={{ minWidth: 0, overflowWrap: "anywhere" }}>
                      <div className="probe-exit-label">
                        {result.direct ? "直连出口" : "代理出口"} ·{" "}
                        <span className="mono">{result.checkedAt}</span>
                      </div>
                      <div className="probe-exit-ip mono">{result.ip}</div>
                    </div>
                    <span className="badge badge-neutral mono">
                      有效样本 {result.samples.length}/3
                    </span>
                  </div>
                  <div className="probe-exit-meta-grid">
                    {[
                      ["地区", region || "未知", false],
                      ["运营商", [result.isp, result.asn].filter(Boolean).join(" · ") || "未知", false],
                      ["HTTP 延迟", latency, true],
                      ["抖动", jitter, true],
                    ].map(([k, v, isMono]) => (
                      <div className="probe-meta-cell" key={String(k)}>
                        <span className="probe-meta-k">{k}</span>
                        <span
                          className={`probe-meta-v ${isMono ? "mono" : ""}`}
                          style={{ whiteSpace: "normal", overflowWrap: "anywhere" }}
                        >
                          {v}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              )}
              <div className="probe-loading-sub">
                仅代表本次指定出口。抖动取相邻延迟差的绝对值均值；同一出口每 15 秒可检测一次。
              </div>
            </div>
          </Modal>,
          document.body,
        )}
    </div>
  );
}
