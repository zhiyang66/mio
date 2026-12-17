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
  const testable = running && isTestableNode(node.name, node.nodeType);
  const label = node.nodeType === "Direct"
    ? "1 ms"
    : node.delay && node.delay > 0
      ? `${node.delay} ms`
      : node.alive === false ? "超时" : "—";

  return (
    <span
      className={testing ? "badge badge-testing mono" : `${delayBadgeClass(node.delay, node.alive)} mono`}
      title={testable ? (node.cachedAt ? "缓存于 " + new Date(node.cachedAt * 1000).toLocaleString() + " · " : "") + "点击单独测速，不切换节点" : undefined}
      role={testable ? "button" : undefined}
      tabIndex={testable ? 0 : undefined}
      aria-label={testable ? `单独测速 ${node.name}，${testing ? "测速中" : label}` : undefined}
      aria-disabled={testing || undefined}
      onClick={(e) => {
        e.stopPropagation();
        if (testable && !testing) onTest(node.name);
      }}
      onKeyDown={(e) => {
        if (e.key !== "Enter" && e.key !== " ") return;
        e.preventDefault();
        e.stopPropagation();
        if (testable && !testing && !e.repeat) onTest(node.name);
      }}
    >
      {testing ? <Loader2 size={11} className="is-spinning" /> : label}
    </span>
  );
}
