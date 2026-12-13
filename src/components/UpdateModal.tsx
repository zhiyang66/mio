import {
  ArrowRight,
  CheckCircle2,
  Download,
  ExternalLink,
  FolderOpen,
  Loader2,
  Package,
  RefreshCw,
} from "lucide-react";
import { formatAssetSize, formatPublished } from "../lib/format";
import { Modal } from "./Modal";
import { MarkdownView } from "./MarkdownView";
import type {
  AppUpdateInfo,
  DownloadedUpdateResult,
  RuntimeMode,
} from "../types";

interface UpdateModalProps {
  open: boolean;
  runtimeMode?: RuntimeMode;
  info: AppUpdateInfo | null;
  checkError?: string | null;
  installError?: string | null;
  checking: boolean;
  downloading: boolean;
  installing: boolean;
  downloaded: DownloadedUpdateResult | null;
  onClose: () => void;
  onRecheck: () => void;
  onDownloadAndInstall: (downloadUrl: string, assetName: string) => void;
  onInstallDownloaded: (filePath: string) => void;
  onOpenWrtUpgrade?: (targetVersion: string, downloadUrl?: string | null) => void;
  openWrtUpgradeMessage?: string | null;
  onOpenExternal: (target: string) => void;
  onOpenFolder: (filePath: string) => void;
}

export function UpdateModal({
  open,
  runtimeMode = "desktop",
  info,
  checkError,
  installError,
  checking,
  downloading,
  installing,
  downloaded,
  onClose,
  onRecheck,
  onDownloadAndInstall,
  onInstallDownloaded,
  onOpenWrtUpgrade,
  openWrtUpgradeMessage,
  onOpenExternal,
  onOpenFolder,
}: UpdateModalProps) {
  const pubText = formatPublished(info?.publishedAt);
  const busy = downloading || installing;

  return (
    <Modal
      open={open}
      title={runtimeMode === "openwrt" ? "Mio OpenWrt 版本与更新" : "Mio 客户端版本与更新"}
      icon={<Download size={16} />}
      size="default"
      onClose={installing ? () => {} : onClose}
      leftFooter={
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          {info && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => onOpenExternal(info.htmlUrl)}
            >
              <ExternalLink size={14} />
              <span>GitHub Releases</span>
            </button>
          )}
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={checking || busy}
            onClick={onRecheck}
          >
            <RefreshCw size={13} className={checking ? "is-spinning" : ""} />
            <span>重新检查</span>
          </button>
        </div>
      }
      footer={
        <>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            disabled={installing}
            onClick={onClose}
          >
            关闭
          </button>

          {runtimeMode === "openwrt" ? (
            info?.hasUpdate && (
              <>
                {info.downloadUrl && (
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={busy}
                    onClick={() => onOpenExternal(info.downloadUrl!)}
                  >
                    <Download size={14} />
                    <span>手动下载 .ipk</span>
                  </button>
                )}
                {onOpenWrtUpgrade && (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    disabled={busy}
                    onClick={() =>
                      onOpenWrtUpgrade(info.latestVersion, info.downloadUrl)
                    }
                  >
                    {installing ? (
                      <>
                        <Loader2 size={14} className="is-spinning" />
                        <span>正在校验并升级路由器...</span>
                      </>
                    ) : (
                      <>
                        <Package size={14} />
                        <span>一键在线升级路由器</span>
                      </>
                    )}
                  </button>
                )}
              </>
            )
          ) : downloaded ? (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={busy}
              onClick={() => onInstallDownloaded(downloaded.filePath)}
            >
              {installing ? (
                <>
                  <Loader2 size={14} className="is-spinning" />
                  <span>正在安装更新...</span>
                </>
              ) : (
                <>
                  <Package size={14} />
                  <span>立即安装并重启</span>
                </>
              )}
            </button>
          ) : (
            info?.hasUpdate &&
            info.downloadUrl &&
            info.assetName && (
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={busy}
                onClick={() => onDownloadAndInstall(info.downloadUrl!, info.assetName!)}
              >
                {downloading ? (
                  <>
                    <Loader2 size={14} className="is-spinning" />
                    <span>下载中...</span>
                  </>
                ) : installing ? (
                  <>
                    <Loader2 size={14} className="is-spinning" />
                    <span>正在安装...</span>
                  </>
                ) : (
                  <>
                    <Download size={14} />
                    <span>一键静默更新</span>
                  </>
                )}
              </button>
            )
          )}
        </>
      }
    >
      {checking && !info ? (
        <div
          style={{
            padding: "28px 12px",
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            gap: 10,
            color: "var(--text-sub)",
            fontSize: 13,
          }}
        >
          <Loader2 size={22} className="is-spinning" style={{ color: "var(--primary)" }} />
          <span>正在连接 GitHub Releases 检查最新版本...</span>
        </div>
      ) : checkError && !info ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 12, padding: "8px 0" }}>
          <div className="form-error-banner" role="alert">
            检查更新失败：{checkError}
          </div>
          <div style={{ fontSize: 12.5, color: "var(--text-sub)" }}>
            请确认网络连接或代理可用后点击左下角「重新检查」，也可直接前往 GitHub Releases 手动查看。
          </div>
        </div>
      ) : info ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
          {checkError && (
            <div className="form-error-banner" role="alert">
              重新检查失败：{checkError}
            </div>
          )}
          {installError && (
            <div className="form-error-banner" role="alert">
              自动安装未完成：{installError}
            </div>
          )}
          {openWrtUpgradeMessage && (
            <div
              className="update-banner"
              style={{
                background: "var(--success-bg)",
                color: "var(--success-fg)",
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
              }}
            >
              <CheckCircle2 size={16} style={{ flexShrink: 0 }} />
              <span style={{ fontSize: 12.5, fontWeight: 500 }}>
                {openWrtUpgradeMessage}
              </span>
            </div>
          )}
          <div className="update-banner">
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <span className="badge badge-neutral mono">当前 v{info.currentVersion}</span>
              <ArrowRight size={14} style={{ color: "var(--text-muted)" }} />
              <span
                className={`badge ${info.hasUpdate ? "badge-primary" : "badge-success"} mono`}
              >
                最新 v{info.latestVersion}
              </span>
              {pubText && (
                <span style={{ fontSize: 11, color: "var(--text-muted)", marginLeft: "auto" }}>
                  发布于 {pubText}
                </span>
              )}
            </div>
            <div style={{ fontSize: 14, fontWeight: 600, color: "var(--text)" }}>
              {info.releaseName}
            </div>
            <div style={{ fontSize: 12.5, color: "var(--text-sub)" }}>
              {info.hasUpdate
                ? runtimeMode === "openwrt"
                  ? "发现新版本，支持一键下载校验（SHA256 + 架构冒烟自检 + 失败自动回滚）并重启路由器面板"
                  : "发现新版本，点击「一键静默更新」后将在后台下载、静默覆盖安装并自动重启"
                : info.message}
            </div>
          </div>

          <div>
            <div className="field-label" style={{ marginBottom: 6 }}>
              更新日志
            </div>
            <div className="update-notes-box">
              <MarkdownView
                content={info.releaseNotes || "暂无更新说明"}
                onOpenExternal={onOpenExternal}
              />
            </div>
          </div>

          {info.assetName && info.downloadUrl ? (
            <div className="update-asset-box">
              <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                <Package size={16} style={{ color: "var(--primary)", flexShrink: 0 }} />
                <div style={{ minWidth: 0 }}>
                  <div
                    className="mono"
                    style={{
                      fontSize: 12.5,
                      fontWeight: 600,
                      color: "var(--text)",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                    title={info.assetName}
                  >
                    {info.assetName}
                  </div>
                  <div style={{ fontSize: 11.5, color: "var(--text-sub)" }}>
                    {runtimeMode === "openwrt"
                      ? "已自动匹配当前路由器架构安装包（opkg install 即可覆盖升级）"
                      : "已自动匹配当前系统安装包（下载后自动执行安装）"}
                    {info.assetSize ? ` · ${formatAssetSize(info.assetSize)}` : ""}
                  </div>
                </div>
              </div>
              {downloaded && (
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={installing}
                  onClick={() => onOpenFolder(downloaded.filePath)}
                >
                  <FolderOpen size={14} />
                  <span>打开目录</span>
                </button>
              )}
            </div>
          ) : info.hasUpdate ? (
            <div className="alert-warning-callout" style={{ marginTop: 0 }}>
              当前 Release 暂未匹配到本机架构的直链安装包，请点击左下角「GitHub Releases」前往下载。
            </div>
          ) : null}

          {downloaded && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                padding: "9px 12px",
                borderRadius: "var(--radius-sm)",
                background: "var(--success-bg)",
                color: "var(--success-fg)",
                fontSize: 12,
              }}
            >
              <CheckCircle2 size={15} style={{ flexShrink: 0 }} />
              <span
                className="mono"
                style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
                title={downloaded.filePath}
              >
                {installing
                  ? "正在执行系统覆盖安装（请按提示完成授权）..."
                  : `已下载至：${downloaded.filePath}`}
              </span>
            </div>
          )}
        </div>
      ) : null}
    </Modal>
  );
}
