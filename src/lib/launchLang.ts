// v35.5：统一五档「语言」设置（跟随系统 / 跟随代理 / 英文 / 日文 / 手填 BCP-47 语言码）。
// 存储值约定与后端 fp_browser.rs 完全一致：
//   "system"  跟随系统（不传 --lang）
//   "proxy"   跟随代理出口国家/时区（后端按账号代理出口时区反推；直连/未识别不传 --lang）
//   "en-US"   英文
//   "ja-JP"   日文
//   其他合法 BCP-47 语言码（如 "zh-CN" / "ko-KR" / "fr-FR"）= 手填

export type LaunchLangKind = "system" | "proxy" | "en" | "ja" | "custom";

/** 手填快捷选项（不超过 10 个全球主要国家语言）。 */
export const LAUNCH_LANG_QUICK_OPTIONS: ReadonlyArray<{ code: string; label: string }> = [
  { code: "zh-CN", label: "中文" },
  { code: "zh-TW", label: "繁体中文" },
  { code: "ko-KR", label: "韩文" },
  { code: "fr-FR", label: "法文" },
  { code: "de-DE", label: "德文" },
  { code: "es-ES", label: "西班牙文" },
  { code: "pt-BR", label: "葡萄牙文" },
  { code: "ru-RU", label: "俄文" },
  { code: "th-TH", label: "泰文" },
  { code: "id-ID", label: "印尼文" },
];

const AI_DEFAULT_EN_PROVIDERS = new Set(["cue", "hark", "muse", "dot", "gemini", "pickle"]);

/** 平台默认语言：cue / hark / muse / dot / gemini 默认英文 en-US；outlook / 小豆 / 自定义平台默认跟随系统。 */
export function defaultLaunchLang(providerId: string, isCustom: boolean): string {
  if (isCustom || providerId.startsWith("custom-")) return "system";
  return AI_DEFAULT_EN_PROVIDERS.has(providerId) ? "en-US" : "system";
}

/** 校验并标准化 BCP-47 语言码（与后端 normalize_launch_lang_code 一致）；非法返回 null。 */
export function normalizeLaunchLangCode(raw: string): string | null {
  const v = raw.trim().replace(/_/g, "-");
  if (!v || v.length > 32) return null;
  const parts = v.split("-");
  if (parts.length === 0 || parts.length > 4) return null;
  if (!/^[A-Za-z]{2,3}$/.test(parts[0])) return null;
  const out: string[] = [parts[0].toLowerCase()];
  for (const part of parts.slice(1)) {
    if (!/^[A-Za-z0-9]{2,8}$/.test(part)) return null;
    if (part.length === 2 && /^[A-Za-z]+$/.test(part)) out.push(part.toUpperCase());
    else if (part.length === 4 && /^[A-Za-z]+$/.test(part)) out.push(part[0].toUpperCase() + part.slice(1).toLowerCase());
    else out.push(part.toLowerCase());
  }
  return out.join("-");
}

/** 规范化存储值（en → en-US，ja → ja-JP，空/非法 → system）。 */
export function normalizeLaunchLangSetting(raw: string | null | undefined): string {
  const v = (raw ?? "").trim();
  if (!v || v.toLowerCase() === "system") return "system";
  if (v.toLowerCase() === "proxy" || v.toLowerCase() === "follow-proxy") return "proxy";
  if (v.toLowerCase() === "en" || v.toLowerCase() === "en-US") return "en-US";
  if (v.toLowerCase() === "ja" || v.toLowerCase() === "ja-JP") return "ja-JP";
  return normalizeLaunchLangCode(v) ?? "system";
}

export function launchLangKind(setting: string | null | undefined): LaunchLangKind {
  const v = normalizeLaunchLangSetting(setting);
  if (v === "system") return "system";
  if (v === "proxy") return "proxy";
  if (v === "en-US") return "en";
  if (v === "ja-JP") return "ja";
  return "custom";
}

/** 平台当前生效语言（未覆盖用平台默认）。 */
export function effectiveProviderLaunchLang(
  providerId: string,
  isCustom: boolean,
  map: Record<string, string> | undefined
): string {
  const raw = map?.[providerId];
  if (raw && raw.trim()) return normalizeLaunchLangSetting(raw);
  return defaultLaunchLang(providerId, isCustom);
}
