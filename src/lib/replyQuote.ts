/**
 * v39.2：引用回复（Quote reply）+ 气泡选字/复制 的纯逻辑工具。
 *
 * - 引用的原文永远是「该气泡的完整纯文本（全文）」，绝不截断；输入框上方的预览条只做 CSS 省略显示。
 * - 只有用户主动点了「引用」才会把引用块拼进发送内容：`> [引用 <发送者>：<全文>]\n\n<用户回复>`。
 *   普通直聊（未引用）完全保持原文发送，零干扰。
 * - 发出后的消息内容仍是同一段文本（随聊天记录持久化/同步），界面渲染时由 parseQuotedContent 还原成
 *   紧凑引用卡片 + 回复正文。
 */

export interface QuotedMessage {
  /** 被引用消息的 id（群聊可顺手作为 replyToId 传给后端） */
  id: string;
  /** 被引用气泡的发送者显示名（对方昵称 / 群成员名 / 「我」） */
  sender: string;
  /** 被引用气泡的完整纯文本（全文，不截断） */
  text: string;
}

export interface ParsedQuotedContent {
  sender: string;
  text: string;
  /** 去掉引用块之后的用户回复正文 */
  rest: string;
}

const QUOTE_PREFIX = "> [引用 ";
const SENDER_SEP = "：";

/** 把被引用气泡的全文拼成发送给 AI 的文本：`> [引用 <发送者>：<全文>]\n\n<用户回复>`。 */
export function buildQuotedContent(quote: QuotedMessage, reply: string): string {
  const sender = (quote.sender ?? "").trim() || "对方";
  const normalized = (quote.text ?? "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const lines = normalized.split("\n");
  while (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
  const quotedLines = lines.map((line, i) => {
    const lead = i === 0 ? `${QUOTE_PREFIX}${sender}${SENDER_SEP}${line}` : `> ${line}`;
    return i === lines.length - 1 ? `${lead}]` : lead;
  });
  const quoteBlock = quotedLines.join("\n");
  const body = (reply ?? "").replace(/^\s+/, "");
  return body ? `${quoteBlock}\n\n${body}` : quoteBlock;
}

/** 从用户消息内容里解析开头的引用块（`> [引用 发送者：全文]`），还原出发送者 / 全文 / 回复正文。 */
export function parseQuotedContent(content: string): ParsedQuotedContent | null {
  if (!content) return null;
  const lines = content.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
  if (!lines[0]?.startsWith(QUOTE_PREFIX)) return null;
  const quoteLines: string[] = [];
  let i = 0;
  for (; i < lines.length; i += 1) {
    const line = lines[i];
    if (!line.startsWith(">")) break;
    quoteLines.push(line.replace(/^>\s?/, ""));
  }
  const joined = quoteLines.join("\n");
  if (!joined.startsWith("[引用 ") || !joined.endsWith("]")) return null;
  const inner = joined.slice("[引用 ".length, -1);
  const sep = inner.indexOf(SENDER_SEP);
  if (sep < 0) return null;
  const sender = inner.slice(0, sep).trim();
  const text = inner.slice(sep + 1);
  const rest = lines
    .slice(i)
    .join("\n")
    .replace(/^\n+/, "");
  return { sender, text, rest };
}

/** 把文本写入剪贴板（优先 navigator.clipboard，失败回退 execCommand('copy')）。 */
export async function copyTextToClipboard(text: string): Promise<boolean> {
  const value = text ?? "";
  if (!value) return false;
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch {
    // fall through to legacy path
  }
  try {
    if (typeof document === "undefined") return false;
    const ta = document.createElement("textarea");
    ta.value = value;
    ta.setAttribute("readonly", "1");
    ta.style.position = "fixed";
    ta.style.top = "-1000px";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.focus();
    ta.select();
    const ok = typeof document.execCommand === "function" ? document.execCommand("copy") : false;
    document.body.removeChild(ta);
    return Boolean(ok);
  } catch {
    return false;
  }
}

/**
 * 读取当前选区文本；只有选区落在 container 内（或未传 container）时才返回，否则返回空串。
 * 用于「气泡处于选中态时，复制优先复制选中的那段文字；无选区时复制气泡全文」。
 */
export function readSelectedTextIn(container: Element | null): string {
  try {
    const sel = typeof window !== "undefined" ? window.getSelection?.() : null;
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return "";
    const text = sel.toString();
    if (!text.trim()) return "";
    if (container) {
      const anchor = sel.anchorNode;
      const anchorEl =
        anchor && anchor.nodeType === 1 ? (anchor as Element) : anchor ? anchor.parentElement : null;
      if (!anchorEl || !container.contains(anchorEl)) return "";
    }
    return text;
  } catch {
    return "";
  }
}

/**
 * 把 el 的全部文本内容用 Range + window.getSelection() 直接选中（不弹窗、不清除选区）。
 * 气泡内「选择」按钮与 iOS 选字态都走这里。
 */
export function selectElementText(el: Element | null): boolean {
  if (!el) return false;
  try {
    const doc = el.ownerDocument ?? (typeof document !== "undefined" ? document : null);
    if (!doc) return false;
    const range = doc.createRange();
    range.selectNodeContents(el);
    const sel = doc.defaultView?.getSelection?.() ?? (typeof window !== "undefined" ? window.getSelection?.() : null);
    if (!sel) return false;
    sel.removeAllRanges();
    sel.addRange(range);
    return true;
  } catch {
    return false;
  }
}

/** 把浮层菜单坐标限制在视口内（自动防出屏边界裁切）。 */
export function clampMenuPosition(
  x: number,
  y: number,
  width: number,
  height: number,
  viewportWidth: number,
  viewportHeight: number,
  pad = 8
): { left: number; top: number } {
  const vw = viewportWidth > 0 ? viewportWidth : 360;
  const vh = viewportHeight > 0 ? viewportHeight : 640;
  const w = width > 0 ? width : 140;
  const h = height > 0 ? height : 124;
  const maxLeft = Math.max(pad, vw - w - pad);
  const maxTop = Math.max(pad, vh - h - pad);
  return {
    left: Math.round(Math.max(pad, Math.min(x, maxLeft))),
    top: Math.round(Math.max(pad, Math.min(y, maxTop))),
  };
}
