/** v31.11 / v32.0 protocol chat font family + size (global CSS variables + localStorage). */

export interface ProtoChatFontSettings {
  family: string;
  size: number;
  customName: string;
}

export const PROTO_FONT_FAMILIES: { id: string; label: string; css: string }[] = [
  { id: "system", label: "默认系统字体", css: 'system-ui, -apple-system, "Microsoft YaHei", sans-serif' },
  { id: "yahei", label: "微软雅黑", css: '"Microsoft YaHei", "Microsoft YaHei UI", sans-serif' },
  { id: "jhenghei", label: "微软正黑体", css: '"Microsoft JhengHei", "Microsoft YaHei", sans-serif' },
  { id: "dengxian", label: "等线", css: '"DengXian", "Microsoft YaHei", sans-serif' },
  { id: "source", label: "思源/苹方黑体", css: '"PingFang SC", "Noto Sans SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif' },
  { id: "simhei", label: "黑体 SimHei", css: '"SimHei", "Heiti SC", sans-serif' },
  { id: "simsun", label: "宋体 SimSun", css: '"SimSun", "Songti SC", "Noto Serif SC", serif' },
  { id: "nsimsun", label: "新宋体 NSimSun", css: '"NSimSun", "SimSun", serif' },
  { id: "fangsong", label: "仿宋 FangSong", css: '"FangSong", "STFangsong", serif' },
  { id: "kaiti", label: "楷体 KaiTi", css: '"KaiTi", "Kaiti SC", "STKaiti", serif' },
  { id: "segoe", label: "Segoe UI", css: '"Segoe UI", "Microsoft YaHei", sans-serif' },
  { id: "arial", label: "Arial / 无衬线", css: 'Arial, "Helvetica Neue", "Microsoft YaHei", sans-serif' },
  { id: "georgia", label: "Georgia / 衬线", css: 'Georgia, "Noto Serif SC", "SimSun", serif' },
  { id: "times", label: "Times New Roman", css: '"Times New Roman", "SimSun", serif' },
  { id: "mono", label: "等宽代码风", css: '"Cascadia Mono", "JetBrains Mono", Consolas, "Courier New", monospace' },
];

export const PROTO_FONT_SIZES: number[] = [12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24];
export const PROTO_FONT_DEFAULT: ProtoChatFontSettings = { family: "system", size: 14, customName: "" };
const PROTO_FONT_STORAGE_KEY = "commandroom.protoChatFont.v1";

export function protoFontSanitizeName(name: string): string {
  return name.replace(/["'\\;{}<>]/g, "").replace(/\s+/g, " ").trim().slice(0, 48);
}

export function protoFontFamilyCss(id: string, customName: string): string {
  if (id === "custom") {
    const safe = protoFontSanitizeName(customName);
    if (safe) return `"${safe}", system-ui, "Microsoft YaHei", sans-serif`;
    return PROTO_FONT_FAMILIES[0].css;
  }
  return (PROTO_FONT_FAMILIES.find((f) => f.id === id) ?? PROTO_FONT_FAMILIES[0]).css;
}

export function protoFontFamilyLabel(id: string, customName: string): string {
  if (id === "custom") {
    const safe = protoFontSanitizeName(customName);
    return safe ? `自定义：${safe}` : "自定义字体";
  }
  return (PROTO_FONT_FAMILIES.find((f) => f.id === id) ?? PROTO_FONT_FAMILIES[0]).label;
}

export function loadProtoChatFont(): ProtoChatFontSettings {
  let font: ProtoChatFontSettings = { ...PROTO_FONT_DEFAULT };
  try {
    const raw = window.localStorage.getItem(PROTO_FONT_STORAGE_KEY);
    if (raw) {
      const obj = JSON.parse(raw) as unknown;
      if (obj && typeof obj === "object") {
        const rec = obj as Record<string, unknown>;
        const famId = typeof rec.family === "string" ? rec.family : "";
        const validFam = PROTO_FONT_FAMILIES.some((f) => f.id === famId) || famId === "custom";
        const size = typeof rec.size === "number" && PROTO_FONT_SIZES.includes(rec.size) ? rec.size : PROTO_FONT_DEFAULT.size;
        const customName = typeof rec.customName === "string" ? protoFontSanitizeName(rec.customName) : "";
        font = { family: validFam ? famId : PROTO_FONT_DEFAULT.family, size, customName };
      }
    }
  } catch {
    font = { ...PROTO_FONT_DEFAULT };
  }
  applyProtoChatFontVars(font);
  return font;
}

export function applyProtoChatFontVars(font: ProtoChatFontSettings): void {
  const root = document.documentElement;
  root.style.setProperty("--proto-chat-font-family", protoFontFamilyCss(font.family, font.customName));
  root.style.setProperty("--proto-chat-font-size", `${font.size}px`);
}

export function saveProtoChatFont(font: ProtoChatFontSettings): void {
  try {
    window.localStorage.setItem(PROTO_FONT_STORAGE_KEY, JSON.stringify(font));
  } catch {
    // ignore
  }
  applyProtoChatFontVars(font);
}
