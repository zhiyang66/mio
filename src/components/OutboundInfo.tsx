import { ChevronRight, Globe, Loader2 } from "lucide-react";
import { useState } from "react";
import { createPortal } from "react-dom";
import type { OutboundResult } from "../types";
import { api } from "../lib/api";
import { Modal } from "./Modal";

export function quality(samples: number[]) {
  const valid = samples.filter((s) => Number.isFinite(s) && s >= 0);
  const mean = (list: number[]) =>
    list.length ? Math.round(list.reduce((s, n) => s + n, 0) / list.length) + " ms" : "—";
  return { latency: mean(valid), jitter: mean(valid.slice(1).map((s, i) => Math.abs(s - valid[i]))) };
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
  async function run() {
    setBusy(true);
    setError("");
    try {
      setResult(await api.probeOutbound(node));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const region = [...new Set([result?.country, result?.region, result?.city].filter(Boolean))].join(" ");
  const { latency, jitter } = quality(result?.samples ?? []);
  const summary = result
    ? [result.direct ? "直连" : "代理", result.ip, region, result.isp, latency]
        .filter(Boolean)
        .join(" · ")
    : "检测出口 IP 与网络质量";
  return (
    <div className="kpi-sub" onClick={(e) => e.stopPropagation()}>
      <button
        type="button"
        title={summary}
        className="kpi-sub"
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 4,
          fontSize: 12,
          color: "var(--primary)",
          padding: 0,
          border: 0,
          background: "none",
          maxWidth: "100%",
          cursor: "pointer",
        }}
        onClick={() => {
          setOpen(true);
          if (!result && !busy) void run();
        }}
      >
        <Globe size={13} style={{ flexShrink: 0 }} />
        <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
          {busy ? "正在检测出口…" : summary}
        </span>
        <ChevronRight size={12} style={{ flexShrink: 0 }} />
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
                  <button className="btn btn-secondary" onClick={() => copy(result.ip, "已复制出口 IP")}>
                    复制 IP
                  </button>
                )}
                <button className="btn btn-primary" disabled={busy} onClick={run}>
                  {busy ? "检测中…" : "重新检测"}
                </button>
              </>
            }
          >
            <div className="probe-modal-body">
              {busy && !result && (
                <div className="probe-loading-box">
                  <Loader2 size={18} className="is-spinning" />
                  正在检测出口与网络质量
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
                        {result.direct ? "直连出口" : "代理出口"} · {result.checkedAt}
                      </div>
                      <div className="probe-exit-ip">{result.ip}</div>
                    </div>
                    <span className="badge badge-neutral">有效样本 {result.samples.length}/3</span>
                  </div>
                  <div className="probe-exit-meta-grid">
                    {[
                      ["地区", region || "未知"],
                      ["运营商", [result.isp, result.asn].filter(Boolean).join(" · ") || "未知"],
                      ["HTTP 延迟", latency],
                      ["抖动", jitter],
                      ["丢包率", "未知"],
                      ["采样目标", "gstatic"],
                    ].map(([k, v]) => (
                      <div className="probe-meta-cell" key={k}>
                        <span className="probe-meta-k">{k}</span>
                        <span
                          className="probe-meta-v"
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
                仅代表本次指定出口。抖动取相邻延迟差的绝对值均值，HTTP 超时不计为丢包。每 20
                秒可检测一次。
              </div>
            </div>
          </Modal>,
          document.body,
        )}
    </div>
  );
}
