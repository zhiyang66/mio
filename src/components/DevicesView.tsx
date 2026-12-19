import { useMemo, useState } from "react";
import {
  Loader2,
  MonitorSmartphone,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { formatBytes } from "../lib/format";
import type { DevicePolicy, LanDeviceItem } from "../types";
import { buildDeviceActionOptions } from "../lib/devicePolicy";
import { SelectMenu } from "./SelectMenu";

interface DevicesViewProps {
  devices: LanDeviceItem[];
  loading: boolean;
  groupNames: string[];
  searchQuery: string;
  onRefresh: () => void;
  onSavePolicy: (policy: DevicePolicy) => Promise<void>;
  onDeletePolicy: (id: string) => Promise<void>;
  onNotifyError?: (msg: string) => void;
  onOpenAddManual: () => void;
  onOpenEditDevice: (dev: LanDeviceItem) => void;
}

export function DevicesView({
  devices,
  loading,
  groupNames,
  searchQuery,
  onRefresh,
  onSavePolicy,
  onDeletePolicy,
  onNotifyError,
  onOpenAddManual,
  onOpenEditDevice,
}: DevicesViewProps) {
  const [busyIp, setBusyIp] = useState<string | null>(null);

  const actionOptions = useMemo(
    () => buildDeviceActionOptions(groupNames),
    [groupNames]
  );

  const filteredDevices = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return devices;
    return devices.filter(
      (d) =>
        d.ip.toLowerCase().includes(q) ||
        d.remark.toLowerCase().includes(q) ||
        d.hostname.toLowerCase().includes(q) ||
        d.mac.toLowerCase().includes(q) ||
        d.action.toLowerCase().includes(q)
    );
  }, [devices, searchQuery]);

  const onlineCount = useMemo(
    () => devices.filter((d) => d.online).length,
    [devices]
  );
  const activePolicyCount = useMemo(
    () => devices.filter((d) => d.enabled && d.action !== "FOLLOW").length,
    [devices]
  );

  const handleQuickActionChange = async (dev: LanDeviceItem, nextAction: string) => {
    setBusyIp(dev.ip);
    try {
      await onSavePolicy({
        id: dev.policyId || "",
        ip: dev.ip,
        mac: dev.mac,
        name: dev.remark,
        action: nextAction,
        enabled: nextAction !== "FOLLOW",
      });
    } catch (err) {
      onNotifyError?.(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyIp(null);
    }
  };

  return (
    <div className="workspace-inner">
      {/* Header Bar */}
      <section aria-label="局域网设备分流概览" className="card health-header-bar">
        <div className="health-header-left">
          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
            <h1 className="health-page-title">局域网设备分流</h1>
            <div className="health-kpi-pills">
              <span className="badge badge-success mono">在线 {onlineCount} 台</span>
              <span className="badge badge-primary mono">
                已设策略 {activePolicyCount} 台
              </span>
            </div>
          </div>
          <p className="section-sub">
            自动识别 DHCP 与 ARP 局域网设备，一点即生效；设备策略优先级高于所有域名、内置与订阅规则，且保留内网互访。
          </p>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button
            type="button"
            className="btn btn-secondary"
            disabled={loading}
            onClick={onRefresh}
          >
            <RefreshCw size={14} className={loading ? "is-spinning" : ""} />
            <span>刷新设备</span>
          </button>
          <button type="button" className="btn btn-primary" onClick={onOpenAddManual}>
            <Plus size={15} />
            <span>添加 IP / 网段</span>
          </button>
        </div>
      </section>

      {/* Minimal 4-column Device Policy List */}
      <section aria-label="设备策略列表" className="card" style={{ overflow: "hidden" }}>
        {filteredDevices.length === 0 ? (
          <div className="empty-state-box">
            <span className="empty-state-icon">
              <MonitorSmartphone size={22} />
            </span>
            <div style={{ fontWeight: 600, fontSize: 15, color: "var(--text)" }}>
              {devices.length === 0 ? "暂未发现局域网设备" : "没有匹配的局域网设备"}
            </div>
            <div style={{ fontSize: 13 }}>
              {devices.length === 0
                ? "确认路由器 DHCP / ARP 正常，或点击右上角手动添加固定 IP / 网段策略。"
                : "尝试清空搜索词或点击「刷新设备」。"}
            </div>
          </div>
        ) : (
          <div className="table-scroll tall">
            <table className="data-table">
              <thead>
                <tr>
                  <th>设备名称 / 备注</th>
                  <th style={{ width: 170 }}>IP 地址</th>
                  <th style={{ width: 175 }}>状态 / 活跃连接</th>
                  <th style={{ width: 250, textAlign: "right" }}>分流策略</th>
                </tr>
              </thead>
              <tbody>
                {filteredDevices.map((dev) => {
                  const displayName = dev.remark || dev.hostname || "未命名设备";
                  const subText = [
                    dev.remark && dev.hostname && dev.remark !== dev.hostname
                      ? dev.hostname
                      : null,
                    dev.mac ? dev.mac : null,
                    dev.manual ? "手动配置" : null,
                  ]
                    .filter(Boolean)
                    .join(" · ");
                  const hasCustomAction = dev.enabled && dev.action !== "FOLLOW";
                  const effectiveValue = hasCustomAction ? dev.action : "FOLLOW";
                  const options = actionOptions.some((o) => o.value === effectiveValue)
                    ? actionOptions
                    : [
                        ...actionOptions,
                        { value: effectiveValue, label: `强制代理 · ${effectiveValue}` },
                      ];
                  const isBusy = busyIp === dev.ip;

                  return (
                    <tr key={`${dev.ip}-${dev.policyId || ""}`}>
                      <td>
                        <div className="device-name-cell">
                          <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                            <span
                              style={{
                                fontSize: 13.5,
                                fontWeight: 600,
                                color: "var(--text)",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                              title={displayName}
                            >
                              {displayName}
                            </span>
                            <button
                              type="button"
                              className="win-btn"
                              style={{ width: 22, height: 22 }}
                              title="编辑设备备注或策略"
                              aria-label={`编辑 ${displayName}`}
                              onClick={() => onOpenEditDevice(dev)}
                            >
                              <Pencil size={12} />
                            </button>
                          </div>
                          {subText && (
                            <span
                              className="mono"
                              style={{
                                fontSize: 11,
                                color: "var(--text-muted)",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {subText}
                            </span>
                          )}
                        </div>
                      </td>

                      <td>
                        <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
                          <span
                            className={`device-online-dot ${dev.online ? "online" : ""}`}
                            title={dev.online ? "在线" : "离线 / 手动条目"}
                          />
                          <span
                            className="mono"
                            style={{ fontSize: 13, fontWeight: 500, color: "var(--text)" }}
                          >
                            {dev.ip}
                          </span>
                        </div>
                      </td>

                      <td>
                        {dev.activeConnections > 0 ? (
                          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                            <span className="mono" style={{ fontSize: 12.5, color: "var(--text)" }}>
                              {dev.activeConnections} 条活跃连接
                            </span>
                            <span className="mono" style={{ fontSize: 11, color: "var(--text-sub)" }}>
                              流量 {formatBytes(dev.downloadBytes + dev.uploadBytes)}
                            </span>
                          </div>
                        ) : (
                          <span style={{ fontSize: 12, color: "var(--text-muted)" }}>
                            {dev.online ? "在线 · 暂无代理连接" : "当前离线"}
                          </span>
                        )}
                      </td>

                      <td style={{ textAlign: "right" }}>
                        <div
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            justifyContent: "flex-end",
                            gap: 6,
                          }}
                        >
                          {isBusy && (
                            <Loader2
                              size={14}
                              className="is-spinning"
                              style={{ color: "var(--primary)", flexShrink: 0 }}
                            />
                          )}
                          <div style={{ width: 196, textAlign: "left" }}>
                            <SelectMenu
                              compact
                              ariaLabel={`选择 ${displayName} 的分流策略`}
                              value={effectiveValue}
                              options={options}
                              onChange={(val) => void handleQuickActionChange(dev, val)}
                            />
                          </div>
                          {dev.manual && dev.policyId ? (
                            <button
                              type="button"
                              className="win-btn close"
                              title="删除该手动 IP 策略"
                              aria-label={`删除 ${dev.ip}`}
                              disabled={isBusy}
                              onClick={async () => {
                                setBusyIp(dev.ip);
                                try {
                                  await onDeletePolicy(dev.policyId!);
                                } catch (err) {
                                  onNotifyError?.(
                                    err instanceof Error ? err.message : String(err)
                                  );
                                } finally {
                                  setBusyIp(null);
                                }
                              }}
                            >
                              <Trash2 size={13} />
                            </button>
                          ) : devices.some((d) => d.manual && d.policyId) ? (
                            <span
                              style={{ width: 32, height: 32, flexShrink: 0 }}
                              aria-hidden="true"
                            />
                          ) : null}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
