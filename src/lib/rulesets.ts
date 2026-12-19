import type { CustomRule } from "../types";

export const BUILTIN_PROVIDER_LABELS: Record<string, string> = {
  "private-domain": "局域网私有域名",
  "private-ip": "局域网私有 IP",
  "reject-ads": "广告与追踪拦截集",
  "ai-intl": "海外 AI 服务集",
  openai: "ChatGPT / OpenAI",
  anthropic: "Claude / Anthropic",
  "google-gemini": "Google Gemini",
  google: "Google 服务集",
  youtube: "YouTube",
  netflix: "Netflix",
  disney: "Disney+",
  tiktok: "TikTok",
  spotify: "Spotify",
  bilibili: "哔哩哔哩 (Bilibili)",
  "telegram-domain": "Telegram 域名",
  "telegram-ip": "Telegram IP",
  discord: "Discord",
  twitter: "X (Twitter)",
  github: "GitHub 开发集",
  apple: "Apple / iCloud",
  "apple-cn": "Apple 国内 CDN",
  microsoft: "Microsoft / OneDrive",
  "microsoft-cn": "Microsoft 国内 CDN",
  steam: "Steam",
  "steam-cn": "Steam 国内下载",
  gfw: "常见境外站点 (GFW)",
  "geosite-cn": "国内域名集",
  "geoip-cn": "国内 IP 集",
};

export function convertRulesetEntryToRuleDraft(
  rawEntry: string,
  behavior: string,
  rulesetName: string,
  currentAction: string | null | undefined,
  defaultProxyAction: string
): CustomRule {
  const trimmed = rawEntry.trim();
  const isIp = behavior === "ipcidr" || trimmed.includes("/");
  let ruleType: CustomRule["ruleType"];
  let payload: string;
  let noResolve = false;

  if (isIp) {
    ruleType = trimmed.includes(":") ? "IP-CIDR6" : "IP-CIDR";
    payload = trimmed;
    noResolve = true;
  } else if (trimmed.startsWith("+.")) {
    ruleType = "DOMAIN-SUFFIX";
    payload = trimmed.slice(2);
  } else if (trimmed.startsWith(".")) {
    ruleType = "DOMAIN-SUFFIX";
    payload = trimmed.slice(1);
  } else {
    ruleType = "DOMAIN";
    payload = trimmed;
  }

  const suggestedAction =
    currentAction === "DIRECT"
      ? defaultProxyAction || "Proxy 节点选择"
      : "DIRECT";

  return {
    id: "",
    ruleType,
    payload,
    action: suggestedAction,
    enabled: true,
    comment: `从内置规则集 ${rulesetName} 覆写`,
    noResolve,
  };
}

export function findExistingManualRule(
  manualRules: CustomRule[],
  ruleType: CustomRule["ruleType"],
  payload: string
): CustomRule | undefined {
  const normPayload = payload.trim().toLowerCase();
  return manualRules.find(
    (r) =>
      r.ruleType === ruleType && r.payload.trim().toLowerCase() === normPayload
  );
}
