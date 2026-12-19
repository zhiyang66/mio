import { useEffect, useMemo, useRef, useState } from "react";
import { MonitorSmartphone, Trash2 } from "lucide-react";
import { Modal } from "./Modal";
import { SelectMenu } from "./SelectMenu";
import { buildDeviceActionOptions } from "../lib/devicePolicy";
import type { DevicePolicy } from "../types";

export { buildDeviceActionOptions };

interface DevicePolicyModalProps {
  open: boolean;
  initial: DevicePolicy | null;
  ipReadOnly?: boolean;
  hostnameHint?: string;
  groupNames: string[];
  onClose: () => void;
  onSave: (policy: DevicePolicy) => Promise<void>;
  onDelete?: (policy: DevicePolicy) => Promise<void>;
}

const EMPTY_POLICY: DevicePolicy = {
  id: "",
  ip: "",
  mac: "",
  name: "",
  action: "DIRECT",
  enabled: true,
};

export function DevicePolicyModal({
  open,
  initial,
  ipReadOnly = false,
  hostnameHint,
  groupNames,
  onClose,
  onSave,
  onDelete,
}: DevicePolicyModalProps) {
  const [draft, setDraft] = useState<DevicePolicy>(() =>
    initial
      ? {
          ...initial,
          action: initial.action || "FOLLOW",
        }
      : {
          ...EMPTY_POLICY,
          action: groupNames[0] || "DIRECT",
        }
  );
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const groupNamesRef = useRef(groupNames);
  groupNamesRef.current = groupNames;

  const actionOptions = useMemo(
    () => buildDeviceActionOptions(groupNames),
    [groupNames]
  );

  useEffect(() => {
    if (open) {
      setDraft(
        initial
          ? {
              ...initial,
              action: initial.action || "FOLLOW",
            }
          : {
              ...EMPTY_POLICY,
              action: groupNamesRef.current[0] || "DIRECT",
            }
      );
      setError(null);
    }
  }, [open, initial]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!draft.ip.trim()) return;
    setSaving(true);
    setError(null);
    try {
      await onSave({
        ...draft,
        ip: draft.ip.trim(),
        name: draft.name.trim(),
        mac: draft.mac.trim(),
        enabled: draft.action !== "FOLLOW",
      });
      onClose();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      open={open}
      title={initial?.id ? "编辑局域网设备策略" : "设置局域网设备分流策略"}
      subtitle="设备策略优先级高于所有域名/内置/订阅规则，且保留局域网内网互访"
      icon={<MonitorSmartphone size={16} />}
      onClose={onClose}
      leftFooter={
        initial?.id && onDelete ? (
          <button
            type="button"
            className="btn btn-text-danger btn-sm"
            disabled={saving}
            onClick={async () => {
              setSaving(true);
              try {
                await onDelete(initial);
                onClose();
              } catch (err) {
                setError(String(err));
              } finally {
                setSaving(false);
              }
            }}
          >
            <Trash2 size={14} />
            <span>删除策略</span>
          </button>
        ) : undefined
      }
      footer={
        <>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onClose}>
            取消
          </button>
          <button
            type="submit"
            form="mio-device-policy-form"
            className="btn btn-primary btn-sm"
            disabled={saving || !draft.ip.trim()}
          >
            {saving ? "保存中..." : "保存并生效"}
          </button>
        </>
      }
    >
      <form
        id="mio-device-policy-form"
        onSubmit={handleSubmit}
        style={{ display: "flex", flexDirection: "column", gap: 12 }}
      >
        {error && (
          <div className="form-error-banner" role="alert">
            {error}
          </div>
        )}

        <div className="form-grid-2">
          <div className="field">
            <label className="field-label">设备 IP / 网段</label>
            <input
              type="text"
              className="input mono"
              placeholder="如 192.168.1.50 或 192.168.1.128/25"
              value={draft.ip}
              disabled={ipReadOnly}
              onChange={(e) => setDraft({ ...draft, ip: e.target.value })}
              autoFocus={!ipReadOnly}
              required
            />
          </div>

          <div className="field">
            <label className="field-label">设备备注名称</label>
            <input
              type="text"
              className="input"
              placeholder={hostnameHint ? `例如：客厅电视（原名 ${hostnameHint}）` : "例如：客厅电视 / 群晖 NAS"}
              value={draft.name}
              onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              autoFocus={ipReadOnly}
            />
          </div>
        </div>

        <div className="field">
          <label className="field-label">分流策略</label>
          <SelectMenu
            ariaLabel="选择设备分流策略"
            value={draft.action || "FOLLOW"}
            options={actionOptions}
            onChange={(val) => setDraft({ ...draft, action: val, enabled: val !== "FOLLOW" })}
          />
          <span style={{ fontSize: 11.5, color: "var(--text-sub)", marginTop: 2 }}>
            选「强制直连」适合 NAS / 下载机 / 智能家居；选「强制代理」适合电视 / Apple TV / 游戏机。
          </span>
        </div>
      </form>
    </Modal>
  );
}
