import { useEffect, useRef, useState } from "react";
import { AppWindow, MonitorSmartphone } from "lucide-react";
import { api } from "../lib/api";
import type { SystemAppProcess } from "../types";

const icons = new Map<string, Promise<string | null>>();
function requestIcon(app: SystemAppProcess) {
  const id = app.key + "\n" + app.exePath;
  let result = icons.get(id);
  if (!result) {
    if (icons.size >= 128) icons.delete(icons.keys().next().value!);
    result = api.getAppIcon(app.key).catch(() => null);
    icons.set(id, result);
    const current = result;
    void result.then((icon) => {
      if (!icon)
        window.setTimeout(() => {
          if (icons.get(id) === current) icons.delete(id);
        }, 60000);
    });
  }
  return result;
}

export function AppIcon({ app, size = 14 }: { app?: SystemAppProcess; size?: number }) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  useEffect(() => {
    setSrc(null);
    if (!app || !anchor.current) return;
    let active = true;
    const load = () => {
      void requestIcon(app).then((icon) => {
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
  }, [app?.key, app?.exePath]);
  return (
    <span ref={anchor} style={{ display: "inline-flex", verticalAlign: "middle" }}>
      {src ? (
        <img alt="" width={size} height={size} src={src} onError={() => setSrc(null)} />
      ) : (
        <AppWindow size={Math.min(14, size)} />
      )}
    </span>
  );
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
  if (router)
    return (
      <>
        <MonitorSmartphone size={14} /> {devices?.[name] ? devices[name] + " (" + name + ")" : name}
      </>
    );
  const proc = name.toLowerCase();
  const app = apps.find((a) =>
    [a.key, a.ruleProcessName, a.name, ...a.childNames].some((k) => k.toLowerCase() === proc),
  );
  return (
    <>
      <AppIcon app={app} /> {app?.name || name}
    </>
  );
}
