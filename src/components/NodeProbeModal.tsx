import { useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Copy,
  Globe2,
  Link2,
  Loader2,
  RefreshCw,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import { api } from "../lib/api";
import { splitNodePrefix } from "../lib/proxyNodes";
import type { NodeExitProbeResult } from "../types";
import { Modal } from "./Modal";

interface NodeProbeModalProps {
  open: boolean;
  nodeName: string | null;
  onClose: () => void;
}

export function NodeProbeModal({ open, nodeName, onClose }: NodeProbeModalProps) {
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<NodeExitProbeResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copiedIp, setCopiedIp] = useState(false);
  const probeSeqRef = useRef(0);

  const runProbe = async (target: string) => {
    const seq = ++probeSeqRef.current;
    setLoading(true);
    setError(null);
    try {
      const res = await api.probeNodeExit(target);
      if (probeSeqRef.current !== seq) return;
      setResult(res);
    } catch (e) {
      if (probeSeqRef.current !== seq) return;
      setError(String(e));
      setResult(null);
    } finally {
      if (probeSeqRef.current === seq) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    if (!open || !nodeName) {
      probeSeqRef.current += 1;
      setLoading(false);
      setResult(null);
      setError(null);
      setCopiedIp(false);
      return;
    }
    void runProbe(nodeName);
    return () => {
      probeSeqRef.current += 1;
    };
  }, [open, nodeName]);

  if (!open || !nodeName) return null;

  const parsed = splitNodePrefix(nodeName);

  const handleCopyIp = () => {
    if (!result?.exitIp) return;
    const text = result.exitIp;
    const markCopied = () => {
      setCopiedIp(true);
      window.setTimeout(() => setCopiedIp(false), 1500);
    };
    const fallbackCopy = () => {
      try {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        document.execCommand("copy");
        document.body.removeChild(ta);
        markCopied();
      } catch {
        // ignore
      }
    };
    if (navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(text).then(markCopied).catch(fallbackCopy);
    } else {
      fallbackCopy();
    }
  };

  return (
    <Modal
      open={open}
      title="节点出口与 AI / 流媒体检测"
      subtitle={`通过独立本地探测通道检测「${parsed.label}」，不影响当前上网连接`}
      onClose={onClose}
      size="default"
      footer={
        <>
          <button
            type="button"
            className="btn btn-secondary"
            disabled={loading}
            onClick={() => void runProbe(nodeName)}
          >
            <RefreshCw size={14} className={loading ? "is-spinning" : ""} />
            <span>重新检测</span>
          </button>
          <button type="button" className="btn btn-primary" onClick={onClose}>
            <span>关闭</span>
          </button>
        </>
      }
    >
      <div className="probe-modal-body">
        {loading && (
          <div className="probe-loading-box">
            <Loader2 size={24} className="is-spinning" style={{ color: "var(--primary)" }} />
            <div className="probe-loading-title">
              正在探测出口 IP 与 6 项 AI / 流媒体服务...
            </div>
            <div className="probe-loading-sub">
              使用隔离探测通道，不会切换你的策略组或断开现有连接（通常耗时 2~5 秒）
            </div>
          </div>
        )}

        {!loading && error && (
          <div className="form-error-banner">
            <strong>检测失败：</strong> {error}
          </div>
        )}

        {!loading && result && (
          <>
            {/* Exit IP & Geo/ASN Profile Card */}
            <div className="probe-exit-card">
              <div className="probe-exit-top">
                <div className="probe-exit-main">
                  <div className="probe-exit-label">真实出口 IP</div>
                  <div className="probe-exit-ip-row">
                    <span className="probe-exit-ip mono">
                      {result.exitIp || "获取失败"}
                    </span>
                    {result.exitIp && (
                      <button
                        type="button"
                        className="btn btn-ghost btn-xs"
                        onClick={handleCopyIp}
                        title="复制出口 IP"
                      >
                        {copiedIp ? (
                          <Check size={12} style={{ color: "var(--success)" }} />
                        ) : (
                          <Copy size={12} />
                        )}
                        <span>{copiedIp ? "已复制" : "复制"}</span>
                      </button>
                    )}
                  </div>
                </div>

                <div className="probe-exit-badges">
                  {result.ipType === "residential" && (
                    <span className="badge badge-success">
                      <ShieldCheck size={12} />
                      <span>住宅 / 非典型机房 IP</span>
                    </span>
                  )}
                  {result.ipType === "datacenter" && (
                    <span className="badge badge-neutral">机房 / IDC IP</span>
                  )}
                  {result.latencyMs != null && (
                    <span className="badge badge-primary mono">
                      {result.latencyMs} ms
                    </span>
                  )}
                </div>
              </div>

              <div className="probe-exit-meta-grid">
                <div className="probe-meta-cell">
                  <span className="probe-meta-k">归属地区</span>
                  <span className="probe-meta-v">
                    <Globe2 size={13} />
                    <span>
                      {[result.country, result.city].filter(Boolean).join(" · ") || "未知"}
                      {result.countryCode ? ` (${result.countryCode})` : ""}
                    </span>
                  </span>
                </div>
                <div className="probe-meta-cell">
                  <span className="probe-meta-k">运营商 / ASN</span>
                  <span className="probe-meta-v mono" title={result.isp || ""}>
                    {[result.asn, result.isp].filter(Boolean).join(" · ") || "未知"}
                  </span>
                </div>
              </div>

              {result.dialerProxy && (
                <div className="probe-chain-ribbon">
                  <Link2 size={13} />
                  <span>
                    链式双跳出口：本机 → <strong>{result.dialerProxy}</strong> →{" "}
                    <strong>{parsed.label}</strong>
                  </span>
                </div>
              )}
            </div>

            {/* 6-Service AI & Streaming Matrix */}
            <div className="probe-services-section">
              <div className="probe-services-head">
                <span className="probe-services-title">AI 与流媒体连通矩阵</span>
                <span className="mono" style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                  检测于 {result.checkedAt}
                </span>
              </div>

              <div className="probe-services-grid">
                {result.services.map((svc) => {
                  const tone =
                    svc.status === "ok"
                      ? "ok"
                      : svc.status === "partial"
                        ? "warn"
                        : "bad";
                  return (
                    <div key={svc.id} className={`probe-svc-card ${tone}`}>
                      <div className="probe-svc-head">
                        <span className="probe-svc-name">
                          {svc.status === "ok" ? (
                            <CheckCircle2 size={14} style={{ color: "var(--success)" }} />
                          ) : svc.status === "partial" ? (
                            <AlertTriangle size={14} style={{ color: "var(--warning)" }} />
                          ) : (
                            <XCircle size={14} style={{ color: "var(--error)" }} />
                          )}
                          <span>{svc.name}</span>
                        </span>
                        {svc.latencyMs != null && (
                          <span className="mono probe-svc-ms">{svc.latencyMs}ms</span>
                        )}
                      </div>
                      <div className="probe-svc-detail">{svc.detail}</div>
                    </div>
                  );
                })}
              </div>
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}
