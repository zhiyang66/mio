import { useEffect, useLayoutEffect, useRef, useState, type HTMLAttributes } from "react";
import { createPortal } from "react-dom";
import { CheckCircle2, Copy, Gauge, Globe, Info } from "lucide-react";
import { isPhysicalNode, isTestableNode } from "../lib/proxyNodes";
import type { ProxiesOverview, ProxyNodeItem } from "../types";
import { NodeDetailModal } from "./NodeDetailModal";

type Target = { node: ProxyNodeItem; group: string; selectable: boolean };
type Popup = Target & { x: number; y: number; anchor: HTMLElement };

export function useNodeMenu(
  running: boolean,
  testing: Set<string> | undefined,
  test: (name: string) => void,
  select: (group: string, name: string) => void,
  copy: (text: string, label: string) => unknown,
  probe: ((name: string) => void) | undefined,
  proxies: ProxiesOverview,
) {
  const [popup, setPopup] = useState<Popup>();
  const [detail, setDetail] = useState<Target>();
  const menu = useRef<HTMLDivElement>(null);
  const touch = useRef<{ x: number; y: number; timer: number } | undefined>(undefined);
  const suppress = useRef(0);
  function cancel() {
    window.clearTimeout(touch.current?.timer);
    touch.current = undefined;
  }
  useEffect(() => cancel, []);
  useLayoutEffect(() => {
    const el = menu.current;
    if (!popup || !el) return;
    el.style.left = Math.max(4, Math.min(popup.x, innerWidth - el.offsetWidth - 4)) + "px";
    el.style.top = Math.max(4, Math.min(popup.y, innerHeight - el.offsetHeight - 4)) + "px";
    el.querySelector<HTMLButtonElement>("button:enabled")?.focus({ preventScroll: true });
    const dismiss = (e: Event) => {
      if (!(e.target instanceof Node && el.contains(e.target))) setPopup(undefined);
    };
    window.addEventListener("pointerdown", dismiss, true);
    window.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    window.addEventListener("blur", dismiss);
    return () => {
      window.removeEventListener("pointerdown", dismiss, true);
      window.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
      window.removeEventListener("blur", dismiss);
    };
  }, [popup]);

  function bind(
    node: ProxyNodeItem,
    group: string,
    selectable: boolean,
  ): HTMLAttributes<HTMLButtonElement> {
    const open = (anchor: HTMLElement, x: number, y: number) => {
      cancel();
      setPopup({ node, group, selectable, anchor, x, y });
    };
    return {
      "aria-haspopup": "menu",
      onContextMenu(e) {
        e.preventDefault();
        if (touch.current) suppress.current = Date.now() + 900;
        open(e.currentTarget, e.clientX, e.clientY);
      },
      onKeyDown(e) {
        if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
        e.preventDefault();
        const rect = e.currentTarget.getBoundingClientRect();
        open(e.currentTarget, rect.left, rect.bottom);
      },
      onPointerDown(e) {
        cancel();
        suppress.current = 0;
        if (e.pointerType === "mouse" || !e.isPrimary) return;
        const { clientX: x, clientY: y, currentTarget: anchor } = e;
        touch.current = {
          x,
          y,
          timer: window.setTimeout(() => {
            suppress.current = Date.now() + 900;
            open(anchor, x, y);
          }, 520),
        };
      },
      onPointerMove(e) {
        const t = touch.current;
        if (t && Math.hypot(e.clientX - t.x, e.clientY - t.y) > 10) cancel();
      },
      onPointerUp() {
        if (suppress.current) suppress.current = Date.now() + 800;
        cancel();
      },
      onPointerCancel: cancel,
      onClickCapture(e) {
        if (Date.now() < suppress.current) {
          e.preventDefault();
          e.stopPropagation();
        }
      },
    };
  }
  const group = detail && proxies.groups.find((g) => g.name === detail.group);
  const live = group?.nodes.find((n) => n.name === detail?.node.name);
  const n = popup?.node;
  const actions =
    popup && n
      ? [
          {
            label: "单独测速",
            enabled: running && !testing?.has(n.name) && isTestableNode(n.name, n.nodeType),
            run: () => test(n.name),
          },
          {
            label: "检测出口 / AI 解锁",
            enabled: running && probe && isPhysicalNode(n),
            run: () => probe?.(n.name),
          },
          { label: "节点详情", enabled: true, run: () => setDetail(popup) },
          { label: "复制名称", enabled: true, run: () => copy(n.name, "已复制节点名称") },
          {
            label: "切换至此节点",
            enabled: running && popup.selectable,
            run: () => select(popup.group, n.name),
          },
        ]
      : [];
  const menuIcons = [Gauge, Globe, Info, Copy, CheckCircle2];
  return {
    bind,
    content: (
      <>
        {popup &&
          createPortal(
            <div
              ref={menu}
              role="menu"
              aria-label={popup.node.name}
              className="dropdown-menu-portal"
              style={{
                position: "fixed",
                zIndex: 9999,
                width: "min(204px, 96vw)",
                maxHeight: "95vh",
                overflowY: "auto",
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape" || e.key === "Tab") {
                  setPopup(undefined);
                  popup.anchor.focus({ preventScroll: true });
                } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                  e.preventDefault();
                  const items = Array.from(
                    e.currentTarget.querySelectorAll<HTMLButtonElement>("button:enabled"),
                  );
                  items[
                    (items.indexOf(document.activeElement as HTMLButtonElement) +
                      (e.key === "ArrowDown" ? 1 : -1) +
                      items.length) %
                      items.length
                  ]?.focus();
                }
              }}
            >
              {actions.map((a, index) => {
                const Icon = menuIcons[index];
                return (
                  <button
                    type="button"
                    key={a.label}
                    role="menuitem"
                    className="dropdown-item"
                    disabled={!a.enabled}
                    style={{
                      opacity: a.enabled ? 1 : 0.45,
                      justifyContent: "flex-start",
                      gap: 10,
                      minHeight: 36,
                    }}
                    onClick={() => {
                      setPopup(undefined);
                      popup.anchor.focus({ preventScroll: true });
                      a.run();
                    }}
                  >
                    <Icon size={15} color="var(--text-sub)" />
                    {a.label}
                  </button>
                );
              })}
            </div>,
            document.body,
          )}
        {detail &&
          live &&
          group &&
          createPortal(
            <NodeDetailModal
              key={JSON.stringify([live.name, live.subscriptionId])}
              node={live}
              group={group.name}
              running={running}
              testing={!!testing?.has(live.name)}
              selectable={group.groupType === "Selector" && group.now !== live.name}
              test={() => test(live.name)}
              select={() => select(group.name, live.name)}
              close={() => setDetail(undefined)}
            />,
            document.body,
          )}
      </>
    ),
  };
}
