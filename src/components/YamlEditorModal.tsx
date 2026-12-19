import { useEffect, useMemo, useRef, useState } from "react";
import { Code2, FileCheck2 } from "lucide-react";
import { Modal } from "./Modal";
import { SelectMenu } from "./SelectMenu";
import {
  buildSubscriptionUpdateProxyOptions,
  normalizeUpdateProxyValue,
} from "../lib/proxyNodes";
import type { ProxiesOverview, SubscriptionYamlPayload } from "../types";

const INTERVAL_OPTIONS = [
  { value: "43200", label: "每 12 小时" },
  { value: "86400", label: "每 24 小时" },
  { value: "0", label: "仅手动更新" },
];

interface YamlEditorModalProps {
  open: boolean;
  payload: SubscriptionYamlPayload | null;
  proxies: ProxiesOverview;
  onClose: () => void;
  onSave: (params: {
    id: string;
    name: string;
    url: string;
    interval: number;
    yamlContent: string;
    updateProxy?: string;
  }) => Promise<void>;
}

export function YamlEditorModal({
  open,
  payload,
  proxies,
  onClose,
  onSave,
}: YamlEditorModalProps) {
  const [name, setName] = useState(() => payload?.subscription.name ?? "");
  const [url, setUrl] = useState(() => payload?.subscription.url ?? "");
  const [interval, setInterval] = useState(() =>
    String(payload?.subscription.interval ?? 86400)
  );
  const [updateProxy, setUpdateProxy] = useState(() =>
    normalizeUpdateProxyValue(payload?.subscription.updateProxy)
  );
  const [content, setContent] = useState(() => payload?.content ?? "");
  const [lintMsg, setLintMsg] = useState<string>("YAML 语法校验通过");
  const [lintOk, setLintOk] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const gutterRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (open && payload) {
      setName(payload.subscription.name);
      setUrl(payload.subscription.url);
      setInterval(String(payload.subscription.interval ?? 86400));
      setUpdateProxy(normalizeUpdateProxyValue(payload.subscription.updateProxy));
      setContent(payload.content);
      setLintOk(true);
      setLintMsg("YAML 语法校验通过");
      setError(null);
    }
  }, [open, payload]);

  const updateProxyOptions = useMemo(
    () => buildSubscriptionUpdateProxyOptions(proxies, updateProxy),
    [proxies, updateProxy]
  );

  const intervalOptions = useMemo(() => {
    if (INTERVAL_OPTIONS.some((o) => o.value === interval)) {
      return INTERVAL_OPTIONS;
    }
    const hrs = Math.max(1, Math.round(Number(interval) / 3600));
    return [
      { value: interval, label: `自定义 (${hrs} 小时)` },
      ...INTERVAL_OPTIONS,
    ];
  }, [interval]);

  const lineCount = useMemo(
    () => Math.max(13, content.split("\n").length),
    [content]
  );

  const checkQuickSyntax = () => {
    const lines = content.split("\n");
    for (let i = 0; i < lines.length; i++) {
      if (lines[i].includes("\t")) {
        setLintOk(false);
        setLintMsg(`第 ${i + 1} 行包含 Tab 缩进，请改为空格`);
        return;
      }
    }
    setLintOk(true);
    setLintMsg("基础格式校验通过（保存时将由后端完整解析）");
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!payload) return;
    setSaving(true);
    setError(null);
    try {
      await onSave({
        id: payload.subscription.id,
        name,
        url,
        interval: Number(interval),
        yamlContent: content,
        updateProxy: payload.subscription.kind === "http" ? updateProxy : undefined,
      });
      onClose();
    } catch (err) {
      const msg = String(err);
      setLintOk(false);
      setLintMsg("保存校验失败");
      setError(msg);
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      open={open}
      title="编辑订阅与 YAML 配置"
      titleBadge={
        <span className={`badge ${lintOk ? "badge-success" : "badge-error"}`}>
          {lintMsg}
        </span>
      }
      subtitle={payload?.filePath}
      icon={<Code2 size={16} />}
      size="wide"
      onClose={onClose}
      leftFooter={
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={checkQuickSyntax}
        >
          <FileCheck2 size={14} style={{ color: "var(--primary)" }} />
          <span>校验格式</span>
        </button>
      }
      footer={
        <>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onClose}>
            取消
          </button>
          <button
            type="submit"
            form="stitch-yaml-form"
            className="btn btn-primary btn-sm"
            disabled={saving || !name.trim()}
          >
            {saving ? "校验并重载..." : "保存并重载内核"}
          </button>
        </>
      }
    >
      <form
        id="stitch-yaml-form"
        onSubmit={handleSubmit}
        style={{ display: "flex", flexDirection: "column", gap: 12 }}
      >
        {error && <div className="form-error-banner" role="alert">{error}</div>}
        {/* Stitch 09_modal_yaml exact 4-column metadata row */}
        <div className="form-grid-4">
          <div className="field">
            <label className="field-label">订阅名称</label>
            <input
              type="text"
              className="input"
              value={name}
              onChange={(e) => setName(e.target.value)}
              required
            />
          </div>

          <div className="field" style={{ gridColumn: "span 2" }}>
            <label className="field-label">
              {payload?.subscription.kind === "http" ? "订阅链接" : "源文件名"}
            </label>
            <input
              type="text"
              className="input mono"
              value={url}
              disabled={payload?.subscription.kind !== "http"}
              onChange={(e) => setUrl(e.target.value)}
            />
          </div>

          <div className="field">
            <label className="field-label">自动更新间隔</label>
            <SelectMenu
              ariaLabel="自动更新间隔"
              value={payload?.subscription.kind === "file" ? "0" : interval}
              disabled={payload?.subscription.kind === "file"}
              options={intervalOptions}
              onChange={setInterval}
            />
          </div>
        </div>

        {payload?.subscription.kind === "http" && (
          <div className="field">
            <label className="field-label">
              更新通道（选择代理组将在更新时逐节点轮询，直到拉取成功即停）
            </label>
            <SelectMenu
              ariaLabel="订阅更新通道"
              value={updateProxy}
              options={updateProxyOptions}
              onChange={setUpdateProxy}
              searchable
              searchPlaceholder="搜索代理组或节点..."
            />
          </div>
        )}

        {/* YAML Editor with line numbers */}
        <div className="yaml-editor-shell">
          <div className="yaml-editor-bar">
            <span className="mono">YAML 源码编辑</span>
            <span>UTF-8 · LF · 2 空格缩进</span>
          </div>
          <div className="yaml-editor-grid">
            <div ref={gutterRef} className="yaml-gutter" aria-hidden="true">
              {Array.from({ length: lineCount }, (_, i) => (
                <div key={i}>{i + 1}</div>
              ))}
            </div>
            <textarea
              className="yaml-textarea"
              spellCheck={false}
              value={content}
              placeholder="# 若远程订阅尚未缓存到本地，请先点击「更新」拉取后编辑，或直接在此粘贴 YAML"
              onChange={(e) => {
                setContent(e.target.value);
                setLintOk(true);
                setLintMsg("已修改，待校验");
              }}
              onScroll={(e) => {
                if (gutterRef.current) {
                  gutterRef.current.scrollTop = e.currentTarget.scrollTop;
                }
              }}
            />
          </div>
        </div>
      </form>
    </Modal>
  );
}
