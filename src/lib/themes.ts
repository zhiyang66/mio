import type { ThemeMode } from "../types";

export interface ThemeOption {
  id: ThemeMode;
  label: string;
  desc: string;
  isDark: boolean;
  hasWallpaper: boolean;
  swatchBg: string;
  swatchImage?: string;
  swatchAccent: string;
}

export const THEME_OPTIONS: ThemeOption[] = [
  {
    id: "light",
    label: "纯净浅白",
    desc: "经典极简浅色",
    isDark: false,
    hasWallpaper: false,
    swatchBg: "linear-gradient(135deg, #ffffff 0%, #eef2f8 100%)",
    swatchAccent: "#0057c0",
  },
  {
    id: "mist",
    label: "晨雾山峦",
    desc: "远山淡雾浅色",
    isDark: false,
    hasWallpaper: true,
    swatchBg: "linear-gradient(145deg, #f5f9ff 0%, #dbeafe 52%, #bfd7f8 100%)",
    swatchAccent: "#1d6fe8",
  },
  {
    id: "sakura",
    label: "暖阳几何",
    desc: "柔焦暖杏浅色",
    isDark: false,
    hasWallpaper: true,
    swatchBg: "linear-gradient(145deg, #fff9f5 0%, #fce7f3 54%, #fde2d2 100%)",
    swatchAccent: "#be185d",
  },
  {
    id: "dark",
    label: "深邃暗夜",
    desc: "经典低眩光深色",
    isDark: true,
    hasWallpaper: false,
    swatchBg: "linear-gradient(135deg, #1a1f2e 0%, #10131a 100%)",
    swatchAccent: "#60a5fa",
  },
  {
    id: "aurora",
    label: "极光天幕",
    desc: "天幕极光深色",
    isDark: true,
    hasWallpaper: true,
    swatchBg: "linear-gradient(145deg, #07131e 0%, #0f293a 52%, #134e4a 100%)",
    swatchAccent: "#2dd4bf",
  },
  {
    id: "midnight",
    label: "暗夜等高线",
    desc: "建筑线纹深色",
    isDark: true,
    hasWallpaper: true,
    swatchBg: "linear-gradient(145deg, #0d0b1a 0%, #1e1638 54%, #312054 100%)",
    swatchAccent: "#c084fc",
  },
];

const VALID_THEMES = new Set<ThemeMode>(THEME_OPTIONS.map((t) => t.id));

export function normalizeTheme(raw?: string | null): ThemeMode {
  if (raw && VALID_THEMES.has(raw as ThemeMode)) {
    return raw as ThemeMode;
  }
  return "light";
}

export function isDarkTheme(theme: ThemeMode): boolean {
  return theme === "dark" || theme === "aurora" || theme === "midnight";
}

export function getThemeOption(theme: ThemeMode): ThemeOption {
  return THEME_OPTIONS.find((t) => t.id === theme) ?? THEME_OPTIONS[0];
}
