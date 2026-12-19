export function buildDeviceActionOptions(groupNames: string[]) {
  const seen = new Set<string>();
  const proxyOpts = groupNames
    .filter((n) => {
      if (
        !n ||
        n === "GLOBAL" ||
        n === "DIRECT" ||
        n === "REJECT" ||
        n === "广告拦截"
      ) {
        return false;
      }
      if (seen.has(n)) return false;
      seen.add(n);
      return true;
    })
    .map((n) => ({
      value: n,
      label: n === "Final 兜底" ? `走兜底策略 · ${n}` : `强制代理 · ${n}`,
    }));

  return [
    { value: "FOLLOW", label: "跟随规则（默认）" },
    { value: "DIRECT", label: "强制直连 (DIRECT)" },
    ...proxyOpts,
    { value: "REJECT", label: "禁止联网 (REJECT)" },
  ];
}
