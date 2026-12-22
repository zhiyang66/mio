export type ProxyMode = "rule" | "global" | "direct";
export type ThemeMode =
  | "light"
  | "dark"
  | "mist"
  | "sakura"
  | "aurora"
  | "midnight";
export type RuntimeMode = "desktop" | "openwrt" | "preview";
export type NavTab =
  | "home"
  | "proxies"
  | "subscriptions"
  | "connections"
  | "devices"
  | "rules"
  | "logs"
  | "settings";

export interface RuntimeInfo {
  runtime: RuntimeMode;
  version: string;
  arch: string;
  authRequired: boolean;
  authenticated: boolean;
  hasCore: boolean;
  tunReady: boolean;
}

export interface AppSettings {
  mixedPort: number;
  controllerPort: number;
  controllerSecret: string;
  mode: ProxyMode;
  allowLan: boolean;
  ipv6: boolean;
  enableTun: boolean;
  systemProxy: boolean;
  autoStartCore: boolean;
  launchAtLogin?: boolean;
  autoCloseConnections?: boolean;
  testUrl: string;
  urlTestInterval?: number;
  avoidHighRateInAuto?: boolean;
  resolveCnIpForDirect?: boolean;
  extraExcludeKeywords?: string[];
  keepNodeKeywords?: string[];
  theme: ThemeMode;
  bypassDomains: string[];
  useClientRules: boolean;
  activeSingleSubId?: string | null;
  logLevel: "info" | "warning" | "error" | "debug";
  tunStack: "mixed" | "system" | "gvisor";
  tunStrictRoute?: boolean;
  dnsFakeIp: boolean;
  enableSniffer?: boolean;
  tcpConcurrent?: boolean;
  unifiedDelay?: boolean;
  fakeIpFilterExtra?: string[];
  singleSubGroupOrders?: Record<string, string[]>;
  autoCheckUpdate?: boolean;
  updateCheckIntervalMins?: number;
  localApiEnabled?: boolean;
  localApiPort?: number;
  localApiToken?: string;
  localApiAllowLan?: boolean;
}

export interface Subscription {
  id: string;
  name: string;
  kind: "http" | "file";
  url: string;
  role: "primary" | "backup";
  enabled: boolean;
  interval: number;
  prefix: string;
  updatedAt?: string | null;
  trafficInfo?: SubscriptionTrafficInfo | null;
  updateProxy?: string | null;
}

export interface CustomProxyGroup {
  id: string;
  name: string;
  groupType: "select" | "url-test" | "fallback" | "load-balance";
  testUrl: string;
  interval: number;
  subscriptionIds: string[];
  selectedNodes?: string[];
  filter: string;
  comment: string;
}

export interface CustomRule {
  id: string;
  ruleType:
    | "RULE-SET"
    | "DOMAIN-SUFFIX"
    | "DOMAIN-KEYWORD"
    | "DOMAIN"
    | "GEOSITE"
    | "GEOIP"
    | "IP-CIDR"
    | "IP-CIDR6"
    | "PROCESS-NAME";
  payload: string;
  action: string;
  enabled: boolean;
  comment: string;
  noResolve: boolean;
}

export interface DevicePolicy {
  id: string;
  ip: string;
  mac: string;
  name: string;
  action: string; // "FOLLOW" | "DIRECT" | "REJECT" | "<group name>"
  enabled: boolean;
}

export interface LanDeviceItem {
  ip: string;
  mac: string;
  hostname: string;
  remark: string;
  online: boolean;
  activeConnections: number;
  downloadBytes: number;
  uploadBytes: number;
  policyId?: string | null;
  action: string; // "FOLLOW" | "DIRECT" | "REJECT" | "<group name>"
  enabled: boolean;
  manual: boolean;
}

export interface CustomNode {
  id: string;
  name: string;
  source: "uri" | "existing";
  uri: string;
  protocol: string;
  server: string;
  port: number;
  sourceSubscriptionId?: string | null;
  sourceNodeName?: string | null;
  dialerProxy?: string | null;
  targetGroups: string[];
  enabled: boolean;
  comment: string;
}

export interface WebDavSyncConfig {
  url: string;
  username: string;
  password: string;
  fileName: string;
  lastSyncAt?: string | null;
  lastSyncAction?: string | null;
  lastSyncDevice?: string | null;
}

export interface GlobalOverrideConfig {
  enabled: boolean;
  yaml: string;
}

export interface GlobalOverrideValidationResult {
  valid: boolean;
  coreChecked: boolean;
  message: string;
  warnings: string[];
  appliedKeys: string[];
  errorDetail?: string | null;
}

export interface SaveGlobalOverrideResponse {
  validation: GlobalOverrideValidationResult;
  state: AppStateSnapshot;
}

export interface LocalApiStatus {
  enabled: boolean;
  running: boolean;
  bindAddr: string;
  port: number;
  allowLan: boolean;
  lastError?: string | null;
}

export interface SubscriptionChange {
  added: number;
  removed: number;
  changed: number;
  total: number;
  revision: string;
}

export interface AppConfig {
  subscriptionChanges?: Record<string, SubscriptionChange>;
  settings: AppSettings;
  subscriptions: Subscription[];
  proxyGroups: CustomProxyGroup[];
  rules: CustomRule[];
  devicePolicies?: DevicePolicy[];
  customNodes?: CustomNode[];
  webdav?: WebDavSyncConfig;
  globalOverride?: GlobalOverrideConfig;
}

export interface TunPermissionInfo {
  ready: boolean;
  platform: string;
  message: string;
  hintCommand?: string | null;
}

export interface PortConflictInfo {
  expectedPort: number;
  actualPort: number;
  ownerPid?: number | null;
  ownerName?: string | null;
  message: string;
}

export interface EnvironmentCheckItem {
  id: string;
  severity: "warn" | "info" | "ok" | string;
  title: string;
  detail: string;
  fixCommand?: string | null;
}

export interface CoreStatus {
  running: boolean;
  version?: string | null;
  appVersion?: string;
  binaryPath?: string | null;
  configPath: string;
  dataDir: string;
  pid?: number | null;
  startedAt?: number | null;
  lastError?: string | null;
  portConflict?: PortConflictInfo | null;
  tunPermission: TunPermissionInfo;
}

export interface AppStateSnapshot {
  config: AppConfig;
  core: CoreStatus;
}

export interface LogEntry {
  time: string;
  level: string;
  message: string;
}

export interface RouterDiagnosticsLog {
  systemLogs: LogEntry[];
  memTotalKb: number;
  memAvailableKb: number;
  swapTotalKb: number;
  swapFreeKb: number;
  tunIfaceUp: boolean;
  fw4RulesInstalled: boolean;
  dnsPort: number;
  conflicts: string[];
  conflictHint?: string | null;
}

export interface ProxyNodeItem {
  cachedAt?: number;
  name: string;
  nodeType: string;
  delay?: number | null;
  alive: boolean;
  subscriptionId?: string | null;
  subscriptionName?: string | null;
  resolvedNode?: string | null;
}

export interface ProxyGroupItem {
  name: string;
  groupType: string;
  now?: string | null;
  resolvedNow?: string | null;
  nodes: ProxyNodeItem[];
}

export interface SubscriptionTrafficInfo {
  upload: number;
  download: number;
  total: number;
  expire: number;
  remainingBytes?: number | null;
  source?: string | null;
}

export interface FilteredNodeItem {
  name: string;
  provider: string;
  reason: string;
}

export interface ProxiesOverview {
  groups: ProxyGroupItem[];
  totalNodes: number;
  providers: Record<string, number>;
  subscriptionInfos?: Record<string, SubscriptionTrafficInfo>;
  allNodes?: ProxyNodeItem[];
  filteredNodes?: FilteredNodeItem[];
}

export interface DnsLeakServer {
  ip: string;
  country?: string | null;
  isp?: string | null;
}

export interface LeakTestResult {
  testedAt: number;
  proxyExitIp?: string | null;
  proxyExitCountry?: string | null;
  directExitIp?: string | null;
  directExitCountry?: string | null;
  dnsServers: DnsLeakServer[];
  dnsLeak?: boolean | null;
  dnsNote?: string | null;
  ipv6AddressDirect?: string | null;
  ipv6AddressProxy?: string | null;
  ipv6Leak?: boolean | null;
  webrtcMappedIp?: string | null;
  webrtcLeak?: boolean | null;
  webrtcNote?: string | null;
  riskLevel: "safe" | "warn" | "unknown" | string;
  summary: string;
}

export interface TrafficSnapshot {
  up: number;
  down: number;
}

export interface ConnectionItem {
  id: string;
  host: string;
  dstPort: string;
  sourceIp?: string;
  network: string;
  connType: string;
  process: string;
  processPath?: string;
  rule: string;
  rulePayload: string;
  chains: string[];
  upload: number;
  download: number;
  start: string;
  closedAt?: number;
}

export interface ConnectionsSnapshot {
  downloadTotal: number;
  uploadTotal: number;
  memory: number;
  connections: ConnectionItem[];
  closedConnections?: ConnectionItem[];
}

export interface SubscriptionYamlPayload {
  subscription: Subscription;
  filePath: string;
  content: string;
  sizeBytes: number;
}

export interface InspectedSubscriptionGroup {
  name: string;
  groupType: string;
  count: number;
}

export interface InspectedSubscriptionRule {
  ruleType: string;
  payload: string;
  target: string;
}

export interface SubscriptionInspection {
  groups: InspectedSubscriptionGroup[];
  rules: InspectedSubscriptionRule[];
  totalRules: number;
}

export interface RuleProviderItem {
  name: string;
  behavior: string;
  ruleCount: number;
  updatedAt?: string | null;
  vehicleType: string;
}

export interface AppUpdateInfo {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseName: string;
  releaseNotes: string;
  publishedAt?: string | null;
  htmlUrl: string;
  assetName?: string | null;
  assetSize?: number | null;
  downloadUrl?: string | null;
  repoUrl: string;
  message: string;
  switchedNode?: string | null;
}

export interface CoreUpdateInfo {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  publishedAt?: string | null;
  htmlUrl: string;
  assetName?: string | null;
  assetSize?: number | null;
  downloadUrl?: string | null;
  target: string;
  message: string;
  switchedNode?: string | null;
}

export interface DownloadedUpdateResult {
  filePath: string;
  sizeBytes: number;
}

export interface CoreUpgradeResult {
  snapshot: AppStateSnapshot;
  newVersion: string;
  tunNeedsRegrant: boolean;
}

export interface SystemAppProcess {
  key: string;
  name: string;
  ruleProcessName: string;
  exePath: string;
  pids?: number[];
  processCount: number;
  memoryBytes: number;
  childNames: string[];
}

export interface RuleSetEntriesPage {
  name: string;
  behavior: "domain" | "ipcidr" | string;
  totalCount: number;
  matchedCount: number;
  offset: number;
  limit: number;
  entries: string[];
  source: "runtime" | "embedded" | string;
  updatedAt?: string | null;
}

export interface RuleSetGlobalMatch {
  name: string;
  behavior: "domain" | "ipcidr" | string;
  totalCount: number;
  matchedCount: number;
  sampleEntries: string[];
  action?: string | null;
  enabled: boolean;
}

export interface ParsedNodePreview {
  ok: boolean;
  rawLine: string;
  name: string;
  protocol: string;
  server: string;
  port: number;
  normalizedUri: string;
  summary: string;
  error?: string | null;
}

export interface RouteTestRequest {
  target: string;
  processName?: string | null;
  sourceIp?: string | null;
}

export interface RouteTestResult {
  normalizedTarget: string;
  targetKind: "domain" | "ipv4" | "ipv6" | string;
  proxyMode: string;
  matchedStage: string;
  matchedStageLabel: string;
  matchedRuleType: string;
  matchedPayload: string;
  matchedRuleset?: string | null;
  matchedEntry?: string | null;
  matchedComment?: string | null;
  action: string;
  resolvedChain: string[];
  finalNode?: string | null;
  finalDelay?: number | null;
  dialerProxy?: string | null;
  notes: string[];
}

export interface NodeProbeServiceResult {
  id: string;
  name: string;
  status: "ok" | "partial" | "blocked" | "error" | string;
  detail: string;
  latencyMs?: number | null;
}

export interface NodeDetails {
  history: { at: number | null; ms: number }[];
  bytes: number | null;
}

export interface OutboundResult {
  node: string;
  direct: boolean;
  ip: string;
  country?: string;
  region?: string;
  city?: string;
  isp?: string;
  asn?: string;
  samples: number[];
  checkedAt: string;
}

export interface NodeExitProbeResult {
  nodeName: string;
  dialerProxy?: string | null;
  exitIp?: string | null;
  country?: string | null;
  countryCode?: string | null;
  region?: string | null;
  city?: string | null;
  asn?: string | null;
  isp?: string | null;
  ipType?: "residential" | "datacenter" | "unknown" | string | null;
  latencyMs?: number | null;
  services: NodeProbeServiceResult[];
  checkedAt: string;
}

export interface BackupScopes {
  subscriptions: boolean;
  manualRules: boolean;
  proxyGroups: boolean;
  customNodes: boolean;
  devicePolicies: boolean;
  includeLocalYaml: boolean;
  globalOverride?: boolean;
}

export interface BackupScopeDiff {
  incoming: number;
  added: number;
  updated: number;
  localOnly: number;
}

export interface BackupInspectResult {
  format: string;
  encrypted: boolean;
  needsPassphrase: boolean;
  exportedAt: string;
  sourcePlatform: string;
  sourceAppVersion: string;
  availableScopes: BackupScopes;
  subscriptions: BackupScopeDiff;
  manualRules: BackupScopeDiff;
  proxyGroups: BackupScopeDiff;
  customNodes: BackupScopeDiff;
  devicePolicies: BackupScopeDiff;
  localYamlCount: number;
  hasGlobalOverride?: boolean;
  globalOverrideEnabled?: boolean;
  globalOverrideLines?: number;
}

export interface BackupExportResult {
  fileName: string;
  content: string;
  encrypted: boolean;
  sizeBytes: number;
}

export interface WebDavTestResult {
  ok: boolean;
  message: string;
  remoteExists: boolean;
  targetUrl: string;
}

export interface WebDavSyncResult {
  ok: boolean;
  message: string;
  syncedAt: string;
  inspect?: BackupInspectResult | null;
  rawContent?: string | null;
}

export interface OpenWrtUpgradeResult {
  ok: boolean;
  targetVersion: string;
  arch: string;
  sha256Verified: boolean;
  message: string;
}

export interface TrafficRankItem {
  name: string;
  upload: number;
  download: number;
  connections: number;
}

export interface DailyTrafficBucket {
  date: string;
  upload: number;
  download: number;
  connections: number;
}

export interface TrafficStatsSnapshot {
  days: number;
  totalUpload: number;
  totalDownload: number;
  totalConnections: number;
  todayUpload: number;
  todayDownload: number;
  daily: DailyTrafficBucket[];
  hourly?: DailyTrafficBucket[];
  topDomains?: TrafficRankItem[];
  directBytes?: number;
  proxyBytes?: number;
  partialHistory?: boolean;
  topApps: TrafficRankItem[];
  topNodes: TrafficRankItem[];
  isOpenwrt: boolean;
  updatedAt?: string | null;
}
