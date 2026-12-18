import { useEffect, useRef, useState } from "react";
import { AppWindow, MonitorSmartphone } from "lucide-react";
import { api } from "../lib/api";
import type { SystemAppProcess } from "../types";

const pendingIcons = new Map<string, Promise<string | null>>();
const resolvedIcons = new Map<string, string | null>();

function cacheKeyOf(lookupKey: string, exePath?: string) {
  return `${lookupKey}\n${exePath || ""}`;
}

function requestIcon(lookupKey: string, exePath?: string) {
  const id = cacheKeyOf(lookupKey, exePath);
  if (resolvedIcons.has(id)) {
    return Promise.resolve(resolvedIcons.get(id) ?? null);
  }
  let result = pendingIcons.get(id);
  if (!result) {
    if (pendingIcons.size >= 160) {
      pendingIcons.delete(pendingIcons.keys().next().value!);
    }
    result = api
      .getAppIcon(lookupKey)
      .catch(() => null)
      .then((icon) => {
        if (resolvedIcons.size >= 160) {
          resolvedIcons.delete(resolvedIcons.keys().next().value!);
        }
        resolvedIcons.set(id, icon);
        if (!icon) {
          window.setTimeout(() => {
            if (resolvedIcons.get(id) === null) resolvedIcons.delete(id);
            if (pendingIcons.get(id) === result) pendingIcons.delete(id);
          }, 60000);
        }
        return icon;
      });
    pendingIcons.set(id, result);
  }
  return result;
}

export function AppIcon({
  app,
  fallbackKey,
  size = 15,
}: {
  app?: SystemAppProcess;
  fallbackKey?: string;
  size?: number;
}) {
  const lookupKey = app?.key || fallbackKey?.trim() || "";
  const exePath = app?.exePath || "";
  const id = lookupKey ? cacheKeyOf(lookupKey, exePath) : "";
  const anchor = useRef<HTMLSpanElement>(null);
  const [src, setSrc] = useState<string | null>(() =>
    id && resolvedIcons.has(id) ? (resolvedIcons.get(id) ?? null) : null
  );

  useEffect(() => {
    if (!lookupKey) {
      setSrc(null);
      return;
    }
    if (resolvedIcons.has(id)) {
      setSrc(resolvedIcons.get(id) ?? null);
      return;
    }
    if (!anchor.current) return;
    let active = true;
    const load = () => {
      void requestIcon(lookupKey, exePath).then((icon) => {
        if (active) setSrc(icon);
      });
    };
    if (typeof IntersectionObserver === "undefined") {
      load();
      return () => {
        active = false;
      };
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        observer.disconnect();
        load();
      }
    });
    observer.observe(anchor.current);
    return () => {
      active = false;
      observer.disconnect();
    };
  }, [id, lookupKey, exePath]);

  return (
    <span
      ref={anchor}
      style={{
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: size,
        height: size,
        flexShrink: 0,
      }}
    >
      {src ? (
        <img
          alt=""
          width={size}
          height={size}
          src={src}
          style={{
            display: "block",
            width: size,
            height: size,
            objectFit: "contain",
            borderRadius: Math.max(3, Math.round(size * 0.2)),
          }}
          onError={() => {
            if (id) resolvedIcons.set(id, null);
            setSrc(null);
          }}
        />
      ) : (
        <AppWindow size={Math.min(14, size)} style={{ display: "block", flexShrink: 0 }} />
      )}
    </span>
  );
}

function normalizeProcName(raw: string): string {
  return raw.trim().toLowerCase().replace(/\.exe$/i, "");
}

export function RankIdentity({
  name,
  apps,
  devices,
  router,
}: {
  name: string;
  apps: SystemAppProcess[];
  devices?: Record<string, string>;
  router: boolean;
}) {
  if (router) {
    const label = devices?.[name] ? `${devices[name]} (${name})` : name;
    return (
      <span
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 6,
          minWidth: 0,
          maxWidth: "100%",
        }}
      >
        <MonitorSmartphone size={14} style={{ display: "block", flexShrink: 0 }} />
        <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
          {label}
        </span>
      </span>
    );
  }
  const proc = normalizeProcName(name);
  const app = apps.find((a) =>
    [a.key, a.ruleProcessName, a.name, ...a.childNames].some(
      (k) => normalizeProcName(k) === proc
    )
  );
  const label = app?.name || name;
  return (
    <span
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: 6,
        minWidth: 0,
        maxWidth: "100%",
      }}
    >
      <AppIcon app={app} fallbackKey={name} size={15} />
      <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {label}
      </span>
    </span>
  );
}
