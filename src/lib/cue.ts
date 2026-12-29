/** Cue Agent avatar helpers (mascot DIY: 10 shapes × 10 faces × 5 official colors + 4 soft colors). */

const CUE_MASCOT_DARK = "#1f2430";
const CUE_MASCOT_ROSE = "#ff7a90";
const CUE_MASCOT_WHITE = "#ffffff";

interface CueMascotShapeSpec {
  idx: number;
  label: string;
  body: (c: string) => string;
  scale?: number;
  dy?: number;
}

export const CUE_MASCOT_SHAPES: CueMascotShapeSpec[] = [
  { idx: 1, label: "圆团子", body: (c) => `<circle cx="48" cy="52" r="34" fill="${c}"/>` },
  {
    idx: 2,
    label: "猫耳",
    body: (c) =>
      `<path d="M22 40 L17 13 L42 26 Z" fill="${c}"/><path d="M74 40 L79 13 L54 26 Z" fill="${c}"/><rect x="14" y="24" width="68" height="61" rx="29" fill="${c}"/><path d="M25 33 L23 21 L34 27 Z" fill="#ffffff" opacity="0.32"/><path d="M71 33 L73 21 L62 27 Z" fill="#ffffff" opacity="0.32"/>`,
  },
  {
    idx: 3,
    label: "熊耳",
    body: (c) =>
      `<circle cx="24" cy="26" r="12" fill="${c}"/><circle cx="72" cy="26" r="12" fill="${c}"/><circle cx="24" cy="26" r="6" fill="#ffffff" opacity="0.28"/><circle cx="72" cy="26" r="6" fill="#ffffff" opacity="0.28"/><rect x="14" y="24" width="68" height="61" rx="29" fill="${c}"/>`,
  },
  {
    idx: 4,
    label: "爱心",
    scale: 0.84,
    dy: 4,
    body: (c) =>
      `<path d="M48 88 C 18 68 8 46 17 30 C 26 13 44 15 48 31 C 52 15 70 13 79 30 C 88 46 78 68 48 88 Z" fill="${c}"/>`,
  },
  {
    idx: 5,
    label: "花朵",
    scale: 0.86,
    dy: 2,
    body: (c) =>
      `<g fill="${c}"><circle cx="48" cy="17" r="15"/><circle cx="75" cy="32" r="15"/><circle cx="75" cy="64" r="15"/><circle cx="48" cy="79" r="15"/><circle cx="21" cy="64" r="15"/><circle cx="21" cy="32" r="15"/><circle cx="48" cy="48" r="23"/></g>`,
  },
  {
    idx: 6,
    label: "云朵",
    scale: 0.86,
    dy: 2,
    body: (c) =>
      `<path d="M27 78 C 12 78 7 61 20 54 C 18 37 37 28 47 39 C 55 22 80 27 78 47 C 93 50 92 78 76 78 Z" fill="${c}"/>`,
  },
  {
    idx: 7,
    label: "星星",
    scale: 0.72,
    dy: 5,
    body: (c) =>
      `<path d="M48 9 L59.8 34.8 L88 38 L67 58 L73.2 87 L48 72 L22.8 87 L29 58 L8 38 L36.2 34.8 Z" fill="${c}" stroke="${c}" stroke-width="7" stroke-linejoin="round"/>`,
  },
  {
    idx: 8,
    label: "水滴",
    scale: 0.84,
    dy: 7,
    body: (c) =>
      `<path d="M48 6 C 48 6 18 44 18 63 C 18 81 31 91 48 91 C 65 91 78 81 78 63 C 78 44 48 6 48 6 Z" fill="${c}"/>`,
  },
  {
    idx: 9,
    label: "小太阳",
    scale: 0.82,
    dy: 1,
    body: (c) =>
      `<g stroke="${c}" stroke-width="6" stroke-linecap="round"><line x1="48" y1="8" x2="48" y2="20"/><line x1="48" y1="80" x2="48" y2="92"/><line x1="8" y1="50" x2="20" y2="50"/><line x1="76" y1="50" x2="88" y2="50"/><line x1="20" y1="22" x2="29" y2="31"/><line x1="67" y1="69" x2="76" y2="78"/><line x1="76" y1="22" x2="67" y2="31"/><line x1="29" y1="69" x2="20" y2="78"/></g><circle cx="48" cy="50" r="25" fill="${c}"/>`,
  },
  {
    idx: 10,
    label: "皇冠",
    scale: 0.78,
    dy: -7,
    body: (c) =>
      `<path d="M17 68 L10 24 L32 42 L48 16 L64 42 L86 24 L79 68 Z" fill="${c}" stroke="${c}" stroke-width="5" stroke-linejoin="round"/><rect x="16" y="68" width="64" height="14" rx="6" fill="${c}"/><circle cx="10" cy="24" r="5" fill="${c}"/><circle cx="48" cy="16" r="5" fill="${c}"/><circle cx="86" cy="24" r="5" fill="${c}"/>`,
  },
];

export const CUE_MASCOT_FACES: Array<{ idx: number; label: string }> = [
  { idx: 1, label: "微笑" },
  { idx: 2, label: "开心" },
  { idx: 3, label: "眨眼" },
  { idx: 4, label: "星星眼" },
  { idx: 5, label: "圆眼" },
  { idx: 6, label: "吐舌" },
  { idx: 7, label: "猫嘴" },
  { idx: 8, label: "惊讶" },
  { idx: 9, label: "困困" },
  { idx: 10, label: "亲亲" },
];

export const CUE_MASCOT_COLORS: Array<{ color: string; label: string; official?: boolean }> = [
  { color: "#8c8c8c", label: "官方灰", official: true },
  { color: "#5f9fe8", label: "官方蓝", official: true },
  { color: "#db665a", label: "官方红", official: true },
  { color: "#efb63c", label: "官方黄", official: true },
  { color: "#aa7a64", label: "官方棕", official: true },
  { color: "#62d4a8", label: "薄荷" },
  { color: "#a78bfa", label: "薰衣草" },
  { color: "#ffa25c", label: "蜜桃" },
  { color: "#42c9c3", label: "青碧" },
];

function buildCueMascotFaceSvg(faceIdx: number): string {
  const dark = CUE_MASCOT_DARK;
  const white = CUE_MASCOT_WHITE;
  const rose = CUE_MASCOT_ROSE;
  const blush = `<circle cx="25.5" cy="60" r="4" fill="${rose}" opacity="0.35"/><circle cx="70.5" cy="60" r="4" fill="${rose}" opacity="0.35"/>`;
  let parts = "";
  if (faceIdx === 1) {
    parts = `<circle cx="36" cy="50" r="5.6" fill="${dark}"/><circle cx="60" cy="50" r="5.6" fill="${dark}"/><path d="M40 64 Q48 73 56 64" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/>`;
  } else if (faceIdx === 2) {
    parts = `<path d="M28 52 Q36 43 44 52" fill="none" stroke="${dark}" stroke-width="4.4" stroke-linecap="round"/><path d="M52 52 Q60 43 68 52" fill="none" stroke="${dark}" stroke-width="4.4" stroke-linecap="round"/><path d="M39 63 Q48 75 57 63 Z" fill="${rose}" stroke="${dark}" stroke-width="2.6" stroke-linejoin="round"/>`;
  } else if (faceIdx === 3) {
    parts = `<circle cx="36" cy="50" r="5.6" fill="${dark}"/><path d="M53 51 Q60 45 67 51" fill="none" stroke="${dark}" stroke-width="4.4" stroke-linecap="round"/><path d="M40 64 Q48 73 56 64" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/>`;
  } else if (faceIdx === 4) {
    parts = `<path d="M36 39 L38.9 47.1 L47 50 L38.9 52.9 L36 61 L33.1 52.9 L25 50 L33.1 47.1 Z" fill="${dark}"/><path d="M60 39 L62.9 47.1 L71 50 L62.9 52.9 L60 61 L57.1 52.9 L49 50 L57.1 47.1 Z" fill="${dark}"/><path d="M41 65 Q48 72 55 65" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/>`;
  } else if (faceIdx === 5) {
    parts = `<circle cx="35" cy="50" r="9.6" fill="${white}"/><circle cx="36.5" cy="50" r="5.6" fill="${dark}"/><circle cx="38.4" cy="48" r="1.9" fill="${white}"/><circle cx="61" cy="50" r="9.6" fill="${white}"/><circle cx="62.5" cy="50" r="5.6" fill="${dark}"/><circle cx="64.4" cy="48" r="1.9" fill="${white}"/><path d="M43 67 Q48 71 53 67" fill="none" stroke="${dark}" stroke-width="4" stroke-linecap="round"/>`;
  } else if (faceIdx === 6) {
    parts = `<circle cx="36" cy="50" r="5.6" fill="${dark}"/><circle cx="60" cy="50" r="5.6" fill="${dark}"/><path d="M40 63 Q48 69 56 63" fill="none" stroke="${dark}" stroke-width="4" stroke-linecap="round"/><path d="M44 67 Q48 78 52 67 Z" fill="${rose}" stroke="${dark}" stroke-width="1.8" stroke-linejoin="round"/>`;
  } else if (faceIdx === 7) {
    parts = `<circle cx="36" cy="50" r="5.6" fill="${dark}"/><circle cx="60" cy="50" r="5.6" fill="${dark}"/><path d="M40 63 Q44 69 48 63 Q52 69 56 63" fill="none" stroke="${dark}" stroke-width="3.8" stroke-linecap="round" stroke-linejoin="round"/>`;
  } else if (faceIdx === 8) {
    parts = `<circle cx="36" cy="49" r="6.4" fill="${dark}"/><circle cx="60" cy="49" r="6.4" fill="${dark}"/><ellipse cx="48" cy="68" rx="4.5" ry="6" fill="${dark}"/>`;
  } else if (faceIdx === 9) {
    parts = `<path d="M28 50 Q36 56 44 50" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/><path d="M52 50 Q60 56 68 50" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/><path d="M43 67 Q48 70 53 67" fill="none" stroke="${dark}" stroke-width="4" stroke-linecap="round"/>`;
  } else {
    parts = `<path d="M28 51 Q36 44 44 51" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/><path d="M52 51 Q60 44 68 51" fill="none" stroke="${dark}" stroke-width="4.2" stroke-linecap="round"/><path d="M48 73 C 42 69 39 63 43 60 C 46 58 48 60 48 62 C 48 60 50 58 53 60 C 57 63 54 69 48 73 Z" fill="${rose}" stroke="${dark}" stroke-width="1.4" stroke-linejoin="round"/>`;
  }
  return blush + parts;
}

export function buildCueMascotDataUrl(color: string, shapeIdx: number, faceIdx: number): string {
  const c = /^#[0-9a-fA-F]{3,8}$/.test(color) ? color : "#5f9fe8";
  const normIdx = (v: number): number => {
    const n = Number.isFinite(v) ? Math.trunc(v) : 1;
    return n <= 0 ? 1 : ((n - 1) % 10) + 1;
  };
  const sh = normIdx(shapeIdx);
  const fa = normIdx(faceIdx);
  const spec = CUE_MASCOT_SHAPES[sh - 1];
  const faceSvg = buildCueMascotFaceSvg(fa);
  const scale = spec.scale ?? 1;
  const dy = spec.dy ?? 0;
  const faceWrap =
    scale === 1 && dy === 0
      ? faceSvg
      : `<g transform="translate(48 ${52 + dy}) scale(${scale}) translate(-48 -52)">${faceSvg}</g>`;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96" width="96" height="96">${spec.body(c)}${faceWrap}</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

export function parseCueMascotComboPref(pref: string): { color: string; shape: number; face: number } | null {
  if (!pref.startsWith("mascot:")) return null;
  const parts = pref.split(":");
  if (parts.length !== 4) return null;
  const color = parts[1];
  const shape = Number(parts[2]);
  const face = Number(parts[3]);
  if (!/^#[0-9a-fA-F]{3,8}$/.test(color || "")) return null;
  if (!Number.isInteger(shape) || shape < 1 || shape > 10) return null;
  if (!Number.isInteger(face) || face < 1 || face > 10) return null;
  return { color, shape, face };
}

export function cueMascotComboPref(color: string, shape: number, face: number): string {
  return `mascot:${color}:${shape}:${face}`;
}

export function parseCueCharacterIcon(icon?: string | null): { color: string; shape: number; face: number } | null {
  const raw = (icon ?? "").trim();
  if (!raw) return null;
  if (/^https?:\/\//i.test(raw)) return null;
  const params = new URLSearchParams(raw.includes("=") ? raw : "");
  const bg = (params.get("background") || params.get("bg") || "").trim();
  const shapeRaw = Number(((params.get("shape") || "").match(/\d+/) || ["1"])[0]);
  const faceRaw = Number(((params.get("face") || "").match(/\d+/) || ["1"])[0]);
  if (!bg && !params.get("shape") && !params.get("face")) return null;
  return {
    color: /^#[0-9a-fA-F]{3,8}$/.test(bg) ? bg : "#8c8c8c",
    shape: Number.isFinite(shapeRaw) && shapeRaw >= 1 && shapeRaw <= 10 ? Math.trunc(shapeRaw) : 1,
    face: Number.isFinite(faceRaw) && faceRaw >= 1 && faceRaw <= 10 ? Math.trunc(faceRaw) : 1,
  };
}

export const CUE_MASCOT_PRESET_SPECS: Array<{ id: string; label: string; color: string; shape: number; face: number }> = [
  { id: "mascot-blue", label: "可爱蓝", color: "#5f9fe8", shape: 1, face: 1 },
  { id: "mascot-coral", label: "爱心红", color: "#db665a", shape: 4, face: 3 },
  { id: "mascot-brown", label: "暖棕熊", color: "#aa7a64", shape: 3, face: 1 },
  { id: "mascot-slate", label: "石板猫", color: "#8c8c8c", shape: 2, face: 4 },
  { id: "mascot-yellow", label: "太阳黄", color: "#efb63c", shape: 9, face: 2 },
  { id: "mascot-mint", label: "薄荷花", color: "#62d4a8", shape: 5, face: 6 },
  { id: "mascot-purple", label: "葡萄星", color: "#a78bfa", shape: 7, face: 4 },
  { id: "mascot-orange", label: "蜜桃滴", color: "#ffa25c", shape: 8, face: 2 },
  { id: "mascot-teal", label: "青碧云", color: "#42c9c3", shape: 6, face: 3 },
  { id: "mascot-crown", label: "皇冠金", color: "#efb63c", shape: 10, face: 10 },
  { id: "mascot-heart-yellow", label: "爱心黄", color: "#efb63c", shape: 4, face: 7 },
  { id: "mascot-cloud-purple", label: "云朵紫", color: "#a78bfa", shape: 6, face: 5 },
  { id: "mascot-cat-red", label: "猫耳红", color: "#db665a", shape: 2, face: 2 },
  { id: "mascot-star-blue", label: "星星蓝", color: "#5f9fe8", shape: 7, face: 4 },
  { id: "mascot-flower-peach", label: "花朵橙", color: "#ffa25c", shape: 5, face: 10 },
  { id: "mascot-sun-red", label: "太阳红", color: "#db665a", shape: 9, face: 3 },
];

export interface CueAvatarPreset {
  id: string;
  label: string;
  img?: string;
  emoji?: string;
  bg?: string;
}

/** v39.7：Cue 官方 logo 同款机器人头像（蓝 / 白底 / 暗夜 三款，纯 SVG data URL，随主题不丢图）。 */
export function buildCueBotAvatarDataUrl(bg: string, body: string, ink: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96" width="96" height="96">` +
    `<rect x="0" y="0" width="96" height="96" rx="22" fill="${bg}"/>` +
    `<rect x="36" y="18" width="24" height="16" rx="6" fill="${body}"/>` +
    `<rect x="10" y="46" width="14" height="20" rx="6" fill="${body}"/>` +
    `<rect x="72" y="46" width="14" height="20" rx="6" fill="${body}"/>` +
    `<rect x="22" y="28" width="52" height="54" rx="15" fill="${body}"/>` +
    `<ellipse cx="40" cy="55" rx="11" ry="12" fill="#ffffff"/>` +
    `<ellipse cx="40" cy="55" rx="5" ry="7" fill="${ink}"/>` +
    `<path d="M55 46 L67 55 L55 64" fill="none" stroke="${ink}" stroke-width="6.6" stroke-linecap="round" stroke-linejoin="round"/>` +
    `</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

/** v39.7：Cue 账号级头像预设在 localStorage 里的 key 前缀（与 Cue Agent 头像共用同一份 cueAvatarPrefs）。 */
export const CUE_ACCOUNT_AVATAR_PREFIX = "acct:";

export function cueAccountAvatarUid(uuid?: string | null): string {
  const u = (uuid ?? "").trim();
  return u ? `${CUE_ACCOUNT_AVATAR_PREFIX}${u}` : "";
}

export function lookupCueAccountAvatarPref(prefs: Record<string, string>, uuid?: string | null): string {
  const uid = cueAccountAvatarUid(uuid);
  return uid ? prefs[uid] ?? "" : "";
}

export const CUE_AVATAR_PRESETS: CueAvatarPreset[] = [
  { id: "cue", label: "Cue 官方", img: "/logos/cue.png" },
  { id: "cue-bot-blue", label: "官方蓝机器人", img: buildCueBotAvatarDataUrl("#ffffff", "#3d8bff", "#1f2430") },
  { id: "cue-bot-solid", label: "官方蓝底", img: buildCueBotAvatarDataUrl("#3d8bff", "#ffffff", "#1f2430") },
  { id: "cue-bot-dark", label: "官方暗夜", img: buildCueBotAvatarDataUrl("#1f2430", "#3d8bff", "#ffffff") },
  ...CUE_MASCOT_PRESET_SPECS.map((m) => ({
    id: m.id,
    label: m.label,
    img: buildCueMascotDataUrl(m.color, m.shape, m.face),
  })),
  { id: "blue-bot", label: "蓝机器人", emoji: "🤖", bg: "linear-gradient(135deg,#3b82f6,#1d4ed8)" },
  { id: "violet-brain", label: "紫思考", emoji: "🧠", bg: "linear-gradient(135deg,#8b5cf6,#5b21b6)" },
  { id: "teal-case", label: "青公文", emoji: "💼", bg: "linear-gradient(135deg,#14b8a6,#0f766e)" },
  { id: "amber-chart", label: "橙分析", emoji: "📊", bg: "linear-gradient(135deg,#f59e0b,#b45309)" },
  { id: "rose-pen", label: "玫文案", emoji: "✍️", bg: "linear-gradient(135deg,#ec4899,#be185d)" },
  { id: "cyan-code", label: "青代码", emoji: "💻", bg: "linear-gradient(135deg,#06b6d4,#0e7490)" },
  { id: "green-leaf", label: "绿叶子", emoji: "🌿", bg: "linear-gradient(135deg,#22c55e,#15803d)" },
  { id: "slate-star", label: "灰星标", emoji: "⭐", bg: "linear-gradient(135deg,#64748b,#334155)" },
];
const CUE_AVATAR_PREFS_KEY = "command-room.cueAgentAvatars.v1";
const CUE_AVATAR_DEFAULT_BGS = [
  "linear-gradient(135deg,#3b82f6,#1d4ed8)",
  "linear-gradient(135deg,#8b5cf6,#5b21b6)",
  "linear-gradient(135deg,#14b8a6,#0f766e)",
  "linear-gradient(135deg,#f59e0b,#b45309)",
  "linear-gradient(135deg,#ec4899,#be185d)",
  "linear-gradient(135deg,#06b6d4,#0e7490)",
  "linear-gradient(135deg,#22c55e,#15803d)",
];

export function loadCueAgentAvatarPrefs(): Record<string, string> {
  try {
    const raw = localStorage.getItem(CUE_AVATAR_PREFS_KEY);
    const parsed = raw ? JSON.parse(raw) : {};
    return parsed && typeof parsed === "object" ? (parsed as Record<string, string>) : {};
  } catch {
    return {};
  }
}

export function persistCueAgentAvatarPrefs(prefs: Record<string, string>): void {
  try {
    localStorage.setItem(CUE_AVATAR_PREFS_KEY, JSON.stringify(prefs));
  } catch {
    // ignore
  }
}

export function lookupCueAgentAvatarPref(prefs: Record<string, string>, agentUid?: string | null, agentName?: string | null): string {
  const uid = (agentUid ?? "").trim();
  const name = (agentName ?? "").trim();
  if (uid && prefs[uid]) return prefs[uid];
  if (name && prefs[`name:${name}`]) return prefs[`name:${name}`];
  return "";
}

export interface CueAvatarRender {
  kind: "img" | "emoji" | "initial";
  src?: string;
  emoji?: string;
  bg?: string;
  initial?: string;
}

/** v39.7：把一条头像预设字符串（img:dataUrl / mascot:color:shape:face / 预设 id）渲染成可展示的形态。 */
export function renderCueAvatarPref(pref: string): CueAvatarRender | null {
  if (!pref) return null;
  if (pref.startsWith("img:")) {
    return { kind: "img", src: pref.slice(4) };
  }
  const combo = parseCueMascotComboPref(pref);
  if (combo) return { kind: "img", src: buildCueMascotDataUrl(combo.color, combo.shape, combo.face) };
  const preset = CUE_AVATAR_PRESETS.find((p) => p.id === pref);
  if (preset) {
    if (preset.img) return { kind: "img", src: preset.img };
    return { kind: "emoji", emoji: preset.emoji ?? "", bg: preset.bg ?? "#3b82f6" };
  }
  return null;
}

/** v39.7：Cue 账号级头像（点击 Cue 账号头像更换后存于 cueAvatarPrefs[`acct:<uuid>`]）；未设置返回 null。 */
export function resolveCueAccountAvatar(prefs: Record<string, string>, accUuid?: string | null): CueAvatarRender | null {
  const pref = lookupCueAccountAvatarPref(prefs, accUuid);
  return pref ? renderCueAvatarPref(pref) : null;
}

export function resolveCueAgentAvatar(
  prefs: Record<string, string>,
  agentUid?: string | null,
  agentName?: string | null,
  isManus?: boolean,
  official?: { iconType?: string | null; icon?: string | null; avatarUrl?: string | null },
  /** v39.7：Cue 账号 uuid —— Agent 未单独设头像时回退到账号级头像（列表与聊天气泡保持一致）。 */
  accountUuid?: string | null
): CueAvatarRender {
  const name = (agentName ?? "").trim();
  const pref = lookupCueAgentAvatarPref(prefs, agentUid, name);
  const fromAgent = pref ? renderCueAvatarPref(pref) : null;
  if (fromAgent) return fromAgent;
  // v39.7：账号级头像（acct:<uuid>）优先于官方默认图标，保证「换了账号头像 → 气泡/列表同步变」。
  const fromAccount = resolveCueAccountAvatar(prefs, accountUuid);
  if (fromAccount) return fromAccount;
  const iconType = (official?.iconType ?? "").trim().toUpperCase();
  const iconRaw = (official?.icon ?? "").trim();
  if (iconType === "ICON_TYPE_CHARACTER") {
    const ch = parseCueCharacterIcon(iconRaw);
    if (ch) return { kind: "img", src: buildCueMascotDataUrl(ch.color, ch.shape, ch.face) };
  }
  if (iconType === "ICON_TYPE_URL" && /^https?:\/\//i.test(iconRaw)) {
    return { kind: "img", src: iconRaw };
  }
  const avatarUrl = (official?.avatarUrl ?? "").trim();
  if (/^https?:\/\//i.test(avatarUrl) || avatarUrl.startsWith("data:image/")) {
    return { kind: "img", src: avatarUrl };
  }
  if (isManus || name.toLowerCase() === "cue") return { kind: "img", src: "/logos/cue.png" };
  let hash = 0;
  for (let i = 0; i < name.length; i += 1) hash = (hash * 31 + name.charCodeAt(i)) >>> 0;
  return {
    kind: "initial",
    bg: CUE_AVATAR_DEFAULT_BGS[hash % CUE_AVATAR_DEFAULT_BGS.length],
    initial: Array.from(name)[0]?.toUpperCase() || "A",
  };
}

export function readImageFileAsAvatarDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const raw = String(reader.result || "");
      if (!raw.startsWith("data:image/")) {
        resolve(raw);
        return;
      }
      const img = new Image();
      img.onload = () => {
        try {
          const size = 96;
          const canvas = document.createElement("canvas");
          canvas.width = size;
          canvas.height = size;
          const ctx = canvas.getContext("2d");
          if (!ctx) {
            resolve(raw);
            return;
          }
          const side = Math.min(img.width, img.height);
          const sx = (img.width - side) / 2;
          const sy = (img.height - side) / 2;
          ctx.drawImage(img, sx, sy, side, side, 0, 0, size, size);
          resolve(canvas.toDataURL("image/png"));
        } catch {
          resolve(raw);
        }
      };
      img.onerror = () => resolve(raw);
      img.src = raw;
    };
    reader.onerror = () => reject(new Error("读取图片失败"));
    reader.readAsDataURL(file);
  });
}

// ---------- Cue open tabs (persisted per Cue account, same key as v31.x) ----------
export interface CueOpenTab {
  uid: string;
  name: string;
  isChannel: boolean;
}

function cueTabsStorageKey(pid: string, uuid: string): string {
  return `commandroom.cueTabs.v1:${pid}:${uuid}`;
}

export function readCueTabs(pid: string, uuid: string): CueOpenTab[] {
  try {
    const raw = window.localStorage.getItem(cueTabsStorageKey(pid, uuid));
    if (!raw) return [];
    const arr = JSON.parse(raw) as unknown;
    if (!Array.isArray(arr)) return [];
    const out: CueOpenTab[] = [];
    for (const item of arr) {
      if (!item || typeof item !== "object") continue;
      const rec = item as Record<string, unknown>;
      const uid = typeof rec.uid === "string" ? rec.uid.trim() : "";
      if (!uid || out.some((tab) => tab.uid === uid)) continue;
      const rawName = typeof rec.name === "string" ? rec.name.trim() : "";
      out.push({ uid, name: rawName || uid, isChannel: Boolean(rec.isChannel) });
    }
    return out;
  } catch {
    return [];
  }
}

export function writeCueTabs(pid: string, uuid: string, tabs: CueOpenTab[]): void {
  try {
    window.localStorage.setItem(cueTabsStorageKey(pid, uuid), JSON.stringify(tabs));
  } catch {
    // ignore
  }
}
