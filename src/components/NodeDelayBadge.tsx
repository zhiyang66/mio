import { Loader2 } from "lucide-react";
import { delayBadgeClass, isTestableNode } from "../lib/proxyNodes";
import type { ProxyNodeItem } from "../types";

interface NodeDelayBadgeProps {
  node: ProxyNodeItem;
  testing: boolean;
  running: boolean;
  onTest: (name: string) => void;
}

export function NodeDelayBadge({ node, testing, running, onTest }: NodeDelayBadgeProps) {
  const isDirect = node.nodeType === "Direct" || node.name.toUpperCase() === "DIRECT";
  const testable = running && isTestableNode(node.name, node.nodeType);
  const label = isDirect
    ? "1 ms"
    : node.delay && node.delay > 0
      ? `${node.delay} ms`
      : node.alive === false
        ? "超时"
        : "—";

  const badgeTone = testing
    ? "badge badge-testing"
    : isDirect
      ? "badge badge-success"
      : delayBadgeClass(node.delay, node.alive);

  return (
    <span
      className={`${badgeTone} mono ${testable ? "delay-badge-action" : ""}`}
      title={
        testable
          ? (node.cachedAt
              ? "缓存于 " + new Date(node.cachedAt * 1000).toLocaleString() + " · "
              : "") + "点击单独测速，不切换节点"
          : undefined
      }
      role={testable ? "button" : undefined}
      tabIndex={testable ? 0 : undefined}
      aria-label={
        testable ? `单独测速 ${node.name}，${testing ? "测速中" : label}` : undefined
      }
      aria-disabled={testing || undefined}
      onClick={
        testable
          ? (e) => {
              e.stopPropagation();
              if (!testing) onTest(node.name);
            }
          : undefined
      }
      onKeyDown={
        testable
          ? (e) => {
              if (e.key !== "Enter" && e.key !== " ") return;
              e.preventDefault();
              e.stopPropagation();
              if (!testing && !e.repeat) onTest(node.name);
            }
          : undefined
      }
    >
      {testing ? <Loader2 size={11} className="is-spinning" /> : label}
    </span>
  );
}
