/**
 * Collapses OS child / helper / renderer / webview sub-processes into
 * Task-Manager-style top-level application entries across Linux, macOS, and Windows.
 */

export interface TopLevelAppInfo {
  key: string;
  label: string;
  isSystem: boolean;
}

interface AppFamilyRule {
  key: string;
  label: string;
  procRe: RegExp;
  pathRe?: RegExp;
}

const APP_FAMILIES: AppFamilyRule[] = [
  {
    key: "app:google-chrome",
    label: "Google Chrome",
    procRe: /^(?:google[\s_-]?chrome|chrome)(?:[\s_-]?(?:helper|sandbox|crashpad|broker|gpu|renderer|network|updater).*)?$/i,
    pathRe: /(?:google[\s_-]?chrome|\/chrome\/|\\google\\chrome\\)/i,
  },
  {
    key: "app:chromium",
    label: "Chromium",
    procRe: /^chromium(?:[\s_-]?(?:browser|helper|sandbox|renderer|gpu).*)?$/i,
    pathRe: /(?:chromium\.app|\/chromium\/|\\chromium\\)/i,
  },
  {
    key: "app:msedge",
    label: "Microsoft Edge",
    procRe: /^(?:msedge(?:webview2)?|microsoft[\s_-]?edge)(?:[\s_-]?(?:helper|updater|crashpad).*)?$/i,
    pathRe: /(?:microsoft[\s_-]?edge|edgewebview)/i,
  },
  {
    key: "app:brave",
    label: "Brave Browser",
    procRe: /^brave(?:[\s_-]?(?:browser|helper|crash|updater).*)?$/i,
    pathRe: /(?:brave[\s_-]?browser)/i,
  },
  {
    key: "app:firefox",
    label: "Firefox",
    procRe: /^(?:firefox(?:[\s_-]?(?:bin|esr|nightly|developer))?|plugin-container|rdd|socket\s*process|web\s*content)$/i,
    pathRe: /(?:firefox\.app|\/firefox\/|\\mozilla firefox\\)/i,
  },
  {
    key: "app:safari",
    label: "Safari",
    procRe: /^(?:safari|com\.apple\.webkit\..+)$/i,
    pathRe: /safari\.app/i,
  },
  {
    key: "app:antigravity",
    label: "Antigravity",
    procRe: /^(?:antigravity|language_server(?:_.*)?|cloudcode.*)$/i,
    pathRe: /antigravity/i,
  },
  {
    key: "app:vscode",
    label: "VS Code",
    procRe: /^(?:code(?:[\s_-]?(?:insiders|helper|tunnel|oss))?|visual\s*studio\s*code.*)$/i,
    pathRe: /(?:visual studio code\.app|\/usr\/share\/code\/|\\microsoft vs code\\)/i,
  },
  {
    key: "app:claude",
    label: "Claude",
    procRe: /^claude(?:[\s_-]?(?:helper|renderer|gpu|updater).*)?$/i,
    pathRe: /(?:claude\.app|\/claude\/|\\claude\\)/i,
  },
  {
    key: "app:chatgpt",
    label: "ChatGPT",
    procRe: /^chatgpt(?:[\s_-]?(?:helper|renderer|gpu|updater).*)?$/i,
    pathRe: /chatgpt/i,
  },
  {
    key: "app:cursor",
    label: "Cursor",
    procRe: /^cursor(?:[\s_-]?(?:helper|renderer|gpu|updater).*)?$/i,
    pathRe: /(?:cursor\.app|\/cursor\/|\\cursor\\)/i,
  },
  {
    key: "app:feishu",
    label: "飞书 (Feishu)",
    procRe: /^(?:feishu|lark)(?:[\s_-]?(?:helper|renderer|gpu|browser|updater).*)?$/i,
    pathRe: /(?:feishu|larksuite|bytedance[\\/]+feishu)/i,
  },
  {
    key: "app:wechat",
    label: "微信 (WeChat)",
    procRe: /^(?:wechat|weixin)(?:appex|player|browser|web|helper|updater|ocr|utility)?$/i,
    pathRe: /(?:wechat|weixin)/i,
  },
  {
    key: "app:qq",
    label: "QQ",
    procRe: /^(?:qq(?:nt|helper|browser|protect|updater|external)?|tim)$/i,
    pathRe: /(?:qq\.app|\/linuxqq\/|\\tencent\\qq)/i,
  },
  {
    key: "app:dingtalk",
    label: "钉钉 (DingTalk)",
    procRe: /^dingtalk(?:[\s_-]?(?:helper|updater|web).*)?$/i,
    pathRe: /dingtalk/i,
  },
  {
    key: "app:telegram",
    label: "Telegram",
    procRe: /^(?:telegram(?:[\s_-]?desktop)?|ayugram(?:[\s_-]?desktop)?|kotatogram)$/i,
    pathRe: /(?:telegram\.app|telegram\s*desktop)/i,
  },
  {
    key: "app:discord",
    label: "Discord",
    procRe: /^discord(?:canary|ptb|[\s_-]?(?:helper|updater))?$/i,
    pathRe: /(?:discord\.app|\/discord\/|\\discord\\)/i,
  },
  {
    key: "app:slack",
    label: "Slack",
    procRe: /^slack(?:[\s_-]?(?:helper|updater).*)?$/i,
    pathRe: /slack\.app/i,
  },
  {
    key: "app:spotify",
    label: "Spotify",
    procRe: /^spotify(?:[\s_-]?(?:helper|webhelper|migrator).*)?$/i,
    pathRe: /(?:spotify\.app|\/spotify\/|\\spotify\\)/i,
  },
  {
    key: "app:steam",
    label: "Steam",
    procRe: /^(?:steam(?:webhelper|service|cmd|errorreporter|client)?|gameoverlayui)$/i,
    pathRe: /(?:steam\.app|\/steam\/|\\steam\\)/i,
  },
  {
    key: "app:epic",
    label: "Epic Games",
    procRe: /^(?:epicgameslauncher|epicwebhelper|unrealcefsubprocess)$/i,
    pathRe: /epic\s*games/i,
  },
  {
    key: "app:git",
    label: "Git",
    procRe: /^git(?:-(?:remote-(?:https?|ssh|ftp|ext)|lfs|credential-.*|http-fetch))?$/i,
  },
  {
    key: "app:docker",
    label: "Docker Desktop",
    procRe: /^(?:docker|dockerd|com\.docker\..+|containerd|vpnkit|docker-proxy)$/i,
    pathRe: /docker\.app|docker-desktop/i,
  },
  {
    key: "app:obsidian",
    label: "Obsidian",
    procRe: /^obsidian(?:[\s_-]?(?:helper|renderer|gpu).*)?$/i,
    pathRe: /obsidian/i,
  },
  {
    key: "app:windows-terminal",
    label: "Windows Terminal",
    procRe: /^(?:windowsterminal|wt)$/i,
    pathRe: /microsoft\.windowsterminal/i,
  },
  {
    key: "app:wsl",
    label: "WSL",
    procRe: /^(?:wsl|wslhost)$/i,
  },
  {
    key: "app:notion",
    label: "Notion",
    procRe: /^notion(?:[\s_-]?(?:helper|renderer|gpu).*)?$/i,
    pathRe: /notion/i,
  },
];

const SYSTEM_PROCESS_RE =
  /^(?:mihomo|kaze|kaze-openwrt|mio|tun|systemd-resolved|systemd-timesyncd|avahi-daemon|networkmanager|nm-applet|dhclient|dnsmasq|mdnsresponder|trustd|nsurlsessiond|cloudd|apsd|svchost|system|lsass|services|wininit|spoolsv|searchhost)$/i;

const GENERIC_HELPER_PROC_RE =
  /^(?:helper|renderer|gpu|worker|updater|crashpad|crashpad_handler|crashreporter|webview|webhelper|cefsubprocess|plugin-container|node|electron)$/i;

const HELPER_SUFFIX_RE =
  /(?:[\s_-]+helper(?:\s*\([^)]*\))?|\s*\((?:renderer|gpu|plugin|network|utility|audio|storage|extension)\)|[\s_-]+(?:renderer|gpu|sandbox|webhelper|webview2?|crashpad(?:_handler)?|crashhandler|updater|service|daemon|broker|worker)|webhelper|webview2|appex)$/i;

function stripExtension(name: string): string {
  return name.trim().replace(/\.(?:exe|app|bin)$/i, "").trim();
}

/**
 * Extracts the outermost top-level macOS `.app` name from a path, e.g.:
 * `/Applications/Slack.app/Contents/Frameworks/Slack Helper.app/...` -> `Slack`
 */
function extractOuterMacAppName(processPath: string): string | null {
  const m = processPath.match(/\/([^/]+)\.app(?:\/|$)/);
  if (!m) return null;
  const appName = m[1].trim();
  if (!appName || /helper$/i.test(appName)) return null;
  return appName;
}

/**
 * Extracts top-level app directory name on Linux / Windows when a generic helper binary runs
 * inside an application's installation folder (e.g. `/opt/foo/bin/helper` or `C:\Program Files\Foo\updater.exe`).
 */
function extractParentInstallAppName(processPath: string): string | null {
  const norm = processPath.replace(/\\/g, "/");
  // Linux: /opt/<app>/..., /snap/<app>/..., /usr/share/<app>/...
  const linuxMatch = norm.match(
    /^\/(?:opt|snap|usr\/share)\/([^/]+)\//i
  );
  if (linuxMatch) {
    const seg = linuxMatch[1];
    if (
      seg &&
      !/^(?:bin|lib|local|share|applications|icons|doc|man|common|core\d*|gnome-.*|bytedance|google|microsoft)$/i.test(
        seg
      )
    ) {
      return seg;
    }
    // Two-level vendor directory like /opt/bytedance/feishu/... or /opt/google/chrome/...
    const vendorMatch = norm.match(/^\/(?:opt|usr\/share)\/[^/]+\/([^/]+)\//i);
    if (vendorMatch?.[1] && !/^(?:bin|lib|resources|app)$/i.test(vendorMatch[1])) {
      return vendorMatch[1];
    }
  }
  // Windows: C:/Program Files/<App>/... or .../AppData/Local/Programs/<App>/...
  const winMatch = norm.match(
    /(?:Program Files(?: \(x86\))?|AppData\/Local\/Programs)\/([^/]+)\//i
  );
  if (winMatch?.[1]) {
    const seg = winMatch[1];
    if (!/^(?:Common Files|WindowsApps|Windows Defender|Reference Assemblies)$/i.test(seg)) {
      return seg;
    }
  }
  return null;
}

function prettifyAppLabel(raw: string): string {
  const cleaned = raw.trim();
  if (!cleaned) return "系统进程";
  // Capitalize simple lowercase single-word app folder names like "obsidian" -> "Obsidian"
  if (/^[a-z][a-z0-9_-]{2,}$/.test(cleaned) && !cleaned.includes("_")) {
    return cleaned.charAt(0).toUpperCase() + cleaned.slice(1);
  }
  return cleaned;
}

export function resolveTopLevelApp(
  rawProcess: string,
  processPath = "",
  connType = ""
): TopLevelAppInfo {
  const proc = rawProcess.trim();
  const path = processPath.trim();

  if (!proc) {
    const label = connType === "Tun" ? "系统 / TUN 底层" : connType || "系统进程";
    return { key: `sys:${label}`, label, isSystem: true };
  }

  const base = stripExtension(proc);
  const lowerBase = base.toLowerCase();

  if (SYSTEM_PROCESS_RE.test(base)) {
    return { key: `sys:${lowerBase}`, label: base, isSystem: true };
  }

  // 1. Known multi-process desktop app families (by process name OR executable path)
  for (const fam of APP_FAMILIES) {
    if (fam.procRe.test(base) || (path && fam.pathRe && fam.pathRe.test(path))) {
      return { key: fam.key, label: fam.label, isSystem: false };
    }
  }

  // 2. macOS outermost .app bundle (exact match with Activity Monitor)
  if (path) {
    const macApp = extractOuterMacAppName(path);
    if (macApp) {
      return {
        key: `app:${macApp.toLowerCase()}`,
        label: macApp,
        isSystem: false,
      };
    }
  }

  // 3. Generic helper binary inside an installed app directory on Linux / Windows
  if (path && GENERIC_HELPER_PROC_RE.test(base)) {
    const parentApp = extractParentInstallAppName(path);
    if (parentApp) {
      return {
        key: `app:${parentApp.toLowerCase()}`,
        label: prettifyAppLabel(parentApp),
        isSystem: false,
      };
    }
  }

  // 4. Strip common helper/renderer/webview suffixes so Foo + FooHelper collapse into Foo
  let collapsed = base;
  for (let i = 0; i < 2; i++) {
    const next = collapsed.replace(HELPER_SUFFIX_RE, "").trim();
    if (!next || next === collapsed || next.length < 2) break;
    collapsed = next;
  }

  return {
    key: `app:${collapsed.toLowerCase()}`,
    label: collapsed,
    isSystem: false,
  };
}
