import { useEffect, useRef, useState } from "react";
import {
  CheckCircle2,
  Cloud,
  CloudDownload,
  CloudUpload,
  Download,
  Lock,
  Loader2,
  PlugZap,
  ShieldCheck,
  Upload,
} from "lucide-react";
import { api } from "../lib/api";
import type {
  AppStateSnapshot,
  BackupInspectResult,
  BackupScopes,
  WebDavSyncConfig,
} from "../types";
import { HelpTip } from "./HelpTip";
import { Modal } from "./Modal";
import { SlidingTabs } from "./SlidingTabs";

interface BackupSyncCardProps {
  webdav?: WebDavSyncConfig;
  onApplySnapshot: (snap: AppStateSnapshot) => void;
  onToast: (msg: string, isError?: boolean) => void;
}

const DEFAULT_SCOPES: BackupScopes = {
  subscriptions: true,
  manualRules: true,
  proxyGroups: true,
  customNodes: true,
  devicePolicies: true,
  includeLocalYaml: true,
  globalOverride: true,
};

export function BackupSyncCard({
  webdav,
  onApplySnapshot,
  onToast,
}: BackupSyncCardProps) {
  const [scopes, setScopes] = useState<BackupScopes>(DEFAULT_SCOPES);
  const [exportPass, setExportPass] = useState("");
  const [exporting, setExporting] = useState(false);

  // WebDAV state
  const [davUrl, setDavUrl] = useState(webdav?.url || "");
  const [davUser, setDavUser] = useState(webdav?.username || "");
  const [davPass, setDavPass] = useState(webdav?.password || "");
  const [davFile, setDavFile] = useState(webdav?.fileName || "mio-sync.json");
  const [davEncryptPass, setDavEncryptPass] = useState("");
  const [davBusy, setDavBusy] = useState<null | "test" | "push" | "pull">(null);

  useEffect(() => {
    setDavUrl(webdav?.url || "");
    setDavUser(webdav?.username || "");
    setDavPass(webdav?.password || "");
    setDavFile(webdav?.fileName || "mio-sync.json");
  }, [webdav?.url, webdav?.username, webdav?.password, webdav?.fileName]);

  // Import / Pull diff preview modal state
  const [pendingRaw, setPendingRaw] = useState<string | null>(null);
  const [pendingSource, setPendingSource] = useState<"local" | "webdav">("local");
  const [pendingPass, setPendingPass] = useState("");
  const [inspect, setInspect] = useState<BackupInspectResult | null>(null);
  const [importMode, setImportMode] = useState<"merge" | "overwrite">("merge");
  const [importScopes, setImportScopes] = useState<BackupScopes>(DEFAULT_SCOPES);
  const [importing, setImporting] = useState(false);
  const [unlocking, setUnlocking] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);

  const closeImportModal = () => {
    setInspect(null);
    setPendingRaw(null);
    setPendingPass("");
    setImportError(null);
    setUnlocking(false);
  };

  const fileInputRef = useRef<HTMLInputElement>(null);

  const toggleScope = (key: keyof BackupScopes) => {
    setScopes((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const buildDavCfg = (): WebDavSyncConfig => ({
    url: davUrl.trim(),
    username: davUser.trim(),
    password: davPass,
    fileName: davFile.trim() || "mio-sync.json",
    lastSyncAt: webdav?.lastSyncAt ?? null,
    lastSyncAction: webdav?.lastSyncAction ?? null,
    lastSyncDevice: webdav?.lastSyncDevice ?? null,
  });

  const handleExportLocal = async () => {
    setExporting(true);
    try {
      const res = await api.exportBackup(scopes, exportPass.trim() || null);
      const blob = new Blob([res.content], { type: "application/json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = res.fileName;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
      onToast(
        `已导出配置备份 ${res.fileName}（${res.encrypted ? "AES-256 加密" : "明文"}）`
      );
    } catch (e) {
      onToast(`导出失败：${e}`, true);
    } finally {
      setExporting(false);
    }
  };

  const openInspectModal = async (
    rawJson: string,
    src: "local" | "webdav",
    pass: string
  ) => {
    setImportError(null);
    setPendingRaw(rawJson);
    setPendingSource(src);
    setPendingPass(pass);
    try {
      const res = await api.inspectBackup(rawJson, pass.trim() || null);
      setInspect(res);
      setImportScopes(res.availableScopes);
      setImportMode("merge");
    } catch (e) {
      setInspect(null);
      setPendingRaw(null);
      onToast(String(e), true);
    }
  };

  const handlePickLocalFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const text = typeof reader.result === "string" ? reader.result : "";
      if (!text.trim()) {
        onToast("备份文件内容为空", true);
        return;
      }
      void openInspectModal(text, "local", exportPass);
    };
    reader.readAsText(file);
  };

  const handleUnlockEncrypted = async () => {
    if (!pendingRaw || unlocking) return;
    setUnlocking(true);
    setImportError(null);
    try {
      const res = await api.inspectBackup(pendingRaw, pendingPass.trim() || null);
      setInspect(res);
      setImportScopes(res.availableScopes);
    } catch (e) {
      setImportError(String(e));
    } finally {
      setUnlocking(false);
    }
  };

  const handleConfirmImport = async () => {
    if (!pendingRaw) return;
    setImporting(true);
    setImportError(null);
    try {
      const snap = await api.importBackup(
        pendingRaw,
        pendingPass.trim() || null,
        importMode,
        importScopes
      );
      onApplySnapshot(snap);
      onToast(
        importMode === "merge"
          ? "已智能合并配置并热重载内核"
          : "已覆盖还原配置并热重载内核"
      );
      setPendingRaw(null);
      setInspect(null);
    } catch (e) {
      setImportError(String(e));
    } finally {
      setImporting(false);
    }
  };

  const handleTestWebDav = async () => {
    setDavBusy("test");
    try {
      const cfg = buildDavCfg();
      const res = await api.testWebDav(cfg);
      onToast(res.message, !res.ok);
      if (res.ok) {
        const snap = await api.saveWebDavConfig(cfg);
        onApplySnapshot(snap);
      }
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setDavBusy(null);
    }
  };

  const handlePushWebDav = async () => {
    setDavBusy("push");
    try {
      const cfg = buildDavCfg();
      const res = await api.pushWebDav(cfg, scopes, davEncryptPass.trim() || null);
      const snap = await api.getAppState();
      onApplySnapshot(snap);
      onToast(res.message);
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setDavBusy(null);
    }
  };

  const handlePullWebDav = async () => {
    setDavBusy("pull");
    try {
      const cfg = buildDavCfg();
      const res = await api.pullWebDavInspect(cfg, davEncryptPass.trim() || null);
      if (res.rawContent && res.inspect) {
        setPendingRaw(res.rawContent);
        setPendingSource("webdav");
        setPendingPass(davEncryptPass);
        setInspect(res.inspect);
        setImportScopes(res.inspect.availableScopes);
        setImportMode("merge");
        setImportError(null);
      }
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setDavBusy(null);
    }
  };

  const scopeDefs: Array<{ key: keyof BackupScopes; label: string }> = [
    { key: "subscriptions", label: "订阅列表" },
    { key: "includeLocalYaml", label: "本地 YAML 文件" },
    { key: "manualRules", label: "我的手动规则" },
    { key: "proxyGroups", label: "自定义分组" },
    { key: "customNodes", label: "自建与链式节点" },
    { key: "devicePolicies", label: "OpenWrt 设备策略" },
    { key: "globalOverride", label: "YAML 全局覆写" },
  ];

  return (
    <div className="settings-group">
      <div className="settings-group-head">
        <div className="settings-group-title-row">
          <h3 className="settings-group-title">配置备份与桌面 ↔ OpenWrt 跨端同步</h3>
          <HelpTip
            title="跨端同步如何防止冲突？"
            summary="同步包仅包含订阅、我的手动规则、自定义分组、自建/链式节点、设备分流策略与 YAML 全局覆写，自动隔离每台设备专属的系统代理、TUN、监听端口、本地 API 与访问密码，电脑与路由器之间互传绝不互相破坏。"
            recommend="公有云 WebDAV（坚果云/Alist）建议填写加密口令，确保订阅链接密文传输"
          />
        </div>
        <span className="settings-group-hint">自动隔离本机端口与 TUN 开关</span>
      </div>

      <section className="card setting-section">
        {/* Shared Sync Scopes */}
        <div className="setting-row vertical">
          <div className="setting-info">
            <div className="setting-title">
              <span>备份 / 同步包含内容</span>
              <span className="badge badge-success">
                <ShieldCheck size={12} />
                <span>跨端安全隔离</span>
              </span>
            </div>
            <div className="setting-desc">
              选择导出或推送到 WebDAV 时携带的配置范围；桌面端同步 OpenWrt 设备策略时会自动无损保留。
            </div>
          </div>
          <div className="sync-scope-pills">
            {scopeDefs.map(({ key, label }) => {
              const on = scopes[key];
              return (
                <button
                  key={key}
                  type="button"
                  className={`health-region-pill ${on ? "active" : ""}`}
                  onClick={() => toggleScope(key)}
                >
                  {on && <CheckCircle2 size={12} />}
                  <span>{label}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Local Encrypted / Plain Backup */}
        <div className="setting-row">
          <div className="setting-info">
            <div className="setting-title">
              <span>本地备份与恢复</span>
              {exportPass.trim() && (
                <span className="badge badge-primary">
                  <Lock size={11} />
                  <span>AES-256 加密</span>
                </span>
              )}
            </div>
            <div className="setting-desc">
              导出单文件 JSON 备份（可选口令加密）；导入前先预览变更明细，支持智能合并或完全覆盖。
            </div>
          </div>
          <div className="sync-local-actions">
            <input
              type="password"
              className="input"
              style={{ width: 170 }}
              placeholder="加密口令（留空则明文）"
              value={exportPass}
              onChange={(e) => setExportPass(e.target.value)}
            />
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={exporting}
              onClick={() => void handleExportLocal()}
            >
              {exporting ? <Loader2 size={13} className="is-spinning" /> : <Download size={13} />}
              <span>导出备份</span>
            </button>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => fileInputRef.current?.click()}
            >
              <Upload size={13} />
              <span>导入恢复</span>
            </button>
            <input
              ref={fileInputRef}
              type="file"
              accept=".json,application/json"
              style={{ display: "none" }}
              onChange={handlePickLocalFile}
            />
          </div>
        </div>

        {/* WebDAV Cloud Sync */}
        <div className="setting-row vertical">
          <div className="setting-info">
            <div className="setting-title">
              <Cloud size={15} style={{ color: "var(--primary)" }} />
              <span>WebDAV 云端同步（坚果云 / Alist / 群晖 NAS）</span>
              {webdav?.lastSyncAt && (
                <span className="badge badge-neutral mono">
                  上次{webdav.lastSyncAction === "push" ? "推送" : "同步"} {webdav.lastSyncAt}
                </span>
              )}
            </div>
            <div className="setting-desc">
              电脑与 OpenWrt 填写相同 WebDAV 目录与加密口令，即可一键推送或拉取同步全部订阅、规则与链式节点。
            </div>
          </div>

          <div className="webdav-form-grid">
            <div className="field" style={{ gridColumn: "span 2" }}>
              <label className="field-label">WebDAV 目录地址</label>
              <input
                className="input mono"
                placeholder="例如：https://dav.jianguoyun.com/dav/mio-sync"
                value={davUrl}
                onChange={(e) => setDavUrl(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">用户名 / 邮箱</label>
              <input
                className="input"
                placeholder="WebDAV 账号"
                value={davUser}
                onChange={(e) => setDavUser(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">应用密码</label>
              <input
                type="password"
                className="input"
                placeholder="WebDAV 专用密码"
                value={davPass}
                onChange={(e) => setDavPass(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">同步文件名</label>
              <input
                className="input mono"
                placeholder="mio-sync.json"
                value={davFile}
                onChange={(e) => setDavFile(e.target.value)}
              />
            </div>
            <div className="field">
              <label className="field-label">端到端加密口令（强烈推荐）</label>
              <input
                type="password"
                className="input"
                placeholder="留空则明文，多端需填写一致"
                value={davEncryptPass}
                onChange={(e) => setDavEncryptPass(e.target.value)}
              />
            </div>
          </div>

          <div className="setting-dev-actions">
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={davBusy !== null || !davUrl.trim()}
              onClick={() => void handleTestWebDav()}
            >
              {davBusy === "test" ? (
                <Loader2 size={13} className="is-spinning" />
              ) : (
                <PlugZap size={13} />
              )}
              <span>测试连接</span>
            </button>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={davBusy !== null || !davUrl.trim()}
              onClick={() => void handlePushWebDav()}
            >
              {davBusy === "push" ? (
                <Loader2 size={13} className="is-spinning" />
              ) : (
                <CloudUpload size={13} />
              )}
              <span>推送到云端</span>
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              disabled={davBusy !== null || !davUrl.trim()}
              onClick={() => void handlePullWebDav()}
            >
              {davBusy === "pull" ? (
                <Loader2 size={13} className="is-spinning" />
              ) : (
                <CloudDownload size={13} />
              )}
              <span>从云端拉取预览</span>
            </button>
          </div>
        </div>
      </section>

      {/* Import / WebDAV Pull Diff Preview Modal */}
      <Modal
        open={Boolean(inspect && pendingRaw)}
        title={pendingSource === "webdav" ? "确认云端同步内容" : "确认导入本地备份"}
        subtitle={
          inspect
            ? `来源：${inspect.sourcePlatform} · Mio v${inspect.sourceAppVersion} · 导出于 ${inspect.exportedAt}`
            : ""
        }
        onClose={closeImportModal}
        size="medium"
        footer={
          <>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={importing || unlocking}
              onClick={closeImportModal}
            >
              取消
            </button>
            {inspect?.needsPassphrase ? (
              <button
                type="button"
                className="btn btn-primary"
                disabled={unlocking}
                onClick={() => void handleUnlockEncrypted()}
              >
                {unlocking ? (
                  <Loader2 size={14} className="is-spinning" />
                ) : (
                  <Lock size={14} />
                )}
                <span>{unlocking ? "正在解密..." : "解密并预览差异"}</span>
              </button>
            ) : (
              <button
                type="button"
                className="btn btn-primary"
                disabled={importing}
                onClick={() => void handleConfirmImport()}
              >
                {importing ? (
                  <>
                    <Loader2 size={14} className="is-spinning" />
                    <span>正在应用并重载...</span>
                  </>
                ) : (
                  <span>确认{importMode === "merge" ? "合并" : "覆盖"}应用</span>
                )}
              </button>
            )}
          </>
        }
      >
        {inspect && (
          <div className="sync-preview-body">
            {importError && <div className="form-error-banner">{importError}</div>}

            {inspect.needsPassphrase ? (
              <div className="field">
                <label className="field-label">该备份已使用 AES-256 加密，请输入备份口令</label>
                <input
                  type="password"
                  className="input"
                  autoFocus
                  placeholder="输入导出时设置的加密口令..."
                  value={pendingPass}
                  onChange={(e) => setPendingPass(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") void handleUnlockEncrypted();
                  }}
                />
              </div>
            ) : (
              <>
                <div className="sync-mode-bar">
                  <span style={{ fontSize: 12.5, fontWeight: 600 }}>应用方式</span>
                  <SlidingTabs
                    activeKey={importMode}
                    role="tablist"
                    aria-label="导入模式"
                    className="seg-tabs"
                  >
                    <button
                      type="button"
                      role="tab"
                      aria-selected={importMode === "merge"}
                      className={`seg-btn compact ${importMode === "merge" ? "active-blue" : ""}`}
                      onClick={() => setImportMode("merge")}
                    >
                      智能合并（推荐，保留本地独有项）
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={importMode === "overwrite"}
                      className={`seg-btn compact ${importMode === "overwrite" ? "active-blue" : ""}`}
                      onClick={() => setImportMode("overwrite")}
                    >
                      完全覆盖所选项
                    </button>
                  </SlidingTabs>
                </div>

                <div className="sync-diff-list">
                  {(
                    [
                      ["subscriptions", "订阅列表", inspect.subscriptions, inspect.availableScopes.subscriptions],
                      ["manualRules", "我的手动规则", inspect.manualRules, inspect.availableScopes.manualRules],
                      ["proxyGroups", "自定义分组", inspect.proxyGroups, inspect.availableScopes.proxyGroups],
                      ["customNodes", "自建与链式节点", inspect.customNodes, inspect.availableScopes.customNodes],
                      ["devicePolicies", "OpenWrt 设备策略", inspect.devicePolicies, inspect.availableScopes.devicePolicies],
                    ] as const
                  ).map(([key, label, diff, avail]) => (
                    <div key={key} className={`sync-diff-row ${!avail ? "disabled" : ""}`}>
                      <label className="sync-diff-left">
                        <button
                          type="button"
                          role="switch"
                          disabled={!avail}
                          aria-checked={avail && importScopes[key]}
                          className="switch sm"
                          onClick={() =>
                            setImportScopes((p) => ({ ...p, [key]: !p[key] }))
                          }
                        >
                          <span className="switch-thumb" />
                        </button>
                        <span className="sync-diff-name">{label}</span>
                      </label>
                      <div className="sync-diff-badges mono">
                        {!avail ? (
                          <span className="badge badge-neutral">备份未含此项</span>
                        ) : (
                          <>
                            <span className="badge badge-success">+{diff.added} 新增</span>
                            {diff.updated > 0 && (
                              <span className="badge badge-primary">{diff.updated} 更新</span>
                            )}
                            {diff.localOnly > 0 && (
                              <span className="badge badge-neutral">
                                {diff.localOnly} 本地独有
                              </span>
                            )}
                          </>
                        )}
                      </div>
                    </div>
                  ))}

                  <div
                    className={`sync-diff-row ${
                      !inspect.hasGlobalOverride ? "disabled" : ""
                    }`}
                  >
                    <label className="sync-diff-left">
                      <button
                        type="button"
                        role="switch"
                        disabled={!inspect.hasGlobalOverride}
                        aria-checked={
                          Boolean(inspect.hasGlobalOverride) &&
                          Boolean(importScopes.globalOverride ?? true)
                        }
                        className="switch sm"
                        onClick={() =>
                          setImportScopes((p) => ({
                            ...p,
                            globalOverride: !(p.globalOverride ?? true),
                          }))
                        }
                      >
                        <span className="switch-thumb" />
                      </button>
                      <span className="sync-diff-name">YAML 全局覆写</span>
                    </label>
                    <div className="sync-diff-badges mono">
                      {!inspect.hasGlobalOverride ? (
                        <span className="badge badge-neutral">备份未含此项</span>
                      ) : (
                        <>
                          <span
                            className={`badge ${
                              inspect.globalOverrideEnabled
                                ? "badge-success"
                                : "badge-neutral"
                            }`}
                          >
                            {inspect.globalOverrideEnabled ? "已启用" : "已关闭"}
                          </span>
                          <span className="badge badge-primary">
                            {inspect.globalOverrideLines ?? 0} 行
                          </span>
                        </>
                      )}
                    </div>
                  </div>
                </div>

                <div className="field-hint">
                  本机的系统代理、TUN 透明代理、监听端口与访问密码将保持原样，不受导入影响；若内核重载失败将自动回滚。
                </div>
              </>
            )}
          </div>
        )}
      </Modal>
    </div>
  );
}
