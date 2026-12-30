import { t } from "../i18n";

export function formatShortTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatChatDividerTime(ms: number): string {
  const d = new Date(ms);
  const now = new Date();
  const timeStr = formatShortTime(ms);
  const sameYear = d.getFullYear() === now.getFullYear();
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const targetStart = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const diffDays = Math.round((todayStart - targetStart) / 86_400_000);
  if (diffDays === 0) return timeStr;
  if (diffDays === 1) return t("昨天 {0}", timeStr);
  if (sameYear) return t("{0}月{1}日 {2}", d.getMonth() + 1, d.getDate(), timeStr);
  return t("{0}年{1}月{2}日 {3}", d.getFullYear(), d.getMonth() + 1, d.getDate(), timeStr);
}

export function shouldShowChatTimeDivider(prevMs: number | null, currMs: number): boolean {
  if (prevMs === null) return true;
  if (currMs - prevMs >= 5 * 60 * 1000) return true;
  const p = new Date(prevMs);
  const c = new Date(currMs);
  return (
    p.getFullYear() !== c.getFullYear() ||
    p.getMonth() !== c.getMonth() ||
    p.getDate() !== c.getDate()
  );
}

/**
 * v39.7.5：消息展示用「单调非递减时间戳」。
 * MessageList 的渲染顺序严格按消息数组（后端因果落库顺序）走，绝不按时间排序；
 * 即使某条回复的 createdAtMs 早于或等于触发它的用户提问（服务端时钟偏差 / 历史同步偏差），
 * 这里也会把展示时间镐在「不早于前一条」的位置，从而不会在回复与提问之间凭空插出一条分隔线、
 * 也不会让回复看起来“时间错乱地跑到提问上方”。
 */
export function monotonicMessageTimes(
  messages: ReadonlyArray<{ createdAtMs?: number | null }>,
  fallbackNow: number = Date.now()
): number[] {
  const out: number[] = new Array(messages.length);
  let prev = 0;
  for (let i = 0; i < messages.length; i += 1) {
    const raw = messages[i]?.createdAtMs;
    const base = typeof raw === "number" && Number.isFinite(raw) && raw > 0 ? raw : fallbackNow;
    const ts = base > prev ? base : prev;
    out[i] = ts;
    prev = ts;
  }
  return out;
}

export function formatLocalDateTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatFileBytes(bytes?: number | null): string {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function latestMessageTimestamp(messages?: Array<{ createdAtMs?: number }>): number {
  let max = 0;
  for (const m of messages ?? []) {
    if (m.createdAtMs && m.createdAtMs > max) max = m.createdAtMs;
  }
  return max;
}

export function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, v));
}

export function isImeComposingKeyEvent(ev: { isComposing?: boolean; keyCode?: number; nativeEvent?: { isComposing?: boolean; keyCode?: number } }): boolean {
  const src = ev.nativeEvent ?? ev;
  return Boolean(src.isComposing) || src.keyCode === 229;
}

export function readFileAsBase64(file: File): Promise<{ dataUrl: string; base64: string }> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const raw = String(reader.result || "");
      const base64 = raw.includes(",") ? raw.slice(raw.indexOf(",") + 1) : raw;
      resolve({ dataUrl: raw, base64 });
    };
    reader.onerror = () => reject(new Error("读取文件失败"));
    reader.readAsDataURL(file);
  });
}

export function isSafeExternalHttpUrl(raw: string): boolean {
  return /^https?:\/\//i.test(raw.trim());
}

export function detectProxyCountry(text: string): string {
  const s = (text ?? "").toUpperCase();
  const rules: Array<[string, RegExp]> = [
    ["香港", /香港|HONG\s*KONG|(?:^|[^A-Z])HK(?:[^A-Z]|$)/],
    ["台湾", /台湾|台灣|TAIWAN|(?:^|[^A-Z])TW(?:[^A-Z]|$)|台北/],
    ["澳门", /澳门|澳門|MACAU|(?:^|[^A-Z])MO(?:[^A-Z]|$)/],
    ["日本", /日本|JAPAN|(?:^|[^A-Z])JP(?:[^A-Z]|$)|东京|大阪|TOKYO|OSAKA/],
    ["新加坡", /新加坡|狮城|SINGAPORE|(?:^|[^A-Z])SG(?:[^A-Z]|$)/],
    ["韩国", /韩国|韓國|KOREA|(?:^|[^A-Z])KR(?:[^A-Z]|$)|首尔|SEOUL/],
    ["美国", /美国|美國|UNITED\s*STATES|(?:^|[^A-Z])US(?:[^A-Z]|$)|USA|洛杉矶|圣何塞|硅谷|纽约|西雅图|达拉斯|芝加哥|LOS\s*ANGELES|SAN\s*JOSE|SEATTLE|NEW\s*YORK|DALLAS|CHICAGO/],
    ["英国", /英国|英國|BRITAIN|ENGLAND|(?:^|[^A-Z])UK(?:[^A-Z]|$)|(?:^|[^A-Z])GB(?:[^A-Z]|$)|伦敦|LONDON/],
    ["德国", /德国|德國|GERMANY|(?:^|[^A-Z])DE(?:[^A-Z]|$)|法兰克福|FRANKFURT/],
    ["法国", /法国|法國|FRANCE|(?:^|[^A-Z])FR(?:[^A-Z]|$)|巴黎|PARIS/],
    ["荷兰", /荷兰|荷蘭|NETHERLANDS|(?:^|[^A-Z])NL(?:[^A-Z]|$)|阿姆斯特丹/],
    ["加拿大", /加拿大|CANADA|(?:^|[^A-Z])CA(?:[^A-Z]|$)|多伦多|温哥华|TORONTO|VANCOUVER/],
    ["澳大利亚", /澳大利亚|澳洲|AUSTRALIA|(?:^|[^A-Z])AU(?:[^A-Z]|$)|悉尼|SYDNEY/],
    ["俄罗斯", /俄罗斯|俄羅斯|RUSSIA|(?:^|[^A-Z])RU(?:[^A-Z]|$)|莫斯科/],
    ["印度", /印度|INDIA|(?:^|[^A-Z])IN(?:[^A-Z]|$)|孟买|MUMBAI/],
    ["土耳其", /土耳其|TURKEY|(?:^|[^A-Z])TR(?:[^A-Z]|$)|伊斯坦布尔/],
    ["迪拜", /迪拜|DUBAI|(?:^|[^A-Z])AE(?:[^A-Z]|$)|阿联酋/],
    ["马来西亚", /马来西亚|馬來西亞|MALAYSIA|(?:^|[^A-Z])MY(?:[^A-Z]|$)/],
    ["泰国", /泰国|泰國|THAILAND|(?:^|[^A-Z])TH(?:[^A-Z]|$)|曼谷/],
    ["越南", /越南|VIETNAM|(?:^|[^A-Z])VN(?:[^A-Z]|$)/],
    ["菲律宾", /菲律宾|PHILIPPINES|(?:^|[^A-Z])PH(?:[^A-Z]|$)/],
    ["印尼", /印尼|印度尼西亚|INDONESIA|(?:^|[^A-Z])ID(?:[^A-Z]|$)/],
    ["巴西", /巴西|BRAZIL|(?:^|[^A-Z])BR(?:[^A-Z]|$)/],
    ["阿根廷", /阿根廷|ARGENTINA|(?:^|[^A-Z])AR(?:[^A-Z]|$)/],
    ["南非", /南非|SOUTH\s*AFRICA|(?:^|[^A-Z])ZA(?:[^A-Z]|$)/],
    ["瑞士", /瑞士|SWITZERLAND|(?:^|[^A-Z])CH(?:[^A-Z]|$)/],
    ["瑞典", /瑞典|SWEDEN|(?:^|[^A-Z])SE(?:[^A-Z]|$)/],
    ["波兰", /波兰|POLAND|(?:^|[^A-Z])PL(?:[^A-Z]|$)/],
    ["意大利", /意大利|ITALY|(?:^|[^A-Z])IT(?:[^A-Z]|$)/],
    ["西班牙", /西班牙|SPAIN|(?:^|[^A-Z])ES(?:[^A-Z]|$)/],
    ["新西兰", /新西兰|NEW\s*ZEALAND|(?:^|[^A-Z])NZ(?:[^A-Z]|$)/],
    ["墨西哥", /墨西哥|MEXICO|(?:^|[^A-Z])MX(?:[^A-Z]|$)/],
    ["中国", /中国|中國|CHINA|回国|(?:^|[^A-Z])CN(?:[^A-Z]|$)/],
  ];
  for (const [name, re] of rules) {
    if (re.test(s)) return name;
  }
  return "";
}

export function shortRoutePillLabel(label: string, indexFallback?: number | null): string {
  const raw = (label ?? "").trim();
  if (!raw) return "";
  if (raw === "独立代理" || raw === "直连") return raw;
  let nodeName = "";
  if (raw.includes(" · ")) {
    nodeName = raw.slice(raw.lastIndexOf(" · ") + 3).trim();
  }
  nodeName = nodeName.split("|")[0].trim();
  if (!nodeName) {
    const poolName = raw.replace(/^代理池[:：]\s*/, "").trim();
    if (!poolName) return t("直连");
    return poolName.length > 8 ? `${poolName.slice(0, 8)}…` : poolName;
  }
  const country = detectProxyCountry(nodeName);
  let numStr = "";
  const digitMatch = nodeName.match(/(\d{1,3})(?!.*\d)/);
  if (digitMatch) {
    const n = Number(digitMatch[1]);
    if (n > 0) numStr = n < 100 ? String(n).padStart(2, "0") : String(n);
  }
  if (!numStr && indexFallback && indexFallback > 0) {
    numStr = indexFallback < 100 ? String(indexFallback).padStart(2, "0") : String(indexFallback);
  }
  if (country) return numStr ? `${country} ${numStr}` : country;
  if (numStr) return numStr;
  return nodeName.length > 10 ? `${nodeName.slice(0, 10)}…` : nodeName;
}
