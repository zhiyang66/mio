import type { ProxiesOverview, SubscriptionChange } from "../types";
import { isPhysicalNode } from "../lib/proxyNodes";

export function subscriptionCounts(
  id: string,
  proxies: ProxiesOverview,
  running: boolean,
  single: boolean,
  testing: Set<string>,
  change?: SubscriptionChange,
) {
  let ok = 0,
    pending = 0,
    timeout = 0;
  const seen = new Set<string>();
  if (running)
    for (const n of proxies.allNodes ?? []) {
      if (
        !isPhysicalNode(n) ||
        seen.has(n.name) ||
        !(n.subscriptionId === id || (single && !n.subscriptionId))
      )
        continue;
      seen.add(n.name);
      if (testing.has(n.name) || n.cachedAt) pending++;
      else if (n.delay && n.delay > 0) ok++;
      else if (!n.alive) timeout++;
      else pending++;
    }
  const total = Math.max(seen.size, change?.total || proxies.providers[id] || 0);
  return { ok, pending, timeout, total, unloaded: total - seen.size };
}

export function SubscriptionSummary({
  id,
  proxies,
  change,
  running,
  single,
  testing,
}: {
  id: string;
  proxies: ProxiesOverview;
  change?: SubscriptionChange;
  running: boolean;
  single: boolean;
  testing: Set<string>;
}) {
  const counts = subscriptionCounts(id, proxies, running, single, testing, change);
  return (
    <div className="kpi-sub" style={{ whiteSpace: "normal", overflowWrap: "anywhere" }}>
      {change && (
        <div>
          新增 {change.added} · 删除 {change.removed} · 变更 {change.changed}
        </div>
      )}
      可用 {counts.ok}/{counts.total || "—"} · 待测 {counts.pending} · 超时 {counts.timeout} · 未加载{" "}
      {counts.total ? counts.unloaded : "—"}
    </div>
  );
}
