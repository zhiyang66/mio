import { useCallback, useRef, useState } from "react";
import { api } from "../lib/api";
import { isPhysicalNode, isTestableNode } from "../lib/proxyNodes";
import type { ProxiesOverview, ProxyNodeItem } from "../types";

interface UseDelayTestOptions {
  proxiesRef: React.MutableRefObject<ProxiesOverview>;
  setProxies: React.Dispatch<React.SetStateAction<ProxiesOverview>>;
  notify: (msg: string, error?: boolean) => void;
}

export function useDelayTest({
  proxiesRef,
  setProxies,
  notify,
}: UseDelayTestOptions) {
  const [testingNodes, setTestingNodes] = useState<Set<string>>(() => new Set());
  const [groupTestProgress, setGroupTestProgress] = useState<
    Record<string, { done: number; total: number }>
  >({});
  const [healthTestProgress, setHealthTestProgress] = useState<{
    done: number;
    total: number;
  } | null>(null);

  const testingNodeCountsRef = useRef<Map<string, number>>(new Map());
  const groupTestRunIdRef = useRef<Record<string, number>>({});
  const healthTestRunIdRef = useRef(0);

  const markNodesTesting = useCallback((names: string[], delta: 1 | -1) => {
    const counts = testingNodeCountsRef.current;
    for (const name of names) {
      const next = (counts.get(name) || 0) + delta;
      if (next <= 0) counts.delete(name);
      else counts.set(name, next);
    }
    setTestingNodes(new Set(counts.keys()));
  }, []);

  const patchNodeDelay = useCallback(
    (nodeName: string, delay: number | null) => {
      setProxies((prev) => {
        let anyChanged = false;
        const groups = prev.groups.map((g) => {
          let groupChanged = false;
          const nodes = g.nodes.map((n) => {
            if (n.name !== nodeName) return n;
            groupChanged = true;
            return {
              ...n,
              delay,
              alive: delay !== null && delay > 0,
            };
          });
          if (!groupChanged) return g;
          anyChanged = true;
          return { ...g, nodes };
        });
        let allNodes = prev.allNodes;
        if (prev.allNodes) {
          let allChanged = false;
          const nextAllNodes = prev.allNodes.map((n) => {
            if (n.name !== nodeName) return n;
            allChanged = true;
            return {
              ...n,
              delay,
              alive: delay !== null && delay > 0,
            };
          });
          if (allChanged) {
            allNodes = nextAllNodes;
            anyChanged = true;
          }
        }
        return anyChanged ? { ...prev, groups, allNodes } : prev;
      });
    },
    [setProxies]
  );

  const cancelAllTests = useCallback(() => {
    healthTestRunIdRef.current += 1;
    for (const key of Object.keys(groupTestRunIdRef.current)) {
      groupTestRunIdRef.current[key] += 1;
    }
    testingNodeCountsRef.current.clear();
    setTestingNodes(new Set());
    setHealthTestProgress(null);
    setGroupTestProgress({});
  }, []);

  const runStreamingDelayTest = useCallback(
    async (groupName: string, targetNames?: string[]) => {
      const group = proxiesRef.current.groups.find((g) => g.name === groupName);
      if (!group) return;

      const allowSet = targetNames ? new Set(targetNames) : null;
      const seen = new Set<string>();
      const queue: string[] = [];
      for (const n of group.nodes) {
        if (allowSet && !allowSet.has(n.name)) continue;
        if (!isTestableNode(n.name, n.nodeType)) continue;
        if (seen.has(n.name)) continue;
        seen.add(n.name);
        queue.push(n.name);
      }

      if (queue.length === 0) {
        notify("当前筛选条件下没有可测速节点");
        return;
      }

      const runId = (groupTestRunIdRef.current[groupName] || 0) + 1;
      groupTestRunIdRef.current[groupName] = runId;

      markNodesTesting(queue, 1);
      setGroupTestProgress((prev) => ({
        ...prev,
        [groupName]: { done: 0, total: queue.length },
      }));

      let cursor = 0;
      let done = 0;
      let okCount = 0;
      const pendingSet = new Set(queue);
      const concurrency = Math.min(10, queue.length);

      const worker = async () => {
        while (cursor < queue.length) {
          if (groupTestRunIdRef.current[groupName] !== runId) break;
          const nodeName = queue[cursor++];
          let delay: number | null = null;
          try {
            delay = await api.testProxyDelay(nodeName);
          } catch {
            delay = null;
          }
          pendingSet.delete(nodeName);
          markNodesTesting([nodeName], -1);
          patchNodeDelay(nodeName, delay);
          if (delay && delay > 0) okCount += 1;
          done += 1;
          if (groupTestRunIdRef.current[groupName] === runId) {
            setGroupTestProgress((prev) => ({
              ...prev,
              [groupName]: { done, total: queue.length },
            }));
          }
        }
      };

      try {
        await Promise.all(Array.from({ length: concurrency }, () => worker()));
      } finally {
        if (pendingSet.size > 0) {
          markNodesTesting(Array.from(pendingSet), -1);
        }
        if (groupTestRunIdRef.current[groupName] === runId) {
          setGroupTestProgress((prev) => {
            const copy = { ...prev };
            delete copy[groupName];
            return copy;
          });
        }
      }

      if (groupTestRunIdRef.current[groupName] === runId) {
        if (testingNodeCountsRef.current.size === 0) {
          try {
            const fresh = await api.getProxies();
            if (testingNodeCountsRef.current.size === 0) {
              setProxies(fresh);
            }
          } catch {
            // Keep already-streamed per-node latencies
          }
        }
        notify(`${groupName} 测速完成（${okCount}/${queue.length} 可用）`);
      }
    },
    [proxiesRef, markNodesTesting, patchNodeDelay, setProxies, notify]
  );

  const handleTestGroup = useCallback(
    async (group: string, targetNames?: string[]) => {
      try {
        await runStreamingDelayTest(group, targetNames);
      } catch (err) {
        notify(String(err), true);
      }
    },
    [runStreamingDelayTest, notify]
  );

  const handleTestSingle = useCallback(
    async (name: string) => {
      let matchedType = "";
      for (const g of proxiesRef.current.groups) {
        const found = g.nodes.find((n) => n.name === name);
        if (found) {
          matchedType = found.nodeType;
          break;
        }
      }
      if (!matchedType && proxiesRef.current.allNodes) {
        const found = proxiesRef.current.allNodes.find((n) => n.name === name);
        if (found) matchedType = found.nodeType;
      }
      if (!isTestableNode(name, matchedType)) {
        notify(`${name} 为内置本地策略，无需测速`);
        return;
      }
      markNodesTesting([name], 1);
      try {
        const delay = await api.testProxyDelay(name);
        patchNodeDelay(name, delay);
        notify(delay ? `${name}: ${delay} ms` : `${name}: 超时`, !delay);
      } catch (err) {
        patchNodeDelay(name, null);
        notify(String(err), true);
      } finally {
        markNodesTesting([name], -1);
      }
    },
    [proxiesRef, markNodesTesting, patchNodeDelay, notify]
  );

  const handleTestAllHealth = useCallback(
    async (targetNames?: string[]) => {
      const allowSet =
        targetNames && targetNames.length > 0 ? new Set(targetNames) : null;
      const seen = new Set<string>();
      const queue: string[] = [];
      const enqueuePhysical = (n: ProxyNodeItem) => {
        if (allowSet && !allowSet.has(n.name)) return;
        if (!isPhysicalNode(n)) return;
        if (seen.has(n.name)) return;
        seen.add(n.name);
        queue.push(n.name);
      };
      for (const g of proxiesRef.current.groups) {
        for (const n of g.nodes) enqueuePhysical(n);
      }
      for (const n of proxiesRef.current.allNodes ?? []) {
        enqueuePhysical(n);
      }
      if (queue.length === 0) {
        notify("当前条件下没有可检测的物理节点");
        return;
      }

      const runId = ++healthTestRunIdRef.current;
      markNodesTesting(queue, 1);
      setHealthTestProgress({ done: 0, total: queue.length });

      let cursor = 0;
      let done = 0;
      let okCount = 0;
      const pendingSet = new Set(queue);
      const concurrency = Math.min(12, queue.length);

      const worker = async () => {
        while (cursor < queue.length) {
          if (healthTestRunIdRef.current !== runId) break;
          const nodeName = queue[cursor++];
          let delay: number | null = null;
          try {
            delay = await api.testProxyDelay(nodeName);
          } catch {
            delay = null;
          }
          pendingSet.delete(nodeName);
          markNodesTesting([nodeName], -1);
          patchNodeDelay(nodeName, delay);
          if (delay && delay > 0) okCount += 1;
          done += 1;
          if (healthTestRunIdRef.current === runId) {
            setHealthTestProgress({ done, total: queue.length });
          }
        }
      };

      try {
        await Promise.all(Array.from({ length: concurrency }, () => worker()));
      } finally {
        if (pendingSet.size > 0) {
          markNodesTesting(Array.from(pendingSet), -1);
        }
        if (healthTestRunIdRef.current === runId) {
          setHealthTestProgress(null);
        }
      }

      if (healthTestRunIdRef.current === runId) {
        if (testingNodeCountsRef.current.size === 0) {
          api
            .getProxies()
            .then((fresh) => {
              if (testingNodeCountsRef.current.size === 0) setProxies(fresh);
            })
            .catch(() => {});
        }
        notify(`节点健康检测完成（${okCount}/${queue.length} 可用）`);
      }
    },
    [proxiesRef, markNodesTesting, patchNodeDelay, setProxies, notify]
  );

  return {
    testingNodes,
    groupTestProgress,
    healthTestProgress,
    handleTestGroup,
    handleTestSingle,
    handleTestAllHealth,
    cancelAllTests,
  };
}
