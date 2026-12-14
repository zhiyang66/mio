// Geographic country/region detection catalog with lon/lat coordinates
// matching src/data/worldGlobeGeo.json (ISO 3166-1 numeric worldId) for the 3D Global Node Radar.

export interface GeoRegionSpec {
  code: string; // ISO-2 code (e.g. "HK", "JP", "US")
  worldId?: string; // ISO 3166-1 numeric code matching worldGlobeGeo.json
  nameZh: string;
  nameEn: string;
  flag: string;
  lon: number;
  lat: number;
  keywords: string[]; // Chinese / full English substrings
  codes?: string[]; // Word-boundary ASCII codes (matched carefully)
}

export const GEO_REGIONS: GeoRegionSpec[] = [
  {
    code: "HK",
    nameZh: "中国香港",
    nameEn: "Hong Kong",
    flag: "🇭🇰",
    lon: 114.17,
    lat: 22.32,
    keywords: ["香港", "hong kong", "hongkong", "hkbn", "hkt", "pccw"],
    codes: ["HK", "HKG"],
  },
  {
    code: "TW",
    worldId: "158",
    nameZh: "中国台湾",
    nameEn: "Taiwan",
    flag: "🇹🇼",
    lon: 121.56,
    lat: 25.03,
    keywords: ["台湾", "台灣", "台北", "新北", "彰化", "高雄", "taiwan", "taipei", "hinet"],
    codes: ["TW", "TWN"],
  },
  {
    code: "MO",
    nameZh: "中国澳门",
    nameEn: "Macao",
    flag: "🇲🇴",
    lon: 113.54,
    lat: 22.19,
    keywords: ["澳门", "澳門", "macao", "macau"],
    codes: ["MO", "MAC"],
  },
  {
    code: "SG",
    nameZh: "新加坡",
    nameEn: "Singapore",
    flag: "🇸🇬",
    lon: 103.82,
    lat: 1.35,
    keywords: ["新加坡", "狮城", "獅城", "singapore"],
    codes: ["SG", "SGP"],
  },
  {
    code: "JP",
    worldId: "392",
    nameZh: "日本",
    nameEn: "Japan",
    flag: "🇯🇵",
    lon: 139.69,
    lat: 35.69,
    keywords: ["日本", "东京", "東京", "大阪", "埼玉", "横滨", "福冈", "japan", "tokyo", "osaka", "softbank", "iij", "kddi"],
    codes: ["JP", "JPN"],
  },
  {
    code: "KR",
    worldId: "410",
    nameZh: "韩国",
    nameEn: "South Korea",
    flag: "🇰🇷",
    lon: 126.98,
    lat: 37.57,
    keywords: ["韩国", "韓國", "首尔", "首爾", "春川", "釜山", "korea", "seoul"],
    codes: ["KR", "KOR"],
  },
  {
    code: "US",
    worldId: "840",
    nameZh: "美国",
    nameEn: "United States",
    flag: "🇺🇸",
    lon: -98.58,
    lat: 39.83,
    keywords: [
      "美国", "美國", "洛杉矶", "硅谷", "圣何塞", "西雅图", "纽约", "芝加哥", "达拉斯",
      "凤凰城", "波特兰", "弗吉尼亚", "阿什本", "迈阿密", "亚特兰大", "旧金山", "俄勒冈",
      "united states", "america", "los angeles", "san jose", "seattle", "new york", "dallas",
      "chicago", "silicon valley", "miami", "ashburn", "virginia", "california",
    ],
    codes: ["US", "USA"],
  },
  {
    code: "CA",
    worldId: "124",
    nameZh: "加拿大",
    nameEn: "Canada",
    flag: "🇨🇦",
    lon: -106.35,
    lat: 56.13,
    keywords: ["加拿大", "多伦多", "温哥华", "蒙特利尔", "canada", "toronto", "vancouver", "montreal"],
    codes: ["CA", "CAN"],
  },
  {
    code: "GB",
    worldId: "826",
    nameZh: "英国",
    nameEn: "United Kingdom",
    flag: "🇬🇧",
    lon: -1.89,
    lat: 53.5,
    keywords: ["英国", "英國", "伦敦", "倫敦", "曼彻斯特", "united kingdom", "britain", "england", "london"],
    codes: ["UK", "GB", "GBR"],
  },
  {
    code: "DE",
    worldId: "276",
    nameZh: "德国",
    nameEn: "Germany",
    flag: "🇩🇪",
    lon: 10.45,
    lat: 51.17,
    keywords: ["德国", "德國", "法兰克福", "柏林", "慕尼黑", "germany", "frankfurt", "berlin"],
    codes: ["DE", "DEU"],
  },
  {
    code: "FR",
    worldId: "250",
    nameZh: "法国",
    nameEn: "France",
    flag: "🇫🇷",
    lon: 2.21,
    lat: 46.23,
    keywords: ["法国", "法國", "巴黎", "马赛", "france", "paris"],
    codes: ["FR", "FRA"],
  },
  {
    code: "NL",
    worldId: "528",
    nameZh: "荷兰",
    nameEn: "Netherlands",
    flag: "🇳🇱",
    lon: 5.29,
    lat: 52.13,
    keywords: ["荷兰", "荷蘭", "阿姆斯特丹", "netherlands", "holland", "amsterdam"],
    codes: ["NL", "NLD"],
  },
  {
    code: "CH",
    worldId: "756",
    nameZh: "瑞士",
    nameEn: "Switzerland",
    flag: "🇨🇭",
    lon: 8.23,
    lat: 46.82,
    keywords: ["瑞士", "苏黎世", "日内瓦", "switzerland", "zurich"],
    codes: ["CH", "CHE"],
  },
  {
    code: "SE",
    worldId: "752",
    nameZh: "瑞典",
    nameEn: "Sweden",
    flag: "🇸🇪",
    lon: 18.64,
    lat: 60.13,
    keywords: ["瑞典", "斯德哥尔摩", "sweden", "stockholm"],
    codes: ["SE", "SWE"],
  },
  {
    code: "FI",
    worldId: "246",
    nameZh: "芬兰",
    nameEn: "Finland",
    flag: "🇫🇮",
    lon: 25.75,
    lat: 61.92,
    keywords: ["芬兰", "芬蘭", "赫尔辛基", "finland", "helsinki"],
    codes: ["FI", "FIN"],
  },
  {
    code: "NO",
    worldId: "578",
    nameZh: "挪威",
    nameEn: "Norway",
    flag: "🇳🇴",
    lon: 8.47,
    lat: 60.47,
    keywords: ["挪威", "奥斯陆", "norway", "oslo"],
    codes: ["NOR"],
  },
  {
    code: "IE",
    worldId: "372",
    nameZh: "爱尔兰",
    nameEn: "Ireland",
    flag: "🇮🇪",
    lon: -8.24,
    lat: 53.41,
    keywords: ["爱尔兰", "愛爾蘭", "都柏林", "ireland", "dublin"],
    codes: ["IE", "IRL"],
  },
  {
    code: "IT",
    worldId: "380",
    nameZh: "意大利",
    nameEn: "Italy",
    flag: "🇮🇹",
    lon: 12.57,
    lat: 42.5,
    keywords: ["意大利", "義大利", "米兰", "罗马", "italy", "milan", "rome"],
    codes: ["ITA"],
  },
  {
    code: "ES",
    worldId: "724",
    nameZh: "西班牙",
    nameEn: "Spain",
    flag: "🇪🇸",
    lon: -3.75,
    lat: 40.46,
    keywords: ["西班牙", "马德里", "巴塞罗那", "spain", "madrid"],
    codes: ["ES", "ESP"],
  },
  {
    code: "PL",
    worldId: "616",
    nameZh: "波兰",
    nameEn: "Poland",
    flag: "🇵🇱",
    lon: 19.15,
    lat: 51.92,
    keywords: ["波兰", "波蘭", "华沙", "poland", "warsaw"],
    codes: ["PL", "POL"],
  },
  {
    code: "AT",
    worldId: "040",
    nameZh: "奥地利",
    nameEn: "Austria",
    flag: "🇦🇹",
    lon: 14.55,
    lat: 47.52,
    keywords: ["奥地利", "維也納", "维也纳", "austria", "vienna"],
    codes: ["AUT"],
  },
  {
    code: "UA",
    worldId: "804",
    nameZh: "乌克兰",
    nameEn: "Ukraine",
    flag: "🇺🇦",
    lon: 31.17,
    lat: 48.38,
    keywords: ["乌克兰", "烏克蘭", "基辅", "ukraine", "kyiv"],
    codes: ["UA", "UKR"],
  },
  {
    code: "RU",
    worldId: "643",
    nameZh: "俄罗斯",
    nameEn: "Russia",
    flag: "🇷🇺",
    lon: 92.0,
    lat: 61.5,
    keywords: ["俄罗斯", "俄羅斯", "俄国", "莫斯科", "圣彼得堡", "伯力", "新西伯利亚", "russia", "moscow"],
    codes: ["RU", "RUS"],
  },
  {
    code: "TR",
    worldId: "792",
    nameZh: "土耳其",
    nameEn: "Turkey",
    flag: "🇹🇷",
    lon: 35.24,
    lat: 38.96,
    keywords: ["土耳其", "伊斯坦布尔", "turkey", "turkiye", "istanbul"],
    codes: ["TR", "TUR"],
  },
  {
    code: "AU",
    worldId: "036",
    nameZh: "澳大利亚",
    nameEn: "Australia",
    flag: "🇦🇺",
    lon: 133.78,
    lat: -25.27,
    keywords: ["澳大利亚", "澳洲", "悉尼", "墨尔本", "australia", "sydney", "melbourne"],
    codes: ["AU", "AUS"],
  },
  {
    code: "NZ",
    worldId: "554",
    nameZh: "新西兰",
    nameEn: "New Zealand",
    flag: "🇳🇿",
    lon: 174.89,
    lat: -40.9,
    keywords: ["新西兰", "紐西蘭", "奥克兰", "new zealand", "auckland"],
    codes: ["NZ", "NZL"],
  },
  {
    code: "IN",
    worldId: "356",
    nameZh: "印度",
    nameEn: "India",
    flag: "🇮🇳",
    lon: 78.96,
    lat: 20.59,
    keywords: ["印度", "孟买", "新德里", "班加罗尔", "india", "mumbai", "bangalore"],
    codes: ["IND"],
  },
  {
    code: "VN",
    worldId: "704",
    nameZh: "越南",
    nameEn: "Vietnam",
    flag: "🇻🇳",
    lon: 108.28,
    lat: 14.06,
    keywords: ["越南", "胡志明", "河内", "vietnam", "hanoi"],
    codes: ["VN", "VNM"],
  },
  {
    code: "TH",
    worldId: "764",
    nameZh: "泰国",
    nameEn: "Thailand",
    flag: "🇹🇭",
    lon: 100.99,
    lat: 15.87,
    keywords: ["泰国", "泰國", "曼谷", "thailand", "bangkok"],
    codes: ["TH", "THA"],
  },
  {
    code: "MY",
    worldId: "458",
    nameZh: "马来西亚",
    nameEn: "Malaysia",
    flag: "🇲🇾",
    lon: 101.98,
    lat: 4.21,
    keywords: ["马来西亚", "馬來西亞", "大马", "吉隆坡", "malaysia", "kuala lumpur"],
    codes: ["MYS"],
  },
  {
    code: "PH",
    worldId: "608",
    nameZh: "菲律宾",
    nameEn: "Philippines",
    flag: "🇵🇭",
    lon: 121.77,
    lat: 12.88,
    keywords: ["菲律宾", "菲律賓", "马尼拉", "philippines", "manila"],
    codes: ["PH", "PHL"],
  },
  {
    code: "ID",
    worldId: "360",
    nameZh: "印度尼西亚",
    nameEn: "Indonesia",
    flag: "🇮🇩",
    lon: 113.92,
    lat: -0.79,
    keywords: ["印尼", "印度尼西亚", "雅加达", "indonesia", "jakarta"],
    codes: ["IDN"],
  },
  {
    code: "BR",
    worldId: "076",
    nameZh: "巴西",
    nameEn: "Brazil",
    flag: "🇧🇷",
    lon: -51.93,
    lat: -14.24,
    keywords: ["巴西", "圣保罗", "brazil", "sao paulo"],
    codes: ["BR", "BRA"],
  },
  {
    code: "AR",
    worldId: "032",
    nameZh: "阿根廷",
    nameEn: "Argentina",
    flag: "🇦🇷",
    lon: -63.62,
    lat: -38.42,
    keywords: ["阿根廷", "布宜诺斯艾利斯", "argentina"],
    codes: ["AR", "ARG"],
  },
  {
    code: "CL",
    worldId: "152",
    nameZh: "智利",
    nameEn: "Chile",
    flag: "🇨🇱",
    lon: -71.54,
    lat: -35.68,
    keywords: ["智利", "圣地亚哥", "chile"],
    codes: ["CL", "CHL"],
  },
  {
    code: "MX",
    worldId: "484",
    nameZh: "墨西哥",
    nameEn: "Mexico",
    flag: "🇲🇽",
    lon: -102.55,
    lat: 23.63,
    keywords: ["墨西哥", "mexico"],
    codes: ["MX", "MEX"],
  },
  {
    code: "AE",
    worldId: "784",
    nameZh: "阿联酋",
    nameEn: "UAE",
    flag: "🇦🇪",
    lon: 53.85,
    lat: 23.42,
    keywords: ["阿联酋", "迪拜", "dubai", "uae", "emirates"],
    codes: ["AE", "ARE"],
  },
  {
    code: "IL",
    worldId: "376",
    nameZh: "以色列",
    nameEn: "Israel",
    flag: "🇮🇱",
    lon: 34.85,
    lat: 31.05,
    keywords: ["以色列", "特拉维夫", "israel"],
    codes: ["IL", "ISR"],
  },
  {
    code: "ZA",
    worldId: "710",
    nameZh: "南非",
    nameEn: "South Africa",
    flag: "🇿🇦",
    lon: 22.94,
    lat: -30.56,
    keywords: ["南非", "约翰内斯堡", "south africa"],
    codes: ["ZA", "ZAF"],
  },
  {
    code: "CN",
    worldId: "156",
    nameZh: "中国大陆",
    nameEn: "China",
    flag: "🇨🇳",
    lon: 104.19,
    lat: 35.86,
    keywords: ["回国", "大陆", "内地", "上海", "北京", "深圳", "广州", "china"],
    codes: ["CHN"],
  },
];

// Precompile strict word-boundary uppercase regexes for ISO codes so "US" never matches "PLUS" or lowercase English words
const CODE_REGEXES: { region: GeoRegionSpec; re: RegExp }[] = [];
for (const region of GEO_REGIONS) {
  if (!region.codes?.length) continue;
  const pattern = region.codes.join("|");
  CODE_REGEXES.push({
    region,
    re: new RegExp(`(?:^|[^A-Za-z])(?:${pattern})(?:\\d|[^A-Za-z]|$)`),
  });
}

export function stripNodeSubPrefix(raw: string): { source?: string; label: string } {
  const m = raw.match(/^\[([^\]]+)\]\s*(.+)$/);
  if (m) return { source: m[1], label: m[2] };
  return { label: raw };
}

/**
 * Detects the geographic country/region for a proxy node name.
 * Priority:
 *  1. Flag emoji (highest accuracy; distinguishes 🇭🇰/🇹🇼/🇨🇳 cleanly)
 *  2. Chinese / English country & city keywords (excluding prefix inside [...])
 *  3. Strict boundary ISO-2 / ISO-3 country codes (e.g. "HK-01", "JP02", "US_LA")
 */
export function detectNodeGeoRegion(rawName: string): GeoRegionSpec | null {
  const { label } = stripNodeSubPrefix(rawName);
  const target = label.trim();
  if (!target) return null;

  // 1. Flag emoji match (skip 🇨🇳 if the node explicitly mentions 香港/台湾/澳门)
  for (const r of GEO_REGIONS) {
    if (target.includes(r.flag)) {
      if (r.code === "CN") {
        if (/香港|台湾|台灣|澳门|澳門|HK|TW|MO/i.test(target)) continue;
      }
      return r;
    }
  }

  // 2. Keyword match (case-insensitive)
  const lower = target.toLowerCase();
  for (const r of GEO_REGIONS) {
    for (const kw of r.keywords) {
      if (lower.includes(kw)) return r;
    }
  }

  // 3. Strict ASCII code match
  for (const { region, re } of CODE_REGEXES) {
    if (re.test(target)) return region;
  }

  return null;
}
