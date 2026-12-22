use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const CURRENT_CONFIG_SCHEMA_VERSION: u32 = 4;

fn default_url_test_interval() -> u64 {
    3600
}

fn default_true() -> bool {
    true
}
fn default_log_level() -> String {
    "info".to_string()
}
fn default_tun_stack() -> String {
    "mixed".to_string()
}
fn default_tun_strict_route() -> bool {
    cfg!(target_os = "windows")
}
fn default_update_check_interval_mins() -> u64 {
    60
}
fn default_custom_node_source() -> String {
    "uri".to_string()
}
fn default_sync_filename() -> String {
    "mio-sync.json".to_string()
}
fn default_local_api_port() -> u16 {
    19198
}
pub fn generate_local_api_token() -> String {
    format!("mio-{}", uuid::Uuid::new_v4().simple())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub mixed_port: u16,
    pub controller_port: u16,
    pub controller_secret: String,
    pub mode: String, // "rule" | "global" | "direct"
    pub allow_lan: bool,
    pub ipv6: bool,
    pub enable_tun: bool,
    pub system_proxy: bool,
    #[serde(default = "default_true")]
    pub auto_start_core: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default = "default_true")]
    pub auto_close_connections: bool,
    #[serde(default = "default_true")]
    pub auto_check_update: bool,
    #[serde(default = "default_update_check_interval_mins")]
    pub update_check_interval_mins: u64,
    pub test_url: String,
    #[serde(default = "default_url_test_interval")]
    pub url_test_interval: u64,
    #[serde(default = "default_true")]
    pub avoid_high_rate_in_auto: bool,
    #[serde(default = "default_true")]
    pub resolve_cn_ip_for_direct: bool,
    #[serde(default)]
    pub extra_exclude_keywords: Vec<String>,
    #[serde(default)]
    pub keep_node_keywords: Vec<String>,
    pub theme: String, // "light" | "dark"
    pub bypass_domains: Vec<String>,
    #[serde(default = "default_true")]
    pub use_client_rules: bool,
    #[serde(default)]
    pub active_single_sub_id: Option<String>,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_tun_stack")]
    pub tun_stack: String,
    #[serde(default = "default_tun_strict_route")]
    pub tun_strict_route: bool,
    #[serde(default = "default_true")]
    pub dns_fake_ip: bool,
    #[serde(default = "default_true")]
    pub enable_sniffer: bool,
    #[serde(default = "default_true")]
    pub tcp_concurrent: bool,
    #[serde(default = "default_true")]
    pub unified_delay: bool,
    #[serde(default)]
    pub fake_ip_filter_extra: Vec<String>,
    #[serde(default)]
    pub single_sub_group_orders: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub local_api_enabled: bool,
    #[serde(default = "default_local_api_port")]
    pub local_api_port: u16,
    #[serde(default = "generate_local_api_token")]
    pub local_api_token: String,
    #[serde(default)]
    pub local_api_allow_lan: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            mixed_port: 7897,
            controller_port: 19097,
            controller_secret: format!("kaze-{}", uuid::Uuid::new_v4().simple()),
            mode: "rule".to_string(),
            allow_lan: false,
            ipv6: false,
            enable_tun: false,
            system_proxy: false,
            auto_start_core: true,
            launch_at_login: false,
            auto_close_connections: true,
            auto_check_update: true,
            update_check_interval_mins: 60,
            url_test_interval: default_url_test_interval(),
            avoid_high_rate_in_auto: true,
            resolve_cn_ip_for_direct: true,
            extra_exclude_keywords: Vec::new(),
            keep_node_keywords: Vec::new(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            theme: "light".to_string(),
            bypass_domains: vec![
                "localhost".into(),
                "127.0.0.0/8".into(),
                "10.0.0.0/8".into(),
                "172.16.0.0/12".into(),
                "192.168.0.0/16".into(),
                "*.local".into(),
            ],
            use_client_rules: true,
            active_single_sub_id: None,
            log_level: "info".to_string(),
            tun_stack: "mixed".to_string(),
            tun_strict_route: default_tun_strict_route(),
            dns_fake_ip: true,
            enable_sniffer: true,
            tcp_concurrent: true,
            unified_delay: true,
            fake_ip_filter_extra: Vec::new(),
            single_sub_group_orders: HashMap::new(),
            local_api_enabled: false,
            local_api_port: default_local_api_port(),
            local_api_token: generate_local_api_token(),
            local_api_allow_lan: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionTrafficInfo {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expire: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl SubscriptionTrafficInfo {
    pub fn has_any_data(&self) -> bool {
        self.total > 0
            || self.upload > 0
            || self.download > 0
            || self.expire > 0
            || self.remaining_bytes.map(|v| v > 0).unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub kind: String, // "http" | "file"
    pub url: String,
    pub role: String, // "primary" | "backup"
    pub enabled: bool,
    pub interval: u64,
    pub prefix: String,
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_info: Option<SubscriptionTrafficInfo>,
    /// Optional proxy group (polls each physical node until success) or single node / "DIRECT" used when fetching/updating this subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_proxy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomProxyGroup {
    pub id: String,
    pub name: String,
    pub group_type: String, // "select" | "url-test" | "fallback" | "load-balance"
    pub test_url: String,
    pub interval: u64,
    #[serde(default)]
    pub subscription_ids: Vec<String>, // empty = all enabled subscriptions
    #[serde(default)]
    pub selected_nodes: Vec<String>, // non-empty = pin group strictly to these exact node names
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub comment: String,
}

pub fn default_proxy_groups() -> Vec<CustomProxyGroup> {
    vec![
        CustomProxyGroup {
            id: "grp-proxy".to_string(),
            name: "Proxy 节点选择".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: String::new(),
            comment: "主出站总开关，默认走自动测速，也可随时手选具体节点或切自动容灾".to_string(),
        },
        CustomProxyGroup {
            id: "grp-auto".to_string(),
            name: "Auto 自动测速".to_string(),
            group_type: "url-test".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 0, // Inherit the global URL-Test interval.
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: String::new(),
            comment: "合并全部已启用订阅节点池，定时优选最低延迟节点".to_string(),
        },
        CustomProxyGroup {
            id: "grp-ai".to_string(),
            name: "AI 服务".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: "(?i)(美国|日本|新加坡|台湾|US|JP|SG|TW|America|Japan|Singapore|Taiwan|AI|GPT|🇺🇸|🇯🇵|🇸🇬|🇹🇼)"
                .to_string(),
            comment: "Antigravity / ChatGPT / Claude / Gemini / Google 全家桶海外原生线路（已过滤香港及冷门地区）".to_string(),
        },
        CustomProxyGroup {
            id: "grp-streaming".to_string(),
            name: "Streaming 流媒体".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: "(?i)(香港|台湾|日本|新加坡|美国|HK|TW|JP|SG|US|Hong\\s*Kong|Taiwan|Japan|Singapore|America|流媒体|解锁|家宽|原生|NF|Disney|🇭🇰|🇹🇼|🇯🇵|🇸🇬|🇺🇸)"
                .to_string(),
            comment: "YouTube / Netflix / Disney+ / TikTok / Spotify 解锁主力地区（港台日新美及原生家宽）".to_string(),
        },
        CustomProxyGroup {
            id: "grp-social".to_string(),
            name: "社交与通讯".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: "(?i)(香港|新加坡|台湾|日本|HK|SG|TW|JP|Hong\\s*Kong|Singapore|Taiwan|Japan|🇭🇰|🇸🇬|🇹🇼|🇯🇵)"
                .to_string(),
            comment: "Telegram / Discord / X (Twitter) 亚太低延迟线路（仅展示港新台日节点）".to_string(),
        },
        CustomProxyGroup {
            id: "grp-dev".to_string(),
            name: "开发与 GitHub".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: "(?i)(香港|日本|新加坡|美国|HK|JP|SG|US|Hong\\s*Kong|Japan|Singapore|America|🇭🇰|🇯🇵|🇸🇬|🇺🇸)"
                .to_string(),
            comment: "GitHub / 开源仓库与开发基础设施（仅展示港日新美高速线路）".to_string(),
        },
        CustomProxyGroup {
            id: "grp-apple-ms".to_string(),
            name: "苹果与微软".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: "(?i)(香港|台湾|新加坡|日本|HK|TW|SG|JP|Hong\\s*Kong|Taiwan|Singapore|Japan|🇭🇰|🇹🇼|🇸🇬|🇯🇵)"
                .to_string(),
            comment: "Apple / iCloud / Microsoft / OneDrive 服务（默认直连，代理仅展示亚太近源节点）"
                .to_string(),
        },
        CustomProxyGroup {
            id: "grp-games".to_string(),
            name: "游戏平台".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: "(?i)(香港|日本|韩国|新加坡|台湾|HK|JP|KR|SG|TW|Hong\\s*Kong|Japan|Korea|Singapore|Taiwan|🇭🇰|🇯🇵|🇰🇷|🇸🇬|🇹🇼)"
                .to_string(),
            comment: "Steam 商店与国际游戏服务（仅展示港日韩新台低延迟节点，国内下载 CDN 优先直连）".to_string(),
        },
        CustomProxyGroup {
            id: "grp-final".to_string(),
            name: "Final 兜底".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: String::new(),
            comment: "未命中任何规则的漏网流量兜底开关（独立于 GFW 与拖拽排序），可一键切换 Proxy 节点选择 或 DIRECT 直连".to_string(),
        },
        CustomProxyGroup {
            id: "grp-reject".to_string(),
            name: "广告拦截".to_string(),
            group_type: "select".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 300,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: String::new(),
            comment: "默认拦截常见广告与追踪域名，支持一键放行 DIRECT".to_string(),
        },
        CustomProxyGroup {
            id: "grp-failover".to_string(),
            name: "自动容灾".to_string(),
            group_type: "fallback".to_string(),
            test_url: "https://www.gstatic.com/generate_204".to_string(),
            interval: 180,
            subscription_ids: Vec::new(),
            selected_nodes: Vec::new(),
            filter: String::new(),
            comment: "主力机场节点全挂时自动无缝切换至备用订阅".to_string(),
        },
    ]
}

pub fn default_rules() -> Vec<CustomRule> {
    vec![
        CustomRule {
            id: "builtin-private-domain".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "private-domain".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "本地域名与局域网设备直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-private-ip".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "private-ip".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "局域网私有 IP 网段直连（跳过 DNS）".to_string(),
            no_resolve: true,
        },
        CustomRule {
            id: "builtin-ads".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "reject-ads".to_string(),
            action: "广告拦截".to_string(),
            enabled: true,
            comment: "MetaCubeX 全量广告与追踪域名拦截集".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-ai-set".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "ai-intl".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "海外 AI 平台合集 (ChatGPT / Claude / Gemini / Copilot / Cursor)".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-openai".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "openai.com".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "OpenAI API 与 Web 优先走美日新原生节点".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-claude".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "claude.ai".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "Anthropic Claude 防风控走非港原生节点".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-antigravity-daily-sandbox".to_string(),
            rule_type: "DOMAIN".to_string(),
            payload: "daily-cloudcode-pa.sandbox.googleapis.com".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "Antigravity Daily 沙盒通道走非港 AI 线路".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-antigravity-autopush-sandbox".to_string(),
            rule_type: "DOMAIN".to_string(),
            payload: "autopush-cloudcode-pa.sandbox.googleapis.com".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "Antigravity Autopush 沙盒通道走非港 AI 线路".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-cloudcode-pa".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "cloudcode-pa.googleapis.com".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "Google Cloud Code / Antigravity 核心接口走非港 AI 线路".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-vertex-ai".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "aiplatform.googleapis.com".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "Google Vertex AI / Gemini Enterprise 平台走非港 AI 线路".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-github".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "github".to_string(),
            action: "开发与 GitHub".to_string(),
            enabled: true,
            comment: "GitHub 代码拉取、Releases 与 Raw 镜像".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-youtube".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "youtube".to_string(),
            action: "Streaming 流媒体".to_string(),
            enabled: true,
            comment: "YouTube 视频流量分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-netflix".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "netflix".to_string(),
            action: "Streaming 流媒体".to_string(),
            enabled: true,
            comment: "Netflix 解锁专线分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-disney".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "disney".to_string(),
            action: "Streaming 流媒体".to_string(),
            enabled: true,
            comment: "Disney+ 流媒体解锁分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-tiktok".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "tiktok".to_string(),
            action: "Streaming 流媒体".to_string(),
            enabled: true,
            comment: "TikTok 国际版解锁分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-spotify".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "spotify".to_string(),
            action: "Streaming 流媒体".to_string(),
            enabled: true,
            comment: "Spotify 音乐流媒体分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-tg-domain".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "telegram-domain".to_string(),
            action: "社交与通讯".to_string(),
            enabled: true,
            comment: "Telegram 域名走低抖动线路".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-tg-ip".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "telegram-ip".to_string(),
            action: "社交与通讯".to_string(),
            enabled: true,
            comment: "Telegram DC IP 段（跳过本地 DNS）".to_string(),
            no_resolve: true,
        },
        CustomRule {
            id: "builtin-discord".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "discord".to_string(),
            action: "社交与通讯".to_string(),
            enabled: true,
            comment: "Discord 语音与社区分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-twitter".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "twitter".to_string(),
            action: "社交与通讯".to_string(),
            enabled: true,
            comment: "X (Twitter) 社交平台分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-apple-cn".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "apple-cn".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "Apple 国内 CDN / App Store 直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-ms-cn".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "microsoft-cn".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "Microsoft 国内 CDN / 更新直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-apple".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "apple".to_string(),
            action: "苹果与微软".to_string(),
            enabled: true,
            comment: "Apple 全球服务与 iCloud".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-ms".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "microsoft".to_string(),
            action: "苹果与微软".to_string(),
            enabled: true,
            comment: "Microsoft 全球服务与 OneDrive".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-steam-cn".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "steam-cn".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "Steam 国内游戏下载 CDN 直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-nvidia-download-com".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "download.nvidia.com".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "NVIDIA 驱动官方 CDN 直连（确保就近调度国内节点，避免耗流量与断流）".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-nvidia-download-cn".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "download.nvidia.cn".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "NVIDIA 驱动国内 CDN 直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-nvidia-ota-downloads".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "ota-downloads.nvidia.com".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "NVIDIA App / 组件官方更新包直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-amd-drivers".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "drivers.amd.com".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "AMD 显卡驱动官方 CDN 直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-intel-downloadmirror".to_string(),
            rule_type: "DOMAIN-SUFFIX".to_string(),
            payload: "downloadmirror.intel.com".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "Intel 驱动与工具官方镜像直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-steam".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "steam".to_string(),
            action: "游戏平台".to_string(),
            enabled: true,
            comment: "Steam 商店与国际社区分流".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-bilibili".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "bilibili".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "Bilibili 国内视频直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-google".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "google".to_string(),
            action: "AI 服务".to_string(),
            enabled: true,
            comment: "Google 搜索、账号认证与云端全家桶（与 AI 共享非港原生线路防地区不一致）".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-gfw".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "gfw".to_string(),
            action: "Proxy 节点选择".to_string(),
            enabled: true,
            comment: "常见受限海外域名走主代理".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-cn-domain".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "geosite-cn".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "中国大陆常见站点与服务直连".to_string(),
            no_resolve: false,
        },
        CustomRule {
            id: "builtin-cn-ip".to_string(),
            rule_type: "RULE-SET".to_string(),
            payload: "geoip-cn".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "中国大陆 IP 段默认直连（跳过 DNS，避免 Fake-IP 泄露）".to_string(),
            no_resolve: true,
        },
    ]
}

pub fn resolve_primary_proxy_target_name(groups: &[CustomProxyGroup]) -> Option<&str> {
    groups
        .iter()
        .find(|g| g.id == "grp-proxy" || g.name == "Proxy 节点选择")
        .or_else(|| {
            groups.iter().find(|g| {
                g.id != "grp-reject"
                    && g.name != "广告拦截"
                    && g.id != "grp-final"
                    && g.name != "Final 兜底"
            })
        })
        .or_else(|| groups.iter().find(|g| g.id != "grp-reject" && g.name != "广告拦截"))
        .map(|g| g.name.as_str())
}

pub fn resolve_fallback_target_name(groups: &[CustomProxyGroup]) -> Option<&str> {
    groups
        .iter()
        .find(|g| g.id == "grp-final" || g.name == "Final 兜底")
        .or_else(|| resolve_primary_proxy_target_name(groups).and_then(|name| {
            groups.iter().find(|g| g.name == name)
        }))
        .map(|g| g.name.as_str())
}

pub fn is_builtin_group_id(id: &str) -> bool {
    matches!(
        id,
        "grp-proxy"
            | "grp-auto"
            | "grp-failover"
            | "grp-ai"
            | "grp-streaming"
            | "grp-social"
            | "grp-telegram"
            | "grp-dev"
            | "grp-apple-ms"
            | "grp-games"
            | "grp-final"
            | "grp-reject"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomRule {
    pub id: String,
    pub rule_type: String,
    pub payload: String,
    pub action: String, // group name | "DIRECT" | "REJECT"
    pub enabled: bool,
    pub comment: String,
    #[serde(default)]
    pub no_resolve: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DevicePolicy {
    pub id: String,
    pub ip: String, // single IP (e.g. 192.168.1.50) or CIDR (e.g. 192.168.1.0/24)
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub name: String, // user remark or hostname
    pub action: String, // "DIRECT" | "REJECT" | "<proxy group>"
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanDeviceItem {
    pub ip: String,
    pub mac: String,
    pub hostname: String,
    pub remark: String,
    pub online: bool,
    pub active_connections: usize,
    pub download_bytes: u64,
    pub upload_bytes: u64,
    pub policy_id: Option<String>,
    pub action: String, // "FOLLOW" | "DIRECT" | "REJECT" | "<proxy group>"
    pub enabled: bool,
    pub manual: bool,
}

/// Validates an IPv4/IPv6 address or CIDR string and normalizes bare IPs to `/32` or `/128`.
pub fn normalize_ip_cidr(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(',') || trimmed.contains('\n') || trimmed.contains('\r')
    {
        return None;
    }
    if let Some((ip_part, prefix_part)) = trimmed.split_once('/') {
        let addr: std::net::IpAddr = ip_part.trim().parse().ok()?;
        let prefix: u8 = prefix_part.trim().parse().ok()?;
        let max_prefix = match addr {
            std::net::IpAddr::V4(_) => 32,
            std::net::IpAddr::V6(_) => 128,
        };
        if prefix > max_prefix {
            return None;
        }
        Some(format!("{}/{}", addr, prefix))
    } else {
        let addr: std::net::IpAddr = trimmed.parse().ok()?;
        let prefix = match addr {
            std::net::IpAddr::V4(_) => 32,
            std::net::IpAddr::V6(_) => 128,
        };
        Some(format!("{}/{}", addr, prefix))
    }
}

/// Returns true if `ip_str` falls within `cidr_or_ip` (bare IP or CIDR).
pub fn ip_matches_cidr(ip_str: &str, cidr_or_ip: &str) -> bool {
    let Ok(target) = ip_str.trim().parse::<std::net::IpAddr>() else {
        return false;
    };
    let Some(norm) = normalize_ip_cidr(cidr_or_ip) else {
        return false;
    };
    let Some((net_part, prefix_part)) = norm.split_once('/') else {
        return false;
    };
    let Ok(net) = net_part.parse::<std::net::IpAddr>() else {
        return false;
    };
    let Ok(prefix) = prefix_part.parse::<u32>() else {
        return false;
    };
    match (target, net) {
        (std::net::IpAddr::V4(t), std::net::IpAddr::V4(n)) => {
            if prefix == 0 {
                true
            } else {
                let mask = !0u32 << (32 - prefix);
                (u32::from(t) & mask) == (u32::from(n) & mask)
            }
        }
        (std::net::IpAddr::V6(t), std::net::IpAddr::V6(n)) => {
            if prefix == 0 {
                true
            } else {
                let mask = !0u128 << (128 - prefix);
                (u128::from(t) & mask) == (u128::from(n) & mask)
            }
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomNode {
    pub id: String,
    pub name: String,
    /// "uri" (standalone share link / manual residential proxy) | "existing" (cloned from a subscription node)
    #[serde(default = "default_custom_node_source")]
    pub source: String,
    /// Raw share URI when source == "uri"
    #[serde(default)]
    pub uri: String,
    /// Normalized protocol label ("vless" | "vmess" | "trojan" | "ss" | "hysteria2" | "socks5" | "http" | ...)
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub port: u16,
    /// Subscription ID & original proxy name when source == "existing"
    #[serde(default)]
    pub source_subscription_id: Option<String>,
    #[serde(default)]
    pub source_node_name: Option<String>,
    /// Optional front relay node or proxy group (`dialer-proxy` in Mihomo)
    #[serde(default)]
    pub dialer_proxy: Option<String>,
    /// Target proxy group names to inject this node into (prepended ahead of subscription nodes)
    #[serde(default)]
    pub target_groups: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavSyncConfig {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_sync_filename")]
    pub file_name: String,
    #[serde(default)]
    pub last_sync_at: Option<String>,
    #[serde(default)]
    pub last_sync_action: Option<String>,
    #[serde(default)]
    pub last_sync_device: Option<String>,
}

impl Default for WebDavSyncConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            username: String::new(),
            password: String::new(),
            file_name: default_sync_filename(),
            last_sync_at: None,
            last_sync_action: None,
            last_sync_device: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GlobalOverrideConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalOverrideValidationResult {
    pub valid: bool,
    pub core_checked: bool,
    pub message: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub applied_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApiStatus {
    pub enabled: bool,
    pub running: bool,
    pub bind_addr: String,
    pub port: u16,
    pub allow_lan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionChange {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub total: usize,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub subscription_changes: HashMap<String, SubscriptionChange>,
    #[serde(default)]
    pub config_schema_version: u32,
    pub settings: AppSettings,
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub proxy_groups: Vec<CustomProxyGroup>,
    pub rules: Vec<CustomRule>,
    #[serde(default)]
    pub device_policies: Vec<DevicePolicy>,
    #[serde(default)]
    pub custom_nodes: Vec<CustomNode>,
    #[serde(default)]
    pub webdav: WebDavSyncConfig,
    #[serde(default)]
    pub global_override: GlobalOverrideConfig,
}

pub fn redact_url_for_mcp(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(u) if u.host_str().is_some() => {
            format!("{}://{}/***", u.scheme(), u.host_str().unwrap_or_default())
        }
        _ => "********".to_string(),
    }
}

impl AppConfig {
    pub fn active_single_subscription(&self) -> Option<&Subscription> {
        if self.settings.use_client_rules {
            return None;
        }
        self.settings.active_single_sub_id.as_ref()
            .and_then(|id| self.subscriptions.iter().find(|s| &s.id == id))
            .or_else(|| self.subscriptions.iter().find(|s| s.enabled))
            .or_else(|| self.subscriptions.first())
    }

    /// Returns a copy safe to expose over external HTTP APIs (masks third-party WebDAV password & API token).
    pub fn redacted_for_external_api(&self) -> Self {
        let mut cloned = self.clone();
        if !cloned.webdav.password.is_empty() {
            cloned.webdav.password = "********".to_string();
        }
        if !cloned.settings.local_api_token.is_empty() {
            cloned.settings.local_api_token = "********".to_string();
        }
        cloned
    }

    /// Returns a strictly redacted copy safe to expose to AI agents via MCP (`get_state` / `mio://state`),
    /// additionally masking Mihomo `controllerSecret`, private subscription URLs, and raw custom-node URIs.
    pub fn redacted_for_mcp(&self) -> Self {
        let mut cloned = self.redacted_for_external_api();
        if !cloned.webdav.url.is_empty() {
            if let Ok(mut parsed) = url::Url::parse(&cloned.webdav.url) {
                if !parsed.username().is_empty() || parsed.password().is_some() {
                    let _ = parsed.set_username("");
                    let _ = parsed.set_password(None);
                    cloned.webdav.url = parsed.to_string();
                }
            }
        }
        if !cloned.settings.controller_secret.is_empty() {
            cloned.settings.controller_secret = "********".to_string();
        }
        for sub in &mut cloned.subscriptions {
            if sub.kind == "http" && !sub.url.is_empty() {
                sub.url = redact_url_for_mcp(&sub.url);
            }
        }
        for node in &mut cloned.custom_nodes {
            if !node.uri.is_empty() {
                node.uri = "********".to_string();
            }
        }
        cloned
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            subscription_changes: HashMap::new(),
            config_schema_version: CURRENT_CONFIG_SCHEMA_VERSION,
            settings: AppSettings::default(),
            subscriptions: Vec::new(),
            proxy_groups: Vec::new(),
            rules: default_rules(),
            device_policies: Vec::new(),
            custom_nodes: Vec::new(),
            webdav: WebDavSyncConfig::default(),
            global_override: GlobalOverrideConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunPermissionInfo {
    pub ready: bool,
    pub platform: String,
    pub message: String,
    pub hint_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PortConflictInfo {
    pub expected_port: u16,
    pub actual_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_name: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentCheckItem {
    pub id: String,
    pub severity: String, // "warn" | "info" | "ok"
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreStatus {
    pub running: bool,
    pub version: Option<String>,
    #[serde(default)]
    pub app_version: String,
    pub binary_path: Option<String>,
    pub config_path: String,
    pub data_dir: String,
    pub pid: Option<u32>,
    pub started_at: Option<i64>,
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_conflict: Option<PortConflictInfo>,
    pub tun_permission: TunPermissionInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateSnapshot {
    pub config: AppConfig,
    pub core: CoreStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub time: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyNodeItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_at: Option<i64>,
    pub name: String,
    pub node_type: String,
    pub delay: Option<u64>,
    pub alive: bool,
    #[serde(default)]
    pub subscription_id: Option<String>,
    #[serde(default)]
    pub subscription_name: Option<String>,
    #[serde(default)]
    pub resolved_node: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyGroupItem {
    pub name: String,
    pub group_type: String,
    pub now: Option<String>,
    #[serde(default)]
    pub resolved_now: Option<String>,
    pub nodes: Vec<ProxyNodeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FilteredNodeItem {
    pub name: String,
    #[serde(default)]
    pub provider: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxiesOverview {
    pub groups: Vec<ProxyGroupItem>,
    pub total_nodes: usize,
    pub providers: HashMap<String, usize>,
    #[serde(default)]
    pub subscription_infos: HashMap<String, SubscriptionTrafficInfo>,
    #[serde(default)]
    pub all_nodes: Vec<ProxyNodeItem>,
    #[serde(default)]
    pub filtered_nodes: Vec<FilteredNodeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DnsLeakServer {
    pub ip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isp: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeakTestResult {
    pub tested_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_exit_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_exit_country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_exit_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_exit_country: Option<String>,
    #[serde(default)]
    pub dns_servers: Vec<DnsLeakServer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_leak: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6_address_direct: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6_address_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6_leak: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webrtc_mapped_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webrtc_leak: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webrtc_note: Option<String>,
    pub risk_level: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrafficSnapshot {
    pub up: u64,
    pub down: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionItem {
    pub id: String,
    pub host: String,
    pub dst_port: String,
    #[serde(default)]
    pub source_ip: String,
    pub network: String,
    pub conn_type: String,
    pub process: String,
    #[serde(default)]
    pub process_path: String,
    pub rule: String,
    pub rule_payload: String,
    pub chains: Vec<String>,
    pub upload: u64,
    pub download: u64,
    pub start: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsSnapshot {
    pub download_total: u64,
    pub upload_total: u64,
    pub memory: u64,
    pub connections: Vec<ConnectionItem>,
    #[serde(default)]
    pub closed_connections: Vec<ConnectionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionYamlPayload {
    pub subscription: Subscription,
    pub file_path: String,
    pub content: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectedSubscriptionGroup {
    pub name: String,
    pub group_type: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectedSubscriptionRule {
    pub rule_type: String,
    pub payload: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionInspection {
    pub groups: Vec<InspectedSubscriptionGroup>,
    pub rules: Vec<InspectedSubscriptionRule>,
    pub total_rules: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleProviderItem {
    pub name: String,
    pub behavior: String,
    pub rule_count: usize,
    pub updated_at: Option<String>,
    pub vehicle_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub download_url: Option<String>,
    pub repo_url: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_node: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub published_at: Option<String>,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub download_url: Option<String>,
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_node: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadedUpdateResult {
    pub file_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreUpgradeResult {
    pub snapshot: AppStateSnapshot,
    pub new_version: String,
    pub tun_needs_regrant: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemAppProcess {
    pub key: String,
    pub name: String,
    pub rule_process_name: String,
    pub exe_path: String,
    #[serde(default)]
    pub pids: Vec<u32>,
    pub process_count: usize,
    pub memory_bytes: u64,
    pub child_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSetEntriesPage {
    pub name: String,
    pub behavior: String,
    pub total_count: usize,
    pub matched_count: usize,
    pub offset: usize,
    pub limit: usize,
    pub entries: Vec<String>,
    pub source: String,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSetGlobalMatch {
    pub name: String,
    pub behavior: String,
    pub total_count: usize,
    pub matched_count: usize,
    pub sample_entries: Vec<String>,
    pub action: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedNodePreview {
    pub ok: bool,
    pub raw_line: String,
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub normalized_uri: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteTestRequest {
    pub target: String,
    #[serde(default)]
    pub process_name: Option<String>,
    #[serde(default)]
    pub source_ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteTestResult {
    pub normalized_target: String,
    pub target_kind: String, // "domain" | "ipv4" | "ipv6"
    pub proxy_mode: String,  // "rule" | "global" | "direct"
    pub matched_stage: String, // "mode" | "lan_guard" | "device_policy" | "manual" | "builtin" | "subscription" | "fallback"
    pub matched_stage_label: String,
    pub matched_rule_type: String,
    pub matched_payload: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_ruleset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_comment: Option<String>,
    pub action: String,
    pub resolved_chain: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_delay: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialer_proxy: Option<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeProbeServiceResult {
    pub id: String,
    pub name: String,
    pub status: String, // "ok" | "partial" | "blocked" | "error"
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeExitProbeResult {
    pub node_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialer_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_type: Option<String>, // "residential" | "datacenter" | "unknown"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    pub services: Vec<NodeProbeServiceResult>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupScopes {
    #[serde(default = "default_true")]
    pub subscriptions: bool,
    #[serde(default = "default_true")]
    pub manual_rules: bool,
    #[serde(default = "default_true")]
    pub proxy_groups: bool,
    #[serde(default = "default_true")]
    pub custom_nodes: bool,
    #[serde(default = "default_true")]
    pub device_policies: bool,
    #[serde(default = "default_true")]
    pub include_local_yaml: bool,
    #[serde(default = "default_true")]
    pub global_override: bool,
}

impl Default for BackupScopes {
    fn default() -> Self {
        Self {
            subscriptions: true,
            manual_rules: true,
            proxy_groups: true,
            custom_nodes: true,
            device_policies: true,
            include_local_yaml: true,
            global_override: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupScopeDiff {
    pub incoming: usize,
    pub added: usize,
    pub updated: usize,
    pub local_only: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInspectResult {
    pub format: String,
    pub encrypted: bool,
    pub needs_passphrase: bool,
    #[serde(default)]
    pub exported_at: String,
    #[serde(default)]
    pub source_platform: String,
    #[serde(default)]
    pub source_app_version: String,
    pub available_scopes: BackupScopes,
    pub subscriptions: BackupScopeDiff,
    pub manual_rules: BackupScopeDiff,
    pub proxy_groups: BackupScopeDiff,
    pub custom_nodes: BackupScopeDiff,
    pub device_policies: BackupScopeDiff,
    pub local_yaml_count: usize,
    #[serde(default)]
    pub has_global_override: bool,
    #[serde(default)]
    pub global_override_enabled: bool,
    #[serde(default)]
    pub global_override_lines: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupExportResult {
    pub file_name: String,
    pub content: String,
    pub encrypted: bool,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavTestResult {
    pub ok: bool,
    pub message: String,
    pub remote_exists: bool,
    pub target_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavSyncResult {
    pub ok: bool,
    pub message: String,
    pub synced_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspect: Option<BackupInspectResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_content: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenWrtUpgradeResult {
    pub ok: bool,
    pub target_version: String,
    pub arch: String,
    pub sha256_verified: bool,
    pub message: String,
}
