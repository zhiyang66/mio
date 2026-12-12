import { useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  Code2,
  Copy,
  FileCode2,
  Loader2,
  Play,
  Save,
  Sparkles,
} from "lucide-react";
import { api } from "../lib/api";
import type {
  GlobalOverrideConfig,
  GlobalOverrideValidationResult,
  SaveGlobalOverrideResponse,
} from "../types";
import { MarkdownView } from "./MarkdownView";
import { Modal } from "./Modal";
import { SlidingTabs } from "./SlidingTabs";

interface GlobalOverrideModalProps {
  open: boolean;
  initialConfig: GlobalOverrideConfig;
  onClose: () => void;
  onSaved: (resp: SaveGlobalOverrideResponse) => void;
  onInspectGeneratedYaml?: () => void;
  onCopyText?: (text: string, label: string) => void;
}

interface OverrideSnippet {
  id: string;
  label: string;
  yaml: string;
}

const SNIPPETS: OverrideSnippet[] = [
  {
    id: "doh-dns",
    label: "+ 自定义 DoH DNS",
    yaml: `dns:\n  default-nameserver:\n    - 223.5.5.5\n    - 119.29.29.29\n  nameserver:\n    - https://dns.alidns.com/dns-query\n    - https://doh.pub/dns-query\n`,
  },
  {
    id: "hosts",
    label: "+ 自定义 Hosts",
    yaml: `hosts:\n  nas.home: 192.168.1.10\n  router.home: 192.168.1.1\n`,
  },
  {
    id: "prepend-rules",
    label: "+ 前置分流规则",
    yaml: `prepend-rules:\n  - DOMAIN-SUFFIX,corp.internal,DIRECT\n`,
  },
  {
    id: "block-quic",
    label: "+ 屏蔽 QUIC (UDP 443)",
    yaml: `append-rules:\n  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT\n`,
  },
];

export function GlobalOverrideModal({
  open,
  initialConfig,
  onClose,
  onSaved,
  onInspectGeneratedYaml,
  onCopyText,
}: GlobalOverrideModalProps) {
  const [activeTab, setActiveTab] = useState<"editor" | "guide">("editor");
  const [enabled, setEnabled] = useState(initialConfig.enabled);
  const [yaml, setYaml] = useState(initialConfig.yaml);
  const [validating, setValidating] = useState(false);
  const [saving, setSaving] = useState(false);
  const [validation, setValidation] = useState<GlobalOverrideValidationResult | null>(null);
  const [guideMd, setGuideMd] = useState<string>("");
  const [loadingGuide, setLoadingGuide] = useState(false);
  const wasOpenRef = useRef(false);

  useEffect(() => {
    if (open && !wasOpenRef.current) {
      setEnabled(initialConfig.enabled);
      setYaml(initialConfig.yaml);
      setValidation(null);
      setActiveTab("editor");
    }
    wasOpenRef.current = open;
  }, [open, initialConfig.enabled, initialConfig.yaml]);

  useEffect(() => {
    if (!open || activeTab !== "guide") return;
    let cancelled = false;
    setLoadingGuide(true);
    api
      .getAiGuide("yaml")
      .then((md) => {
        if (!cancelled) setGuideMd(md);
      })
      .catch((err) => {
        if (!cancelled) setGuideMd(`加载 YAML 覆写教程失败：${String(err)}`);
      })
      .finally(() => {
        if (!cancelled) setLoadingGuide(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, activeTab]);

  const handleInsertSnippet = (snippet: OverrideSnippet) => {
    setYaml((prev) => {
      const trimmed = prev.trimEnd();
      if (!trimmed) return snippet.yaml;
      return `${trimmed}\n\n${snippet.yaml}`;
    });
    if (!enabled) setEnabled(true);
    setValidation(null);
  };

  const handleValidate = async () => {
    setValidating(true);
    try {
      const res = await api.validateGlobalOverride(yaml, enabled);
      setValidation(res);
    } catch (err) {
      setValidation({
        valid: false,
        coreChecked: false,
        message: "校验请求失败",
        warnings: [],
        appliedKeys: [],
        errorDetail: String(err),
      });
    } finally {
      setValidating(false);
    }
  };

  const handleSave = async () => {
    setSaving(true);
    try {
      const resp = await api.saveGlobalOverride(yaml, enabled);
      setValidation(resp.validation);
      onSaved(resp);
      onClose();
    } catch (err) {
      const detail = String(err);
      setValidation({
        valid: false,
        coreChecked: detail.includes("mihomo -t"),
        message: "保存失败（已保持原有生效配置不变）",
        warnings: [],
        appliedKeys: [],
        errorDetail: detail,
      });
    } finally {
      setSaving(false);
    }
  };

  const lineCount = yaml ? yaml.split("\n").length : 0;

  return (
    <Modal
      open={open}
      title="YAML 全局覆写"
      subtitle="在 Mio 生成的最终 Mihomo 配置末尾做深度合并；保存前自动执行 mihomo -t 真内核校验"
      icon={<FileCode2 size={17} />}
      size="wide"
      onClose={onClose}
      leftFooter={
        onInspectGeneratedYaml ? (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={onInspectGeneratedYaml}
          >
            <Code2 size={13} />
            <span>查看当前生效 YAML</span>
          </button>
        ) : undefined
      }
      footer={
        <>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onClose}>
            取消
          </button>
          {activeTab === "editor" && (
            <>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={validating || saving}
                onClick={() => void handleValidate()}
              >
                {validating ? (
                  <Loader2 size={13} className="is-spinning" />
                ) : (
                  <Play size={13} />
                )}
                <span>mihomo -t 预检</span>
              </button>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={saving || validating}
                onClick={() => void handleSave()}
              >
                {saving ? (
                  <Loader2 size={13} className="is-spinning" />
                ) : (
                  <Save size={13} />
                )}
                <span>保存并热重载</span>
              </button>
            </>
          )}
        </>
      }
    >
      <div className="override-modal-toolbar">
        <SlidingTabs
          activeKey={activeTab}
          role="tablist"
          aria-label="YAML 全局覆写视图切换"
          className="seg-tabs"
        >
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "editor"}
            className={`seg-btn compact ${activeTab === "editor" ? "active-blue" : ""}`}
            onClick={() => setActiveTab("editor")}
          >
            <FileCode2 size={13} />
            <span>覆写编辑器</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "guide"}
            className={`seg-btn compact ${activeTab === "guide" ? "active-blue" : ""}`}
            onClick={() => setActiveTab("guide")}
          >
            <BookOpen size={13} />
            <span>编写教程 (MD)</span>
          </button>
        </SlidingTabs>

        {activeTab === "editor" ? (
          <label className="override-enable-toggle">
            <span className="override-enable-label">
              {enabled ? "已开启覆写" : "暂未启用"}
            </span>
            <button
              type="button"
              role="switch"
              aria-checked={enabled}
              aria-label="启用全局覆写"
              className="switch"
              onClick={() => setEnabled((v) => !v)}
            >
              <span className="switch-thumb" />
            </button>
          </label>
        ) : (
          onCopyText &&
          guideMd && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => onCopyText(guideMd, "已复制 YAML 全局覆写教程 Markdown")}
            >
              <Copy size={13} />
              <span>复制 Markdown</span>
            </button>
          )
        )}
      </div>

      {activeTab === "editor" ? (
        <div className="override-editor-body">
          <div className="override-snippet-bar">
            <span className="override-snippet-title">
              <Sparkles size={12} />
              <span>常用片段：</span>
            </span>
            {SNIPPETS.map((sn) => (
              <button
                key={sn.id}
                type="button"
                className="health-region-pill"
                onClick={() => handleInsertSnippet(sn)}
              >
                {sn.label}
              </button>
            ))}
          </div>

          <div className="override-textarea-wrap">
            <textarea
              className="override-textarea mono"
              spellCheck={false}
              value={yaml}
              placeholder={`# 留空则按 Mio 默认配置生效；支持 Map 深度合并与 prepend-/append- 操作符\n# 示例：\nhosts:\n  nas.home: 192.168.1.10\nprepend-rules:\n  - DOMAIN-SUFFIX,corp.internal,DIRECT\nappend-rules:\n  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT`}
              onChange={(e) => {
                setYaml(e.target.value);
                if (validation) setValidation(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Tab") {
                  e.preventDefault();
                  const el = e.currentTarget;
                  const start = el.selectionStart;
                  const end = el.selectionEnd;
                  const next = yaml.slice(0, start) + "  " + yaml.slice(end);
                  setYaml(next);
                  if (validation) setValidation(null);
                  window.requestAnimationFrame(() => {
                    el.selectionStart = el.selectionEnd = start + 2;
                  });
                }
              }}
            />
            <div className="override-textarea-meta mono">
              <span>{lineCount} 行 · {yaml.length} 字符</span>
              <span>保护字段：external-controller / secret / __MioProbe 自动托管</span>
            </div>
          </div>

          {validation && (
            <div
              className={`override-validation-box ${
                validation.valid ? "is-ok" : "is-error"
              }`}
            >
              <div className="override-validation-head">
                {validation.valid ? (
                  <CheckCircle2 size={15} />
                ) : (
                  <AlertTriangle size={15} />
                )}
                <span>{validation.message}</span>
                {validation.coreChecked && (
                  <span className="badge badge-neutral mono">mihomo -t</span>
                )}
              </div>

              {validation.appliedKeys.length > 0 && (
                <div className="override-applied-keys">
                  <span className="override-applied-label">已识别覆写键：</span>
                  {validation.appliedKeys.map((k) => (
                    <span key={k} className="badge badge-primary mono">
                      {k}
                    </span>
                  ))}
                </div>
              )}

              {validation.warnings.length > 0 && (
                <ul className="override-warning-list">
                  {validation.warnings.map((w, i) => (
                    <li key={i}>{w}</li>
                  ))}
                </ul>
              )}

              {validation.errorDetail && (
                <pre className="override-error-pre mono">{validation.errorDetail}</pre>
              )}
            </div>
          )}
        </div>
      ) : (
        <div className="override-guide-scroll">
          {loadingGuide ? (
            <div className="override-guide-loading">
              <Loader2 size={16} className="is-spinning" />
              <span>正在生成当前实例的实时 YAML 覆写教程…</span>
            </div>
          ) : (
            <MarkdownView content={guideMd} />
          )}
        </div>
      )}
    </Modal>
  );
}
