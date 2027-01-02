import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type {
  AccountRecord,
  CueAgentProfile,
  DirectApprovalRequest,
  GroupChatMessage,
  GroupMediaAttachment,
  ManagerSnapshot,
  ProviderInfo,
} from "../types";
import * as api from "../lib/ipc";
import { confirmAction, notifyInlineError, useStore } from "../lib/store";
import {
  getOrCreateMediaBlobUrl,
  lookupCachedMediaUrl,
  peekCachedMediaUrl,
  rememberCachedMediaUrl,
  releaseMediaBlobUrl,
  retainMediaBlobUrl,
  trimMediaCachesForChatSwitch,
  type HelmMediaDragPayload,
} from "../lib/media";
import { formatChatDividerTime, formatFileBytes, monotonicMessageTimes, shouldShowChatTimeDivider } from "../lib/format";
import { resolveCueAgentAvatar } from "../lib/cue";
import { localizeAccountAlias, resolveAccountAvatarUrl } from "../lib/quota";
import { renderMarkdown, stripInternalWidgetTags } from "../lib/markdown";

/** v39.7：旧版「已送达但拉取无回复」会落 error 文案，前端按中性「收到，主人」展示（新版本后端已直接落 Ok 回复）。 */
const DELIVERED_NO_REPLY_ERRORS = new Set([
  "Cue 未返回有效回复",
  "Hark 协议拉取回复超时，请稍后重试或切回网页会话",
  "Muse 原生协议暂未收到完整回复（可能服务端处理超时或长连接中断），请点击「同步回复」或稍后重试",
  "Dot 暂未返回有效回复，建议稍后重试",
  "Dot 聊天房间暂未返回回复，请稍后重试",
  "Gemini 未返回有效内容，请检查代理或重新导入 Cookie",
  "小豆未返回有效文本内容",
  "等待 Pickle 回复超时",
  "Pickle 实时流已断开",
]);
import { sanitizeDocSnippet } from "../lib/attachments";
import { IosSheet, ProviderLogo, SafeAvatarImg, Spinner } from "./common";
import { Icon } from "./Icons";
import {
  clampMenuPosition,
  copyTextToClipboard,
  parseQuotedContent,
  readSelectedTextIn,
  selectElementText,
  type QuotedMessage,
} from "../lib/replyQuote";
import { t, tBackend } from "../i18n";

export type { QuotedMessage };

// v39.7.1：单个打开的会话窗口首屏只取最近 30 条，往上滑自动每次再加载更早 30 条（绝不删历史）。
const CHAT_PAGE_SIZE = 30;

// v39.7.1：旧版（v39.3 之前）已入库的二进制附件乱码折叠——仅展示层把命中的超长二进制代码块
// 替换为一句简短提示；不改动消息原文 / 本地库数据，复制、引用仍按原文。
const LEGACY_BINARY_FENCE_EXTS = new Set(["docx", "doc", "xlsx", "xls", "pptx", "ppt", "zip", "rar", "7z", "pdf"]);
function foldLegacyBinaryGarbage(raw: string): string {
  if (!raw || raw.length < 400 || !raw.includes("```")) return raw;
  let changed = false;
  const out = raw.replace(/```([A-Za-z0-9_+-]{1,12})[^\n]*\n([\s\S]*?)(?:```|$)/g, (whole, ext: string, body: string) => {
    if (!LEGACY_BINARY_FENCE_EXTS.has(String(ext || "").toLowerCase())) return whole;
    if (body.length < 200) return whole;
    const controlHits = body.match(/[\u0000-\u0008\u000e-\u001f\ufffd]/g)?.length ?? 0;
    const looksBinary =
      controlHits > 20 ||
      /\ufffd{2,}/.test(body) ||
      (/PK/.test(body.slice(0, 80)) &&
        /\[Content_Types\]\.xml|word\/document\.xml|xl\/workbook\.xml|ppt\/presentation\.xml/.test(body));
    if (!looksBinary) return whole;
    changed = true;
    return "```text\n[旧版历史二进制附件乱码已折叠]\n```";
  });
  return changed ? out : raw;
}

// v39.7.2：用户发出的文件附件——发给 AI 的 prompt 仍保留自动拼接的正文（[附件: 文件名] + ```ext ...```），
// 但蓝色气泡展示层要剥掉这两段、只保留用户自己手打的文字，并为每个文件渲染一张干净的文件卡片
// （类型徽标 + 原始文件名 + 大小 + 下载按钮，样式复用 MediaView 的 .media-doc-card）。
export interface InlineAttachmentFile {
  name: string;
  ext: string;
  sizeBytes: number;
  body: string;
}

/** 剥离用户气泡里自动拼接的附件内联块，返回用户手打文字 + 解析出的附件列表（不改动消息原内容 / 发送 prompt）。 */
export function splitUserInlineAttachments(raw: string): { text: string; files: InlineAttachmentFile[] } {
  if (!raw || !/\[(?:附件|Attachment): /.test(raw)) return { text: raw, files: [] };
  const files: InlineAttachmentFile[] = [];
  const blockRe = /(?:^|\n{2,})\[(?:附件|Attachment): ([^\]\n]+)\]\n```([A-Za-z0-9_+-]*)\n([\s\S]*?)\n```(?=\n{2,}\[(?:附件|Attachment): |\s*$)/g;
  const text = raw
    .replace(blockRe, (_whole: string, name: string, ext: string, body: string) => {
      const cleanName = String(name ?? "").trim();
      const extFromName = cleanName.includes(".") ? cleanName.split(".").pop()!.toLowerCase() : "";
      const bodyText = body ?? "";
      const sizeBytes = new TextEncoder().encode(bodyText).length;
      files.push({
        name: cleanName || t("附件"),
        ext: String(ext || extFromName || "txt").toLowerCase(),
        sizeBytes,
        body: bodyText,
      });
      return "";
    })
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return { text, files };
}

function utf8ToBase64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function InlineFileCard({ file, providerId, accountUuid }: { file: InlineAttachmentFile; providerId: string; accountUuid: string }) {
  const [busy, setBusy] = useState(false);
  const badge = (file.ext || "FILE").toUpperCase().slice(0, 4) || "FILE";
  const sizeStr = formatFileBytes(file.sizeBytes);
  const download = async () => {
    if (busy) return;
    setBusy(true);
    try {
      // 文本附件发送时已内联进 prompt（本地库不单独存文件），下载时按原文重建 data URL 交给后端落盘。
      const url = `data:text/plain;charset=utf-8;base64,${utf8ToBase64(file.body)}`;
      await api.downloadMediaUrlToDownloads({
        url,
        suggestedName: file.name,
        providerId: providerId || null,
        accountUuid: accountUuid || null,
      });
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="media-doc-card" title={file.name}>
      <div className="media-doc-head">
        <span className="media-ext-badge">{badge}</span>
        <div className="media-doc-meta">
          <span className="media-doc-name" title={file.name}>
            {file.name}
          </span>
          {sizeStr ? <span className="media-doc-size">{sizeStr}</span> : null}
        </div>
        <button type="button" className="mini-btn" disabled={busy} onClick={() => void download()}>
          {t("下载")}
        </button>
      </div>
    </div>
  );
}

// v39.2：iOS 长按气泡判定（460ms；手指移动超过 9px 立即取消，不干扰正常上下滚动）
const LONG_PRESS_MS = 460;
const LONG_PRESS_MOVE_TOLERANCE = 9;
// v39.2：悬浮菜单的兜底尺寸（真实尺寸由 layout effect 量出来后再夹紧）
const MENU_FALLBACK_WIDTH = 132;
// v39.6.4：菜单新增「重发」一项，兜底高度 210 → 252（靠近底部时防止菜单顶出视口）
const MENU_FALLBACK_HEIGHT = 252;
// v39.2：对方（AI）消息的「已读」记录——会话打开查看即记为已读，持久化到本机 localStorage（最多保留 3000 条）
const READ_MSGS_STORAGE_KEY = "helm_read_msgs_v2";
const READ_MSGS_MAX = 3000;
function loadReadMsgKeys(): Set<string> {
  try {
    const raw = window.localStorage.getItem(READ_MSGS_STORAGE_KEY);
    if (!raw) return new Set();
    const arr = JSON.parse(raw);
    return new Set(Array.isArray(arr) ? arr.filter((x) => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}
function saveReadMsgKeys(keys: Set<string>): void {
  try {
    window.localStorage.setItem(READ_MSGS_STORAGE_KEY, JSON.stringify(Array.from(keys).slice(-READ_MSGS_MAX)));
  } catch {
    // ignore
  }
}

/** v39.2：气泡 选择 · 复制 · 引用 菜单的悬浮锚点。 */
export interface BubbleMenuPayload {
  id: string;
  sender: string;
  text: string;
  x: number;
  y: number;
  /** v39.6.4：仅自己发出的消息才带（有正文或带附件时），用于菜单里渲染「重发」。 */
  resendMsg?: GroupChatMessage;
}

// v33.2：拖出 Helm 窗口到 Windows 外部（桌面 / 资源管理器 / 微信 / 钉钉 / 网页上传框）——原生 OLE CF_HDROP 拖放。
// 纯远程外链（localPath 为空）不死等下载：先轻量提示「正在准备本地文件…」，后台拉进缓存，下好后即可秒拖。
async function startNativeDragOut(payload: HelmMediaDragPayload, name: string): Promise<void> {
  const cacheFile = (payload.localPath ?? "").trim() || lookupCachedMediaUrl(payload.url ?? "");
  if (!cacheFile) {
    notifyInlineError(t("正在准备本地文件…"));
    try {
      const res = await api.cacheMediaUrlToCache({
        url: payload.url,
        suggestedName: name || "附件",
        providerId: payload.providerId || null,
        accountUuid: payload.accountUuid || null,
      });
      rememberCachedMediaUrl(payload.url, res.filename);
      notifyInlineError(t("本地文件已准备好，现在可以直接拖到桌面 / 资源管理器 / 微信等"));
    } catch (err) {
      notifyInlineError(err);
    }
    return;
  }
  try {
    await api.startNativeFileDrag(cacheFile, name || null);
  } catch (err) {
    notifyInlineError(err);
  }
}

// ---------- media ----------
function fileExtBadge(m: GroupMediaAttachment): string {
  const name = m.name ?? "";
  const ext = name.includes(".") ? name.split(".").pop()!.toUpperCase().slice(0, 4) : "";
  if (ext) return ext;
  if (m.mimeType) {
    const sub = m.mimeType.split("/").pop() ?? "";
    return sub.slice(0, 4).toUpperCase() || "FILE";
  }
  return m.kind === "image" ? "IMG" : "FILE";
}

function MediaView({ item, providerId, accountUuid }: { item: GroupMediaAttachment; providerId: string; accountUuid: string }) {
  const isWindows = useStore((s) => s.snapshot?.platform === "windows");
  // v33.2：纯远程外链拉进本地缓存后记住映射，下一次直接命中本地缓存（秒拖 / 秒挂附件）。
  const localPath = item.localPath?.trim() || lookupCachedMediaUrl(item.url);
  const [src, setSrc] = useState<string>(() => (localPath ? peekCachedMediaUrl(localPath) ?? "" : item.url));
  const [lightbox, setLightbox] = useState(false);
  const broken = item.url.includes("/device-attachments/attachment:") || item.url.startsWith("attachment:");
  const suppressClickRef = useRef(false);
  const dragStateRef = useRef<{ startX: number; startY: number; active: boolean; pointerId: number } | null>(null);
  // v35.2：拖拽期间挂在 window 上的 pointermove/up/cancel 监听，在组件卸载时兜底清理（切账号 / 关分屏不泄漏）。
  const dragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!localPath) return;
    // v35.2：挂载期间 +1 引用，卸载时 -1（引用计数防 LRU 提前 revoke 正在显示的图片）。
    retainMediaBlobUrl(localPath);
    if (peekCachedMediaUrl(localPath)) {
      setSrc(peekCachedMediaUrl(localPath)!);
      return () => releaseMediaBlobUrl(localPath);
    }
    let alive = true;
    void getOrCreateMediaBlobUrl(localPath)
      .then((url) => {
        if (alive) setSrc(url);
      })
      .catch(() => {});
    return () => {
      alive = false;
      releaseMediaBlobUrl(localPath);
    };
  }, [localPath]);

  if (broken && !localPath) return null;
  const name = item.name?.trim() || t("附件");
  const download = async () => {
    try {
      if (localPath) await api.saveCachedMediaToDownloads(localPath, name);
      else if (/^https?:\/\//i.test(item.url) || item.url.startsWith("data:")) {
        await api.downloadMediaUrlToDownloads({
          url: item.url,
          suggestedName: name,
          providerId: providerId || null,
          accountUuid: accountUuid || null,
        });
      }
    } catch (err) {
      notifyInlineError(err);
    }
  };

  // v33.2：指针式拖拽——软件内拖到任意协议聊天 / 群聊输入框松手挂为待发送附件；
  // 拖出 Helm 窗口外（Windows）则交接给原生 OLE DoDragDrop 文件拖放。
  const buildDragPayload = (): HelmMediaDragPayload => ({
    localPath,
    url: item.url,
    name,
    mimeType: item.mimeType ?? "",
    kind: item.kind,
    providerId,
    accountUuid,
  });
  const handlePointerDown = (ev: React.PointerEvent<HTMLElement>) => {
    if (ev.button !== 0) return;
    const tgt = ev.target as HTMLElement;
    if (tgt.closest("button, a, input, textarea, video, audio")) return;
    suppressClickRef.current = false;
    const el = ev.currentTarget;
    const st = { startX: ev.clientX, startY: ev.clientY, active: false, pointerId: ev.pointerId };
    dragStateRef.current = st;
    const clearHighlight = () => {
      document.querySelectorAll<HTMLElement>(".composer.drag-over").forEach((x) => x.classList.remove("drag-over"));
    };
    const finish = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      clearHighlight();
      document.body.classList.remove("helm-media-dragging");
      try {
        el.releasePointerCapture(st.pointerId);
      } catch {
        // ignore
      }
      dragStateRef.current = null;
      dragCleanupRef.current = null;
    };
    dragCleanupRef.current = finish;
    const onMove = (e: PointerEvent) => {
      const cur = dragStateRef.current;
      if (!cur || e.pointerId !== cur.pointerId) return;
      if (!cur.active) {
        if (Math.hypot(e.clientX - cur.startX, e.clientY - cur.startY) < 6) return;
        cur.active = true;
        suppressClickRef.current = true;
        try {
          el.setPointerCapture(cur.pointerId);
        } catch {
          // ignore
        }
        document.body.classList.add("helm-media-dragging");
      }
      const outside =
        e.clientX < 0 || e.clientY < 0 || e.clientX > window.innerWidth || e.clientY > window.innerHeight;
      if (outside) {
        const payload = buildDragPayload();
        finish();
        suppressClickRef.current = true;
        if (isWindows) void startNativeDragOut(payload, name);
        return;
      }
      const under = document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>("[data-helm-composer]");
      document.querySelectorAll<HTMLElement>(".composer.drag-over").forEach((x) => {
        if (x !== under) x.classList.remove("drag-over");
      });
      if (under) under.classList.add("drag-over");
    };
    const onUp = (e: PointerEvent) => {
      const cur = dragStateRef.current;
      if (!cur || e.pointerId !== cur.pointerId) return;
      const wasActive = cur.active;
      const under = wasActive
        ? document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>("[data-helm-composer]")
        : null;
      finish();
      if (under) {
        under.dispatchEvent(new CustomEvent("helm-attach-media", { detail: buildDragPayload() }));
      }
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };
  const suppressImgClick = () => {
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      return true;
    }
    return false;
  };

  if (item.kind === "image") {
    return (
      <div
        className="media-thumb-wrap media-drag-source"
        onPointerDown={handlePointerDown}
        onDragStart={(ev) => ev.preventDefault()}
        title={t("拖到输入框可作附件；Windows 下拖出窗口可拖到桌面 / 聊天软件")}
      >
        {src ? (
          <img
            className="media-img"
            src={src}
            loading="lazy"
            decoding="async"
            alt={name}
            draggable={false}
            onClick={() => {
              if (suppressImgClick()) return;
              setLightbox(true);
            }}
          />
        ) : (
          <div className="media-img-placeholder">
            <Spinner size={12} />
          </div>
        )}
        <button type="button" className="mini-btn media-dl" onClick={() => void download()}>
          {t("下载")}
        </button>
        {lightbox && src ? (
          <div className="media-lightbox" onClick={() => setLightbox(false)}>
            <img src={src} alt={name} decoding="async" draggable={false} />
            <div className="media-lightbox-bar" onClick={(ev) => ev.stopPropagation()}>
              <span>{name}</span>
              <button type="button" className="btn sm" onClick={() => void download()}>
                {t("下载")}
              </button>
              <button type="button" className="btn sm" onClick={() => setLightbox(false)}>
                {t("关闭")}
              </button>
            </div>
          </div>
        ) : null}
      </div>
    );
  }
  if (item.kind === "video") {
    return (
      <div className="media-video-wrap media-drag-source" onPointerDown={handlePointerDown} onDragStart={(ev) => ev.preventDefault()}>
        {src ? <video className="media-video" src={src} controls preload="metadata" /> : <Spinner size={12} />}
        <button type="button" className="mini-btn" onClick={() => void download()}>
          {t("下载")}
        </button>
      </div>
    );
  }
  if (item.kind === "audio") {
    return (
      <div className="media-audio-wrap media-drag-source" onPointerDown={handlePointerDown} onDragStart={(ev) => ev.preventDefault()}>
        {src ? <audio className="media-audio" src={src} controls preload="metadata" /> : <Spinner size={12} />}
        <button type="button" className="mini-btn" onClick={() => void download()}>
          {t("下载")}
        </button>
      </div>
    );
  }
  const sizeStr = formatFileBytes(item.sizeBytes);
  // v39.3：清洗二进制乱码摘要——PDF/DOCX/XLSX/PPTX/ZIP 等二进制文件或含 U+FFFD/控制字符的预览直接返回 ""，
  // 不渲染 .media-doc-snippet（单聊 + 群聊 + 历史消息 + 实时消息，Windows + iOS 双端共用）。
  const snippet = sanitizeDocSnippet(item, item.textPreview);
  return (
    <div
      className="media-doc-card media-drag-source"
      onPointerDown={handlePointerDown}
      onDragStart={(ev) => ev.preventDefault()}
      title={t("拖到输入框可作附件；Windows 下拖出窗口可拖到桌面 / 聊天软件")}
    >
      <div className="media-doc-head">
        <span className="media-ext-badge">{fileExtBadge(item)}</span>
        <div className="media-doc-meta">
          <span className="media-doc-name" title={name}>
            {name}
          </span>
          {sizeStr ? <span className="media-doc-size">{sizeStr}</span> : null}
        </div>
        <button type="button" className="mini-btn" onClick={() => void download()}>
          {t("下载")}
        </button>
      </div>
      {snippet ? <div className="media-doc-snippet">{snippet}</div> : null}
    </div>
  );
}

// ---------- v36.1：群聊成员身份（实际回复成员的备注名 + 头像 + 平台徽标） ----------
export interface GroupMemberView {
  key: string;
  name: string;
  avatarUrl: string;
  providerId: string;
  providerShort: string;
  initial: string;
}

// ---------- single message bubble ----------
interface BubbleProps {
  msg: GroupChatMessage;
  providerId: string;
  accountUuid: string;
  variant: "direct" | "group";
  displayName: string;
  avatar: React.ReactNode;
  cueAgents?: CueAgentProfile[];
  cueActiveAgent?: CueAgentProfile;
  /** v36.1：群聊里实际回复的成员（账号备注名 + 头像 + 平台徽标） */
  member?: GroupMemberView;
  compact?: boolean;
  onCancel?: (msgId: string) => void;
  onRetry?: (msgId: string) => void;
  onApproval?: (msgId: string, decision: string, inputText?: string | null) => void;
  onSyncGroupReply?: (msgId: string) => void;
  onResend?: (msg: GroupChatMessage) => void;
  approvalBusy?: boolean;
  /** v39.2：iOS 端（无悬停、禁用常显按钮，长按气泡出菜单） */
  ios?: boolean;
  /** v39.2：iOS 点「选择」后该气泡进入选字态（可拖拽水滴 + 轻量「复制选中」） */
  selecting?: boolean;
  /** v39.2：电脑右击气泡 / iOS 长按气泡 → 弹出 选择 · 复制 · 引用 */
  onOpenMenu?: (payload: BubbleMenuPayload) => void;
  /** v39.2：悬停快捷「引用」 / 引用回复 */
  onQuickQuote?: (quote: QuotedMessage) => void;
  /** v39.2：轻提示（已复制） */
  onToast?: (message: string) => void;
  /** v39.2：退出 iOS 选字态 */
  onExitSelect?: () => void;
  /** v39.2：对方（AI）消息是否已读（会话打开查看后记为已读，气泡左下角淡入「已读」） */
  read?: boolean;
  /** v39.2：iOS 点击气泡 / 长按出菜单时，该条消息的「已读」临时淡入显示 */
  readRevealed?: boolean;
  /** v39.2：iOS 点击气泡切换「已读」显示 */
  onRevealRead?: (msgId: string) => void;
  /** v39.7（第 13 项）：聊天多选模式——每条消息左侧出现圆圈勾选框，点击整条切换勾选 */
  multiMode?: boolean;
  multiChecked?: boolean;
  onToggleMulti?: (msgId: string) => void;
}

const MessageBubble = React.memo(function MessageBubble({
  msg,
  providerId,
  accountUuid,
  variant,
  displayName,
  avatar,
  cueAgents,
  cueActiveAgent,
  member,
  compact,
  onCancel,
  onRetry,
  onApproval,
  onSyncGroupReply,
  onResend,
  approvalBusy,
  ios,
  selecting,
  onOpenMenu,
  onQuickQuote,
  onToast,
  onExitSelect,
  read,
  readRevealed,
  onRevealRead,
  multiMode,
  multiChecked,
  onToggleMulti,
}: BubbleProps) {
  const cueAvatarPrefs = useStore((s) => s.cueAvatarPrefs);
  const [approvalText, setApprovalText] = useState("");
  const [copied, setCopied] = useState(false);
  const bubbleRef = useRef<HTMLDivElement | null>(null);
  // v39.2：iOS 长按气泡判定状态（460ms 计时；移动 > 9px 取消；松手后短时间内吞掉误触 click）
  const pressRef = useRef<{ timer: number | null; x: number; y: number; fired: boolean; suppressUntil: number }>({
    timer: null,
    x: 0,
    y: 0,
    fired: false,
    suppressUntil: 0,
  });
  const clearPressTimer = () => {
    if (pressRef.current.timer != null) {
      window.clearTimeout(pressRef.current.timer);
      pressRef.current.timer = null;
    }
  };
  useEffect(() => () => clearPressTimer(), []);

  const isUser = msg.role === "user";
  const rawContent = msg.content ?? "";
  const displayContent = providerId === "muse" ? stripInternalWidgetTags(rawContent) : rawContent;
  // v39.2：气泡完整纯文本（复制 / 引用全文都用它，绝不截断）
  const fullText = (isUser ? rawContent : displayContent).trim();
  // v39.2：自己发出的带引用消息（`> [引用 发送者：全文]\n\n回复`）在气泡内显示紧凑引用卡片 + 回复正文
  const parsedQuote = isUser ? parseQuotedContent(rawContent) : null;

  const isCue = providerId === "cue";
  const isManualStop = msg.status === "error" && ["已手动停止生成", "已停止生成"].includes((msg.error ?? "").trim());
  // v39.7：全协议统一——服务端已接收消息但拉取回复为空/超时的历史旧记录（后端现在直接落「收到，主人」，
  // 这里兼容旧数据）：不标红「发送失败」，中性显示「收到，主人」。
  const isDeliveredNoReply = msg.status === "error" && DELIVERED_NO_REPLY_ERRORS.has((msg.error ?? "").trim());
  const isError = msg.status === "error" && !isManualStop && !isDeliveredNoReply;
  const isCueGroupChat = isCue && Boolean(cueActiveAgent?.isChannel);

  // v39.2：气泡发送者 / 全文（user 分支与 assistant 分支各自在 return 前写入 sender）
  const bubbleSenderRef = useRef("");
  const bubbleText = isUser ? fullText : displayContent.trim();
  const bubbleTextRef = useRef(bubbleText);
  bubbleTextRef.current = bubbleText;

  // v39.6.4：仅自己发出的消息才允许从气泡菜单「重发」（有正文或带附件时）；对方灰色气泡不带 resendMsg。
  const canResendThis = isUser && Boolean(onResend) && (Boolean(fullText) || (msg.media?.length ?? 0) > 0);
  const canOpenMenu = Boolean(bubbleTextRef.current) || canResendThis;

  const openBubbleMenu = (x: number, y: number) => {
    const text = bubbleTextRef.current;
    if (!text && !canResendThis) return;
    clearPressTimer();
    onOpenMenu?.({
      id: msg.id,
      sender: bubbleSenderRef.current || displayName || "AI",
      text,
      x,
      y,
      resendMsg: canResendThis ? msg : undefined,
    });
  };

  // v39.2：电脑右击气泡 → 同款菜单；iOS 选字态下放行系统原生选词/「拷贝」菜单
  const handleContextMenu = (ev: React.MouseEvent) => {
    if (!canOpenMenu) return;
    if (multiMode) {
      ev.preventDefault();
      ev.stopPropagation();
      return;
    }
    if (ios) {
      if (selecting) return;
      ev.preventDefault();
      ev.stopPropagation();
      return;
    }
    ev.preventDefault();
    ev.stopPropagation();
    openBubbleMenu(ev.clientX, ev.clientY);
  };

  // v39.2：iOS 长按气泡 460ms 弹菜单；手指移动超过 9px 立即取消，不干扰正常上下滑动
  const handleTouchStart = (ev: React.TouchEvent) => {
    if (multiMode) return;
    if (!ios || selecting || !canOpenMenu) return;
    const t0 = ev.touches?.[0];
    if (!t0) return;
    clearPressTimer();
    const st = pressRef.current;
    st.x = t0.clientX;
    st.y = t0.clientY;
    st.fired = false;
    st.timer = window.setTimeout(() => {
      st.timer = null;
      st.fired = true;
      st.suppressUntil = Date.now() + 600;
      openBubbleMenu(st.x, st.y);
    }, LONG_PRESS_MS);
  };
  const handleTouchMove = (ev: React.TouchEvent) => {
    if (!ios) return;
    const st = pressRef.current;
    if (st.timer == null) return;
    const t0 = ev.touches?.[0];
    if (!t0) return;
    if (Math.hypot(t0.clientX - st.x, t0.clientY - st.y) > LONG_PRESS_MOVE_TOLERANCE) clearPressTimer();
  };
  const handleTouchEnd = (ev: React.TouchEvent) => {
    if (!ios) return;
    const st = pressRef.current;
    const fired = st.fired;
    clearPressTimer();
    st.fired = false;
    if (fired) {
      // 长按已弹出菜单：吞掉松手后的误触 click / 系统菜单
      try {
        ev.preventDefault();
      } catch {
        // passive listener
      }
      ev.stopPropagation();
    }
  };
  const handleTouchCancel = () => {
    clearPressTimer();
    pressRef.current.fired = false;
  };
  const handleClickCapture = (ev: React.MouseEvent) => {
    const st = pressRef.current;
    if (st.suppressUntil && Date.now() < st.suppressUntil) {
      ev.stopPropagation();
      ev.preventDefault();
    }
  };
  // v39.2：iOS 点击气泡 → 切换该条消息的「已读」淡入显示（再点一次 / 点空白隐藏）
  const handleBubbleClick = () => {
    if (!ios || selecting) return;
    onRevealRead?.(msg.id);
  };

  // v39.2：悬停快捷「引用」（引用全文，不截断）
  const quoteThis = () => {
    const text = bubbleTextRef.current;
    if (!text) return;
    onQuickQuote?.({
      id: msg.id,
      sender: bubbleSenderRef.current || displayName || "AI",
      text,
    });
  };
  // v39.2：iOS 选字态轻量「复制选中」——有选区就复制选中的那段，没有就复制气泡全文
  const copySelection = () => {
    const selected = readSelectedTextIn(bubbleRef.current);
    void copyTextToClipboard(selected || bubbleTextRef.current).then((ok) => {
      if (ok) onToast?.(t("已复制"));
    });
  };

  if (isUser) {
    bubbleSenderRef.current = t("我");
    const media = msg.media ?? [];
    // v39.7.2：仅展示层剥离自动拼接的附件内联块（[附件: 文件名] + ```ext ...```），保留用户手打的文字；
    // 原消息内容 / 复制引用 / 重发仍用原文，发给 AI 的附件正文不受影响。
    const userDisplaySource = parsedQuote ? parsedQuote.rest : rawContent;
    const { text: userDisplayText, files: inlineUserFiles } = splitUserInlineAttachments(userDisplaySource);
    // v39.2：我方消息状态常显在气泡右下角——发送中… / 已读（确认送达后）。
    // v39.7.2：乐观上屏的气泡（status=done）不再常挂「发送中…」——消息已上屏即视为已提交，等对方回复由对方气泡的思考/输入态提示表达。
    const statusHtml =
      msg.status === "sending" || msg.status === "queued" ? (
        <span className="msg-user-status sending">{t("发送中…")}</span>
      ) : msg.status === "done" ? (
        <span className={`msg-user-status done${readRevealed ? " revealed" : ""}`}>{t("已读")}</span>
      ) : null;
    const copy = () => {
      void copyTextToClipboard(fullText).then((ok) => {
        if (!ok) return;
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1200);
        onToast?.(t("已复制"));
      });
    };
    const hasBubble = Boolean(userDisplayText) || media.length > 0 || inlineUserFiles.length > 0 || Boolean(parsedQuote);
    const showHoverBtns = !ios && (Boolean(fullText) || Boolean(onResend && (fullText || media.length > 0)));
    return (
      <div
        className={`msg-row user ${compact ? "compact" : ""} ${multiMode ? "multi" : ""}`.trim()}
        data-msg-id={msg.id}
        onClickCapture={
          multiMode
            ? (ev) => {
                ev.preventDefault();
                ev.stopPropagation();
                onToggleMulti?.(msg.id);
              }
            : undefined
        }
      >
        {multiMode ? (
          <span className={`msg-check ${multiChecked ? "checked" : ""}`.trim()} aria-hidden="true">
            {multiChecked ? <Icon name="check" size={12} strokeWidth={3} /> : null}
          </span>
        ) : null}
        <div className="msg-user-col">
          {hasBubble ? (
            <div
              ref={bubbleRef}
              className={`bubble user${ios && selecting ? " selecting" : ""}`}
              onContextMenu={handleContextMenu}
              onTouchStart={handleTouchStart}
              onTouchMove={handleTouchMove}
              onTouchEnd={handleTouchEnd}
              onTouchCancel={handleTouchCancel}
              onClickCapture={handleClickCapture}
              onClick={handleBubbleClick}
            >
              {media.length > 0 || inlineUserFiles.length > 0 ? (
                <div className="msg-media">
                  {media.map((m, i) => (
                    <MediaView key={i} item={m} providerId={providerId} accountUuid={accountUuid} />
                  ))}
                  {inlineUserFiles.map((f, i) => (
                    <InlineFileCard key={`inline-${i}`} file={f} providerId={providerId} accountUuid={accountUuid} />
                  ))}
                </div>
              ) : null}
              {parsedQuote ? (
                <div className="msg-quote-card" title={t("引用回复")}>
                  <div className="msg-quote-sender">{parsedQuote.sender}</div>
                  <div className="msg-quote-text">{parsedQuote.text}</div>
                </div>
              ) : null}
              {userDisplayText ? (
                <div className="msg-text">{renderMarkdown(foldLegacyBinaryGarbage(userDisplayText))}</div>
              ) : null}
            </div>
          ) : null}
          {ios && selecting ? (
            <div className="msg-select-bar" role="toolbar">
              <button type="button" className="msg-select-btn primary" onClick={copySelection}>
                {t("复制选中")}
              </button>
              <button type="button" className="msg-select-btn" onClick={() => onExitSelect?.()}>
                {t("完成")}
              </button>
            </div>
          ) : null}
          {showHoverBtns || statusHtml ? (
            <div className="msg-actions user">
              {showHoverBtns ? (
                <span className="msg-hover-btns">
                  {fullText ? (
                    <button type="button" className="mini-link" onClick={quoteThis}>
                      {t("引用")}
                    </button>
                  ) : null}
                  {fullText ? (
                    <button type="button" className="mini-link" onClick={copy}>
                      {copied ? t("已复制") : t("复制")}
                    </button>
                  ) : null}
                  {onResend && (fullText || media.length > 0) ? (
                    <button type="button" className="mini-link" onClick={() => onResend(msg)}>
                      {t("重发")}
                    </button>
                  ) : null}
                </span>
              ) : null}
              {statusHtml}
            </div>
          ) : null}
        </div>
        <span className="user-avatar">{t("我")}</span>
      </div>
    );
  }

  // assistant bubble
  const rawSender = (msg.senderName ?? "").trim();
  const looksLikeRawId = /^[0-9a-f-]{4,40}$/i.test(rawSender) && /\d/.test(rawSender);
  const senderClean = rawSender && !looksLikeRawId && !rawSender.includes("@") && rawSender !== displayName ? rawSender : "";
  const senderProfile = senderClean && cueAgents ? cueAgents.find((a) => a.name === senderClean) : undefined;
  let senderLabel = displayName;
  if (isCue) {
    if (cueActiveAgent?.isChannel) senderLabel = senderClean || cueActiveAgent.name || displayName;
    else if (senderClean && senderProfile && cueActiveAgent && senderProfile.agentUid !== cueActiveAgent.agentUid) senderLabel = senderClean;
    else if (cueActiveAgent?.name) senderLabel = cueActiveAgent.name;
    else if (senderClean) senderLabel = senderClean;
  }

  let bubbleAvatar = avatar;
  if (isCue) {
    const prof =
      senderProfile ??
      cueAgents?.find((a) => a.name === senderLabel) ??
      (cueActiveAgent && cueActiveAgent.name === senderLabel ? cueActiveAgent : undefined);
    const av = resolveCueAgentAvatar(cueAvatarPrefs, prof?.agentUid, senderLabel, prof?.isManus, prof);
    bubbleAvatar =
      av.kind === "img" ? (
        <SafeAvatarImg
          src={av.src ?? ""}
          className="msg-avatar-img"
          fallback={
            <span className="msg-avatar-initial" style={{ background: "#9aa0a6" }}>
              {Array.from(senderLabel.trim())[0]?.toUpperCase() || "A"}
            </span>
          }
        />
      ) : av.kind === "emoji" ? (
        <span className="msg-avatar-emoji" style={{ background: av.bg }}>
          {av.emoji}
        </span>
      ) : (
        <span className="msg-avatar-initial" style={{ background: av.bg }}>
          {av.initial}
        </span>
      );
  } else if (variant === "group") {
    // v36.1：群聊 AI 回复显示实际回复成员（账号备注名 + 对应头像 + 平台徽标），不再一律显示群名。
    if (member) {
      senderLabel = member.name;
      bubbleAvatar = (
        <span className="msg-member-avatar">
          {member.avatarUrl ? (
            <SafeAvatarImg
              src={member.avatarUrl}
              className="msg-avatar-img"
              fallback={
                <span className="msg-avatar-initial" style={{ background: "var(--accent)" }}>
                  {member.initial}
                </span>
              }
            />
          ) : (
            <span className="msg-avatar-initial" style={{ background: "var(--accent)" }}>
              {member.initial}
            </span>
          )}
          <span className="msg-member-badge">
            <ProviderLogo
              provider={{ id: member.providerId, shortName: member.providerShort } as ProviderInfo}
              size={11}
            />
          </span>
        </span>
      );
    } else if (senderClean) {
      senderLabel = senderClean;
    }
  }

  bubbleSenderRef.current = senderLabel;
  if (
    isCue &&
    msg.role !== "user" &&
    msg.status === "done" &&
    !msg.content.trim() &&
    (msg.media?.length ?? 0) === 0
  ) {
    return null;
  }
  if (
    isCueGroupChat &&
    !msg.content.trim() &&
    (msg.media?.length ?? 0) === 0 &&
    (msg.status === "sending" || msg.status === "streaming" || isManualStop || isDeliveredNoReply)
  ) {
    return null;
  }

  const isGroup = variant === "group";
  const media = msg.media ?? [];
  const isSending = msg.status === "sending" || msg.status === "streaming" || msg.status === "queued";
  const statusPill =
    msg.status === "sending" ? (
      <span className="msg-pill sending">{t("思考中…")}</span>
    ) : msg.status === "streaming" ? (
      <span className="msg-pill streaming">{t("输入中…")}</span>
    ) : msg.status === "queued" ? (
      <span className="msg-pill sending">{t("排队中…")}</span>
    ) : msg.status === "waiting_approval" ? (
      <span className="msg-pill warn">{t("待授权确认")}</span>
    ) : msg.status === "needs_auth" ? (
      <span className="msg-pill warn">{t("需重新授权")}</span>
    ) : isError ? (
      <span className="msg-pill err">{t("发送失败")}</span>
    ) : null;

  const copy = () => {
    void copyTextToClipboard(fullText).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
      onToast?.(t("已复制"));
    });
  };

  const approval = msg.status === "waiting_approval" && msg.pendingApproval ? msg.pendingApproval : null;
  // v39.2：对方（AI）气泡左下角「已读」——消息已完成、有正文、且已被会话打开查看（已读集合）；
  // 电脑悬停该条消息才淡入，iOS 点击气泡 / 长按菜单时才淡入（.revealed）。
  const assistantStatusHtml =
    read && msg.status === "done" && bubbleText ? (
      <span className={`msg-read-status done${readRevealed ? " revealed" : ""}`}>{t("已读")}</span>
    ) : null;

  return (
    <div
      className={`msg-row assistant ${compact ? "compact" : ""} ${multiMode ? "multi" : ""}`.trim()}
      data-msg-id={msg.id}
      onClickCapture={
        multiMode
          ? (ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              onToggleMulti?.(msg.id);
            }
          : undefined
      }
    >
      {multiMode ? (
        <span className={`msg-check ${multiChecked ? "checked" : ""}`.trim()} aria-hidden="true">
          {multiChecked ? <Icon name="check" size={12} strokeWidth={3} /> : null}
        </span>
      ) : null}
      <div className={`msg-avatar ${isCue ? "cue" : ""}`}>{bubbleAvatar}</div>
      <div className="msg-main">
        <div className="msg-meta">
          <span className="msg-sender">{senderLabel}</span>
          {statusPill}
          {isSending && onCancel ? (
            <button type="button" className="mini-link" onClick={() => onCancel(msg.id)}>
              {t("停止")}
            </button>
          ) : null}
          {msg.status === "error" && isGroup && onSyncGroupReply && msg.sender ? (
            <button type="button" className="mini-link" onClick={() => onSyncGroupReply(msg.id)}>
              {t("同步结果")}
            </button>
          ) : null}
        </div>
        <div
          ref={bubbleRef}
          className={`bubble assistant ${isError || msg.status === "needs_auth" ? "has-error" : ""}${ios && selecting ? " selecting" : ""}`}
          onContextMenu={handleContextMenu}
          onTouchStart={handleTouchStart}
          onTouchMove={handleTouchMove}
          onTouchEnd={handleTouchEnd}
          onTouchCancel={handleTouchCancel}
          onClickCapture={handleClickCapture}
          onClick={handleBubbleClick}
        >
          {displayContent.trim() ? <div className="msg-text">{renderMarkdown(foldLegacyBinaryGarbage(displayContent))}</div> : null}
          {media.length > 0 ? (
            <div className="msg-media">
              {media.map((m, i) => (
                <MediaView key={i} item={m} providerId={providerId} accountUuid={accountUuid} />
              ))}
            </div>
          ) : null}
          {!displayContent.trim() && media.length === 0 ? (
            isDeliveredNoReply ? (
              <div className="msg-text">{t("收到，主人")}</div>
            ) : isManualStop ? (
              <div className="msg-text neutral">{t("已停止生成")}</div>
            ) : msg.status === "sending" ? (
              <div className="msg-text pending">{t("已建立连接，正在思考…")}</div>
            ) : msg.status === "streaming" ? (
              <div className="msg-text pending">{t("正在输入回复内容…")}</div>
            ) : msg.status === "queued" ? (
              <div className="msg-text pending">{t("排队等待回复…")}</div>
            ) : null
          ) : null}

          {approval ? (
            <div className="approval-card">
              <div className="approval-title">{t("需要授权确认")}</div>
              <div className="approval-summary">{approval.summary}</div>
              {approval.inputMode === "text" || approval.inputMode === "password" ? (
                <input
                  type={approval.inputMode === "password" ? "password" : "text"}
                  className="input approval-input"
                  placeholder={approval.inputPlaceholder ?? t("请输入授权内容")}
                  value={approvalText}
                  onChange={(ev) => setApprovalText(ev.target.value)}
                />
              ) : null}
              <div className="approval-actions">
                {approval.options.map((opt) => (
                  <button
                    key={opt.decision}
                    type="button"
                    className={`btn sm ${opt.destructive ? "danger" : "primary"}`}
                    disabled={approvalBusy}
                    onClick={() => onApproval?.(msg.id, opt.decision, approvalText || null)}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
            </div>
          ) : null}

          {isError || msg.status === "needs_auth" ? (
            <div className="msg-error-box">
              {msg.error ? <span>{tBackend(msg.error)}</span> : null}
              {onRetry ? (
                <button type="button" className="btn sm" disabled={approvalBusy} onClick={() => onRetry(msg.id)}>
                  {t("重试")}
                </button>
              ) : null}
            </div>
          ) : null}
        </div>
        {ios && selecting ? (
          <div className="msg-select-bar" role="toolbar">
            <button type="button" className="msg-select-btn primary" onClick={copySelection}>
              {t("复制选中")}
            </button>
            <button type="button" className="msg-select-btn" onClick={() => onExitSelect?.()}>
              {t("完成")}
            </button>
          </div>
        ) : null}
        {(!ios && bubbleText) || assistantStatusHtml ? (
          <div className="msg-actions assistant">
            {!ios && bubbleText ? (
              <span className="msg-hover-btns">
                <button type="button" className="mini-link" onClick={quoteThis}>
                  {t("引用")}
                </button>
                <button type="button" className="mini-link" onClick={copy}>
                  {copied ? t("已复制") : t("复制")}
                </button>
              </span>
            ) : null}
            {assistantStatusHtml}
          </div>
        ) : null}
      </div>
    </div>
  );
});

// ---------- memoized row (v35.5) ----------
// 后端每次快照都会重建消息对象（JSON 反序列化），因此按字段比较：消息内容 / 状态 / 媒体 / 审批未变的
// 已定稿历史消息行直接跳过重绘；流式中只有正文增长的末条消息会重绘，避免全列表掉帧。
interface MessageRowProps {
  msg: GroupChatMessage;
  showDivider: boolean;
  /** v39.7.5：展示用单调时间戳（防止回复时间戳早于/等于提问时间时时间分隔线倒挂）。 */
  dividerMs: number;
  providerId: string;
  accountUuid: string;
  variant: "direct" | "group";
  displayName: string;
  avatar: React.ReactNode;
  cueAgents?: CueAgentProfile[];
  cueActiveAgent?: CueAgentProfile;
  member?: GroupMemberView;
  compact?: boolean;
  onCancel?: (msgId: string) => void;
  onRetry?: (msgId: string) => void;
  onApproval?: (msgId: string, decision: string, inputText?: string | null) => void;
  onSyncGroupReply?: (msgId: string) => void;
  onResend?: (msg: GroupChatMessage) => void;
  approvalBusy?: boolean;
  ios?: boolean;
  selecting?: boolean;
  onOpenMenu?: (payload: BubbleMenuPayload) => void;
  onQuickQuote?: (quote: QuotedMessage) => void;
  onToast?: (message: string) => void;
  onExitSelect?: () => void;
  read?: boolean;
  readRevealed?: boolean;
  onRevealRead?: (msgId: string) => void;
  /** v39.7（第 13 项）：多选模式 / 该条是否勾选 / 切换勾选 */
  multiMode?: boolean;
  multiChecked?: boolean;
  onToggleMulti?: (msgId: string) => void;
}

function sameApproval(a: DirectApprovalRequest, b: DirectApprovalRequest): boolean {
  if (a === b) return true;
  if (
    a.provider !== b.provider ||
    a.approvalId !== b.approvalId ||
    (a.conversationId ?? "") !== (b.conversationId ?? "") ||
    (a.dispatchId ?? "") !== (b.dispatchId ?? "") ||
    (a.displayHint ?? "") !== (b.displayHint ?? "") ||
    (a.messageRevision ?? -1) !== (b.messageRevision ?? -1) ||
    (a.inputMode ?? "") !== (b.inputMode ?? "") ||
    (a.inputPlaceholder ?? "") !== (b.inputPlaceholder ?? "") ||
    a.summary !== b.summary ||
    (a.options?.length ?? 0) !== (b.options?.length ?? 0)
  ) {
    return false;
  }
  const oa = a.options ?? [];
  const ob = b.options ?? [];
  for (let i = 0; i < oa.length; i += 1) {
    if (
      oa[i].label !== ob[i].label ||
      oa[i].decision !== ob[i].decision ||
      Boolean(oa[i].destructive) !== Boolean(ob[i].destructive)
    ) {
      return false;
    }
  }
  return true;
}

/** v39.7：Cue Agent 列表的轻量内容签名（替代 JSON.stringify 整数组，避免每次 render 序列化大对象）。 */
function cueAgentsSignature(list?: CueAgentProfile[]): string {
  if (!list) return "";
  let out = "";
  for (const a of list) {
    out += `${a.agentUid}|${a.sessionUid}|${a.name}|${a.isManus ? 1 : 0}|${a.isChannel ? 1 : 0}|${a.isCustom ? 1 : 0}|${a.iconType ?? ""}|${a.icon ?? ""}|${a.avatarUrl ?? ""}|${a.description ?? ""}|${a.rolePrompt ?? ""};`;
  }
  return out;
}

function cueAgentSignature(a?: CueAgentProfile | null): string {
  if (!a) return "";
  return `${a.agentUid}|${a.sessionUid}|${a.name}|${a.isManus ? 1 : 0}|${a.isChannel ? 1 : 0}|${a.isCustom ? 1 : 0}|${a.iconType ?? ""}|${a.icon ?? ""}|${a.avatarUrl ?? ""}|${a.description ?? ""}|${a.rolePrompt ?? ""}`;
}

function sameMessage(a: GroupChatMessage, b: GroupChatMessage): boolean {
  if (a === b) return true;
  if (
    a.id !== b.id ||
    a.role !== b.role ||
    a.content !== b.content ||
    a.status !== b.status ||
    (a.error ?? null) !== (b.error ?? null) ||
    (a.senderName ?? "") !== (b.senderName ?? "") ||
    a.createdAtMs !== b.createdAtMs ||
    (a.media?.length ?? 0) !== (b.media?.length ?? 0)
  ) {
    return false;
  }
  if (a.media && b.media && a.media.length > 0) {
    for (let i = 0; i < a.media.length; i += 1) {
      const ma = a.media[i];
      const mb = b.media[i];
      if (
        ma.kind !== mb.kind ||
        ma.url !== mb.url ||
        (ma.name ?? "") !== (mb.name ?? "") ||
        (ma.mimeType ?? "") !== (mb.mimeType ?? "") ||
        (ma.localPath ?? "") !== (mb.localPath ?? "") ||
        (ma.sizeBytes ?? null) !== (mb.sizeBytes ?? null)
      ) {
        return false;
      }
    }
  }
  const pa = a.pendingApproval ?? null;
  const pb = b.pendingApproval ?? null;
  if ((pa === null) !== (pb === null)) return false;
  if (pa && pb && !sameApproval(pa, pb)) return false;
  return true;
}

const MessageRow = React.memo(
  function MessageRow({
    msg,
    showDivider,
    dividerMs,
    providerId,
    accountUuid,
    variant,
    displayName,
    avatar,
    cueAgents,
    cueActiveAgent,
    member,
    compact,
    onCancel,
    onRetry,
    onApproval,
    onSyncGroupReply,
    onResend,
    approvalBusy,
    ios,
    selecting,
    onOpenMenu,
    onQuickQuote,
    onToast,
    onExitSelect,
    read,
    readRevealed,
    onRevealRead,
    multiMode,
    multiChecked,
    onToggleMulti,
  }: MessageRowProps) {
    return (
      <React.Fragment>
        {showDivider ? (
          <div className="chat-time-divider">
            <span>{formatChatDividerTime(dividerMs)}</span>
          </div>
        ) : null}
        <MessageBubble
          msg={msg}
          providerId={providerId}
          accountUuid={accountUuid}
          variant={variant}
          displayName={displayName}
          avatar={avatar}
          cueAgents={cueAgents}
          cueActiveAgent={cueActiveAgent}
          member={member}
          compact={compact}
          onCancel={onCancel}
          onRetry={onRetry}
          onApproval={onApproval}
          onSyncGroupReply={onSyncGroupReply}
          onResend={onResend}
          approvalBusy={approvalBusy}
          ios={ios}
          selecting={selecting}
          onOpenMenu={onOpenMenu}
          onQuickQuote={onQuickQuote}
          onToast={onToast}
          onExitSelect={onExitSelect}
          read={read}
          readRevealed={readRevealed}
          onRevealRead={onRevealRead}
          multiMode={multiMode}
          multiChecked={multiChecked}
          onToggleMulti={onToggleMulti}
        />
      </React.Fragment>
    );
  },
  (prev, next) =>
    prev.showDivider === next.showDivider &&
    prev.dividerMs === next.dividerMs &&
    prev.providerId === next.providerId &&
    prev.accountUuid === next.accountUuid &&
    prev.variant === next.variant &&
    prev.displayName === next.displayName &&
    prev.avatar === next.avatar &&
    prev.cueAgents === next.cueAgents &&
    prev.cueActiveAgent === next.cueActiveAgent &&
    prev.member === next.member &&
    prev.compact === next.compact &&
    prev.onCancel === next.onCancel &&
    prev.onRetry === next.onRetry &&
    prev.onApproval === next.onApproval &&
    prev.onSyncGroupReply === next.onSyncGroupReply &&
    prev.onResend === next.onResend &&
    prev.approvalBusy === next.approvalBusy &&
    prev.ios === next.ios &&
    prev.selecting === next.selecting &&
    prev.onOpenMenu === next.onOpenMenu &&
    prev.onQuickQuote === next.onQuickQuote &&
    prev.onToast === next.onToast &&
    prev.onExitSelect === next.onExitSelect &&
    prev.read === next.read &&
    prev.readRevealed === next.readRevealed &&
    prev.onRevealRead === next.onRevealRead &&
    prev.multiMode === next.multiMode &&
    prev.multiChecked === next.multiChecked &&
    prev.onToggleMulti === next.onToggleMulti &&
    sameMessage(prev.msg, next.msg)
);

// ---------- message list ----------
export interface MessageListProps {
  snapshot: ManagerSnapshot;
  owner: string;
  messages: GroupChatMessage[];
  historyStart: number;
  providerId: string;
  accountUuid: string;
  variant: "direct" | "group";
  displayName: string;
  avatar: React.ReactNode;
  cueAgents?: CueAgentProfile[];
  cueActiveAgent?: CueAgentProfile;
  searchQuery?: string;
  typingRow?: React.ReactNode;
  compact?: boolean;
  emptyTitle?: string;
  emptyDesc?: string;
  onCancel?: (msgId: string) => void;
  onRetry?: (msgId: string) => void;
  onApproval?: (msgId: string, decision: string, inputText?: string | null) => void;
  onSyncGroupReply?: (msgId: string) => void;
  onResend?: (msg: GroupChatMessage) => void;
  approvalBusy?: boolean;
  /** v39.2：选中某条气泡「引用回复」（引用全文，不截断） */
  onQuote?: (quote: QuotedMessage) => void;
  /** v39.7（第 13 项）：删除消息（单条或多选）——父组件调后端并刷新快照 */
  onDeleteMessages?: (ids: string[]) => void | Promise<void>;
}

export function MessageList({
  snapshot,
  owner,
  messages,
  historyStart,
  providerId,
  accountUuid,
  variant,
  displayName,
  avatar,
  cueAgents,
  cueActiveAgent,
  searchQuery = "",
  typingRow,
  compact,
  emptyTitle,
  emptyDesc,
  onCancel,
  onRetry,
  onApproval,
  onSyncGroupReply,
  onResend,
  approvalBusy,
  onQuote,
  onDeleteMessages,
}: MessageListProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [visibleLimit, setVisibleLimit] = useState(CHAT_PAGE_SIZE);
  const [older, setOlder] = useState<GroupChatMessage[]>([]);
  const [olderCursor, setOlderCursor] = useState<number>(historyStart);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const ownerRef = useRef(owner);
  // v39.7.5：群聊成员头像视图缓存（切会话时清空）
  const memberCacheRef = useRef(new Map<string, GroupMemberView>());
  const atBottomRef = useRef(true);
  const prevCountRef = useRef(0);
  const prevTailRef = useRef("");
  // v39.7.1：往上滚到顶部自动加载更早 30 条——用 ref 指向最新的 loadOlder，避免 onScroll 闭包拿到旧状态。
  const loadOlderRef = useRef<() => void>(() => {});
  // v39.7.1：会话切换 / 新消息到达后的「短窗口补帧贴底」——期间若用户主动上滚会立即取消。
  const ownerForPinRef = useRef(owner);
  const lastScrollTopRef = useRef(0);
  const pinUntilRef = useRef(0);

  const isIos = snapshot.platform === "ios";
  // v39.2：气泡菜单（选择 · 复制 · 引用）与 iOS 选字态——全部是 MessageList 本地状态，绝不重建 ManagerSnapshot。
  const [menu, setMenu] = useState<BubbleMenuPayload | null>(null);
  const [menuPos, setMenuPos] = useState<{ left: number; top: number }>({ left: 0, top: 0 });
  const [selectingId, setSelectingId] = useState<string | null>(null);
  // v39.7（第 13 项）：微信风删消息 / 多选（multiIds 勾选集合；pendingDelete 仅 iOS 顶层确认表用）
  const [multiMode, setMultiMode] = useState(false);
  const [multiIds, setMultiIds] = useState<Set<string>>(new Set());
  const [pendingDelete, setPendingDelete] = useState<string[] | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [toast, setToast] = useState("");
  // v39.2：iOS 端「已读」默认不显示，点击气泡或长按出菜单时才淡入该条消息的已读（点空白 / 再点自动隐藏）
  const [readRevealId, setReadRevealId] = useState<string | null>(null);
  const toggleReadReveal = useCallback((msgId: string) => {
    setReadRevealId((cur) => (cur === msgId ? null : msgId));
  }, []);
  // v39.2：双方「已读」回执——对方消息在当前会话打开查看后记为已读（持久化）
  const [readKeys, setReadKeys] = useState<Set<string>>(() => loadReadMsgKeys());
  useEffect(() => {
    const next = new Set(readKeys);
    let added = false;
    for (const m of messages) {
      if (m.role === "user") continue;
      if (m.status !== "done") continue;
      if (!(m.content ?? "").trim()) continue;
      const key = `${owner}|${m.id}`;
      if (!next.has(key)) {
        next.add(key);
        added = true;
      }
    }
    if (added) {
      setReadKeys(next);
      saveReadMsgKeys(next);
    }
  }, [messages, owner, readKeys]);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const showToast = useCallback((message: string) => {
    setToast(message);
    if (toastTimerRef.current != null) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      toastTimerRef.current = null;
      setToast("");
    }, 1400);
  }, []);
  useEffect(
    () => () => {
      if (toastTimerRef.current != null) window.clearTimeout(toastTimerRef.current);
    },
    []
  );

  const openMenu = useCallback(
    (payload: BubbleMenuPayload) => {
      if (multiMode) return;
      setSelectingId(null);
      // v39.2：iOS 长按弹出菜单的同时，淡入显示该条消息的「已读」
      if (isIos) setReadRevealId(payload.id);
      const vw = typeof window !== "undefined" ? window.innerWidth : 0;
      const vh = typeof window !== "undefined" ? window.innerHeight : 0;
      setMenuPos(clampMenuPosition(payload.x, payload.y, MENU_FALLBACK_WIDTH, MENU_FALLBACK_HEIGHT, vw, vh));
      setMenu(payload);
    },
    [isIos, multiMode]
  );
  const exitSelect = useCallback(() => setSelectingId(null), []);

  // 菜单真实尺寸量出来后再夹紧一次，自动防出屏边界裁切
  useLayoutEffect(() => {
    if (!menu) return;
    const el = menuRef.current;
    const w = el?.offsetWidth || MENU_FALLBACK_WIDTH;
    const h = el?.offsetHeight || MENU_FALLBACK_HEIGHT;
    const pos = clampMenuPosition(menu.x, menu.y, w, h, window.innerWidth, window.innerHeight);
    setMenuPos((cur) => (cur.left === pos.left && cur.top === pos.top ? cur : pos));
  }, [menu]);

  // 点外部 / Esc 关闭菜单（绝不触碰当前选区）
  useEffect(() => {
    if (!menu) return;
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") setMenu(null);
    };
    const onDown = (ev: Event) => {
      const el = menuRef.current;
      const target = ev.target;
      if (el && target instanceof Node && el.contains(target)) return;
      setMenu(null);
    };
    window.addEventListener("keydown", onKey);
    document.addEventListener("mousedown", onDown, true);
    document.addEventListener("touchstart", onDown, true);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("mousedown", onDown, true);
      document.removeEventListener("touchstart", onDown, true);
    };
  }, [menu]);

  // iOS 选字态：点选字气泡以外的地方退出选字态
  useEffect(() => {
    if (!selectingId) return;
    const onDown = (ev: Event) => {
      const target = ev.target;
      if (target instanceof Element && target.closest(".msg-select-bar")) return;
      const root = scrollRef.current;
      if (!root || !(target instanceof Node)) {
        setSelectingId(null);
        return;
      }
      const rows = Array.from(root.querySelectorAll<HTMLElement>(".msg-row"));
      const row = rows.find((r) => r.getAttribute("data-msg-id") === selectingId);
      if (row && row.contains(target)) return;
      setSelectingId(null);
    };
    document.addEventListener("mousedown", onDown, true);
    document.addEventListener("touchstart", onDown, true);
    return () => {
      document.removeEventListener("mousedown", onDown, true);
      document.removeEventListener("touchstart", onDown, true);
    };
  }, [selectingId]);

  // v39.2：iOS「已读」临时淡入——点空白（或除该条气泡/菜单/选字条以外的地方）自动隐藏；点同一条气泡由气泡 onClick 切换
  useEffect(() => {
    if (!isIos || !readRevealId) return;
    const onDown = (ev: Event) => {
      const target = ev.target;
      if (!(target instanceof Element)) {
        setReadRevealId(null);
        return;
      }
      if (target.closest(".msg-menu, .msg-select-bar")) return;
      const root = scrollRef.current;
      if (root) {
        const rows = Array.from(root.querySelectorAll<HTMLElement>(".msg-row"));
        const row = rows.find((r) => r.getAttribute("data-msg-id") === readRevealId);
        if (row && row.contains(target)) return;
      }
      setReadRevealId(null);
    };
    document.addEventListener("mousedown", onDown, true);
    document.addEventListener("touchstart", onDown, true);
    return () => {
      document.removeEventListener("mousedown", onDown, true);
      document.removeEventListener("touchstart", onDown, true);
    };
  }, [isIos, readRevealId]);

  // reset pagination when switching chat / topic
  // v39.7.1：改为 useLayoutEffect——必须比下面的贴底 useLayoutEffect 先执行，切会话（含 Hark 首次进入）时先把
  // atBottomRef 重置为 true，首帧才能稳稳滚到最底部最新消息（原先 useEffect 晚一拍，刚切过去会停在半中间）。
  useLayoutEffect(() => {
    if (ownerRef.current !== owner) {
      ownerRef.current = owner;
      setVisibleLimit(CHAT_PAGE_SIZE);
      setOlder([]);
      setOlderCursor(historyStart);
      atBottomRef.current = true;
      prevCountRef.current = 0;
      prevTailRef.current = "";
      pinUntilRef.current = Date.now() + 900;
      lastScrollTopRef.current = 0;
      setMenu(null);
      setSelectingId(null);
      setReadRevealId(null);
      setMultiMode(false);
      setMultiIds(new Set());
      setPendingDelete(null);
      // v39.7.5：切走会话 → 释放旧会话的 older 历史引用与不再需要的媒体预览缓存（引用中的图片不破坏）。
      memberCacheRef.current.clear();
      trimMediaCachesForChatSwitch();
    } else {
      setOlderCursor((cur) => (cur > historyStart ? cur : historyStart));
    }
  }, [owner, historyStart]);

  // v35.5：快照每次反序列化都会重建 cueAgents / cueActiveAgent 数组与对象；按内容签名稳定引用，
  // 让 React.memo 的历史消息行在流式刷新时真正跳过重绘。
  // v39.7：改用轻量字段拼接签名（不再 JSON.stringify 大对象）。
  const cueAgentsSig = cueAgentsSignature(cueAgents);
  const cueAgentsStable = useMemo(() => cueAgents, [cueAgentsSig]);
  const cueActiveSig = cueAgentSignature(cueActiveAgent);
  const cueActiveStable = useMemo(() => cueActiveAgent, [cueActiveSig]);

  // v36.1：群聊里按每条消息的 sender（providerId + uuid）解析实际回复成员；按内容签名缓存稳定引用，
  // 让 React.memo 的历史消息行在流式刷新时跳过重绘。
  const memberFor = (msg: GroupChatMessage): GroupMemberView | undefined => {
    if (variant !== "group") return undefined;
    const sender = msg.sender;
    if (!sender) return undefined;
    const acc = snapshot.accounts.find((a) => a.providerId === sender.providerId && a.uuid === sender.uuid);
    const prov = snapshot.providers.find((p) => p.id === sender.providerId);
    const name = acc ? localizeAccountAlias(acc.alias) : (msg.senderName || sender.uuid.slice(0, 6));
    // v39.7：群聊成员头像单元格只显示账号自身头像/首字母（Cue 头像改为每个 Agent 独立，不再有账号级覆盖）。
    const avatarUrl = acc ? (resolveAccountAvatarUrl(acc) ?? "") : "";
    const providerShort = prov?.shortName ?? sender.providerId;
    const initial = Array.from(name.trim())[0]?.toUpperCase() || "AI";
    const key = `${sender.providerId}|${sender.uuid}|${name}|${providerShort}|${initial}|${avatarUrl}`;
    const cache = memberCacheRef.current;
    const hit = cache.get(key);
    if (hit) return hit;
    const view: GroupMemberView = {
      key,
      name,
      avatarUrl,
      providerId: sender.providerId,
      providerShort,
      initial,
    };
    cache.set(key, view);
    return view;
  };

  const q = searchQuery.trim().toLowerCase();
  const filtered = useMemo(() => {
    if (!q) return messages;
    return messages.filter((m) => m.content.toLowerCase().includes(q) || (m.senderName ?? "").toLowerCase().includes(q));
  }, [messages, q]);

  const windowed = useMemo(() => {
    if (q) return { history: older, visible: filtered, hiddenOlder: 0 };
    const combined = [...older, ...filtered];
    const hidden = Math.max(0, combined.length - visibleLimit);
    return { history: [], visible: combined.slice(hidden), hiddenOlder: hidden };
  }, [older, filtered, visibleLimit, q]);

  const remainingOlder = (q ? 0 : windowed.hiddenOlder) + (q ? 0 : olderCursor);

  // scroll handling（v35.5：把最后一条消息正文长度 / 状态变化纳入顺滑贴底——流式输出时持续跟随）
  const tailMsg = filtered.length > 0 ? filtered[filtered.length - 1] : null;
  const tailLen = tailMsg ? (tailMsg.content?.length ?? 0) : 0;
  const tailStatus = tailMsg?.status ?? "";
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const ownerChanged = ownerForPinRef.current !== owner;
    ownerForPinRef.current = owner;
    const prevCount = prevCountRef.current;
    prevCountRef.current = filtered.length;
    const tailId = tailMsg?.id ?? "";
    const tailKey = `${tailId}:${tailLen}:${tailStatus}`;
    const prevTail = prevTailRef.current;
    prevTailRef.current = tailKey;
    const tailGrew = prevTail !== "" && prevTail.split(":")[0] === tailId && prevTail !== tailKey;
    const isNewArrival = filtered.length > prevCount;
    if (ownerChanged || isNewArrival || atBottomRef.current || tailGrew) {
      el.scrollTop = el.scrollHeight;
      lastScrollTopRef.current = el.scrollTop;
      atBottomRef.current = true;
      // v39.7.1：贴底补帧——电脑端 content-visibility: auto 的占位估算、首帧 Markdown / 附件 / 字体排版
      // 都可能让本帧 scrollHeight 偏小；连续两帧 rAF + 短窗口定时用最新 scrollHeight 再补贴底，
      // 会话首次进入（含 Hark）与新发送气泡都不会停在半中间 / 被输入框遮住。
      // 仅在仍贴底（或补帧窗口内且用户没有主动上滚）时执行，绝不打断用户翻历史。
      pinUntilRef.current = Date.now() + 700;
      let cancelled = false;
      let raf2: number | null = null;
      const timers: number[] = [];
      const pinIfStick = () => {
        if (cancelled) return;
        if (!atBottomRef.current && Date.now() > pinUntilRef.current) return;
        const box = scrollRef.current;
        if (!box) return;
        box.scrollTop = box.scrollHeight;
        lastScrollTopRef.current = box.scrollTop;
        atBottomRef.current = true;
      };
      const raf1 = requestAnimationFrame(() => {
        pinIfStick();
        raf2 = requestAnimationFrame(pinIfStick);
      });
      for (const ms of [80, 200, 420]) timers.push(window.setTimeout(pinIfStick, ms));
      return () => {
        cancelled = true;
        cancelAnimationFrame(raf1);
        if (raf2 !== null) cancelAnimationFrame(raf2);
        for (const id of timers) window.clearTimeout(id);
      };
    }
  }, [filtered.length, owner, typingRow, tailMsg?.id, tailLen, tailStatus]);

  const onScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    const movingUp = el.scrollTop < lastScrollTopRef.current - 2;
    lastScrollTopRef.current = el.scrollTop;
    const dist = el.scrollHeight - el.scrollTop - el.clientHeight;
    atBottomRef.current = dist <= 80;
    // 用户在贴底补帧窗口内主动往上翻 → 立即取消补帧，绝不把用户拉回底部。
    if (movingUp && dist > 80) pinUntilRef.current = 0;
    // v39.7.1：往上滚到接近顶部时自动加载更早 30 条（可滚动且仍有更早历史才触发，由 loadOlderRef 判断）。
    if (el.scrollTop <= 24 && el.scrollHeight > el.clientHeight + 40) loadOlderRef.current();
  }, []);

  // v37：iOS 键盘弹起 / 收起时可视视口高度变化——原本贴在底部的消息列表继续贴着最新消息，
  // 配合全屏聊天页高度跟随可视视口，输入栏永远在键盘上方且不遮最新消息。
  // v39.7：点输入框（键盘动画约 250–350ms）与 data-ios-kb 翻成 1 时多补几帧，确保滚到最新一条。
  useEffect(() => {
    const stickNow = () => {
      const el = scrollRef.current;
      if (el) el.scrollTop = el.scrollHeight;
    };
    const timers: number[] = [];
    const bump = () => {
      if (!atBottomRef.current) return;
      stickNow();
      requestAnimationFrame(stickNow);
      timers.push(window.setTimeout(stickNow, 120), window.setTimeout(stickNow, 320));
    };
    const onFocusIn = (ev: FocusEvent) => {
      const target = ev.target as HTMLElement | null;
      if (!target || typeof target.closest !== "function") return;
      if (!target.closest(".composer")) return;
      // 点输入框弹键盘：先认定贴底，键盘动画结束后多补几帧滚到最新消息。
      atBottomRef.current = true;
      timers.push(
        window.setTimeout(stickNow, 0),
        window.setTimeout(stickNow, 150),
        window.setTimeout(stickNow, 350),
        window.setTimeout(stickNow, 650)
      );
    };
    const vv = typeof window !== "undefined" ? window.visualViewport : null;
    if (vv) vv.addEventListener("resize", bump);
    window.addEventListener("resize", bump);
    document.addEventListener("focusin", onFocusIn, true);
    const mo =
      typeof MutationObserver !== "undefined"
        ? new MutationObserver(() => {
            if (document.documentElement.dataset.iosKb === "1") bump();
          })
        : null;
    mo?.observe(document.documentElement, { attributes: true, attributeFilter: ["data-ios-kb"] });
    return () => {
      if (vv) vv.removeEventListener("resize", bump);
      window.removeEventListener("resize", bump);
      document.removeEventListener("focusin", onFocusIn, true);
      mo?.disconnect();
      for (const id of timers) window.clearTimeout(id);
    };
  }, []);

  const loadOlder = async () => {
    if (loadingOlder) return;
    setLoadingOlder(true);
    const el = scrollRef.current;
    const prevHeight = el?.scrollHeight ?? 0;
    const prevTop = el?.scrollTop ?? 0;
    try {
      setVisibleLimit((v) => v + CHAT_PAGE_SIZE);
      let cursor = olderCursor;
      let added: GroupChatMessage[] = [];
      let needMore = older.length + messages.length < visibleLimit + CHAT_PAGE_SIZE;
      for (let i = 0; i < 6 && cursor > 0 && needMore; i += 1) {
        const page = await api.loadChatHistory(owner, cursor);
        if (!page.length) {
          cursor = 0;
          break;
        }
        const exist = new Set([...older, ...messages].map((m) => m.id));
        const fresh = page.filter((m) => !exist.has(m.id));
        added = [...fresh, ...added];
        cursor = Math.max(0, cursor - page.length);
        needMore = older.length + added.length + messages.length < visibleLimit + CHAT_PAGE_SIZE;
      }
      setOlder((cur) => [...added, ...cur]);
      setOlderCursor(cursor);
      window.requestAnimationFrame(() => {
        const next = scrollRef.current;
        if (next) next.scrollTop = prevTop + (next.scrollHeight - prevHeight);
      });
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setLoadingOlder(false);
    }
  };

  // v39.7.1：把「是否自动加载更早 30 条」的判断挂到 ref 上（onScroll 里调用，总是读到最新状态）。
  loadOlderRef.current = () => {
    if (loadingOlder || remainingOlder <= 0) return;
    void loadOlder();
  };

  // v39.2：按 msg id 拿到该气泡的 DOM（选字 / 判断选区都只认这一条气泡）
  const bubbleElFor = (msgId: string): HTMLElement | null => {
    const root = scrollRef.current;
    if (!root) return null;
    const rows = Array.from(root.querySelectorAll<HTMLElement>(".msg-row"));
    const row = rows.find((r) => r.getAttribute("data-msg-id") === msgId);
    return row ? row.querySelector<HTMLElement>(".bubble") : null;
  };

  // 选择：直接用 Range + window.getSelection() 在该气泡内选中全文，不弹窗；关菜单不清选区（Ctrl+C 立即可用）
  const menuSelect = () => {
    if (!menu) return;
    const id = menu.id;
    const bubbleEl = bubbleElFor(id);
    const textEl = bubbleEl?.querySelector<HTMLElement>(".msg-text") ?? bubbleEl;
    selectElementText(textEl);
    setMenu(null);
    if (isIos) setSelectingId(id);
  };

  // 复制：有选区（选中的那段）就复制选区，无选区就复制该气泡全文
  const menuCopy = () => {
    if (!menu) return;
    const bubbleEl = bubbleElFor(menu.id);
    const selected = readSelectedTextIn(bubbleEl);
    const text = selected || menu.text;
    setMenu(null);
    void copyTextToClipboard(text).then((ok) => {
      if (ok) showToast(t("已复制"));
    });
  };

  // 引用：引用该气泡全文（不截断）
  const menuQuote = () => {
    if (!menu) return;
    const target: QuotedMessage = { id: menu.id, sender: menu.sender, text: menu.text };
    setMenu(null);
    onQuote?.(target);
  };

  // v39.6.4：重发（仅自己发出的消息带 resendMsg）——把该条消息交回父组件重发
  const menuResend = () => {
    if (!menu) return;
    const target = menu.resendMsg;
    setMenu(null);
    if (target && onResend) onResend(target);
  };

  // v39.7（第 13 项）：删除 / 多选（微信风）——单条删除弹确认；多选进入勾选模式批量删除。
  const exitMulti = useCallback(() => {
    setMultiMode(false);
    setMultiIds(new Set());
  }, []);
  const toggleMulti = useCallback((id: string) => {
    setMultiIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);
  const deletePromptText = (count: number) =>
    count > 1
      ? t("确定删除选中的 {0} 条消息吗？（会同步双方基准线，双方自动轮询均不会再拉回）只从本机聊天记录移除，不会撤回、也不会删除另一台设备上的记录；同步时也不会再把它们补回来。", count)
      : t("确定删除这条消息吗？（会同步双方基准线，双方自动轮询均不会再拉回）只从本机聊天记录移除，不会撤回、也不会删除另一台设备上的记录；同步时也不会再把它们补回来。");
  const doDeleteIds = (ids: string[]) => {
    if (ids.length === 0 || deleteBusy) return;
    setDeleteBusy(true);
    void Promise.resolve(onDeleteMessages?.(ids)).finally(() => {
      setDeleteBusy(false);
      setPendingDelete(null);
      setMultiMode(false);
      setMultiIds(new Set());
      setMenu(null);
    });
  };
  const askDeleteIds = (ids: string[]) => {
    if (ids.length === 0) return;
    setMenu(null);
    if (isIos) {
      setPendingDelete(ids);
      return;
    }
    confirmAction(t("删除聊天消息"), deletePromptText(ids.length), t("删除"), true, () => doDeleteIds(ids));
  };
  const menuDelete = () => {
    if (!menu) return;
    askDeleteIds([menu.id]);
  };
  const menuMulti = () => {
    if (!menu) return;
    setMenu(null);
    setSelectingId(null);
    setMultiMode(true);
    setMultiIds(new Set([menu.id]));
  };

  const visible = windowed.visible;
  // v39.7.5：渲染顺序严格保持消息数组的因果顺序（绝不按时间排序），时间分隔线改用单调时间戳——
  // 即使某条回复的 createdAtMs 早于或等于它的用户提问，也绝不会跑到提问上方或插入错乱的分隔线。
  const shownTimes = useMemo(() => monotonicMessageTimes(visible), [visible]);
  let prevMs: number | null = null;

  if (messages.length === 0) {
    return (
      <div className={`msg-list ${compact ? "compact" : ""}`} ref={scrollRef} onScroll={onScroll}>
        <div className="chat-empty">
          <div className="chat-empty-title">{emptyTitle ?? t("开始对话")}</div>
          {emptyDesc ? <div className="chat-empty-desc">{emptyDesc}</div> : null}
        </div>
      </div>
    );
  }

  return (
    <div className={`msg-list ${compact ? "compact" : ""}`} ref={scrollRef} onScroll={onScroll} data-owner={owner}>
      {multiMode ? (
        <div className="msg-multi-bar" role="toolbar">
          <span className="msg-multi-count">{t("已选 {0} 条", multiIds.size)}</span>
          <span className="msg-multi-actions">
            <button type="button" className="msg-multi-btn" onClick={exitMulti}>
              {t("取消")}
            </button>
            <button
              type="button"
              className="msg-multi-btn danger"
              disabled={multiIds.size === 0 || deleteBusy}
              onClick={() => askDeleteIds(Array.from(multiIds))}
            >
              {deleteBusy ? t("删除中…") : t("删除")}
            </button>
          </span>
        </div>
      ) : null}
      {remainingOlder > 0 ? (
        <div className="load-older-row">
          <button type="button" className="load-older-btn" disabled={loadingOlder} onClick={() => void loadOlder()}>
            {loadingOlder ? t("加载中…") : t("加载更早消息（还有 {0} 条）", remainingOlder)}
          </button>
        </div>
      ) : null}
      {visible.length === 0 && q ? (
        <div className="chat-empty">
          <div className="chat-empty-title">{t("未找到匹配消息")}</div>
          <div className="chat-empty-desc">{t("关键词「{0}」无命中结果。", searchQuery)}</div>
        </div>
      ) : null}
      {visible.map((msg, idx) => {
        const shownMs = shownTimes[idx] ?? msg.createdAtMs;
        const showDivider = shouldShowChatTimeDivider(prevMs, shownMs);
        prevMs = shownMs;
        return (
          <MessageRow
            key={msg.id}
            msg={msg}
            showDivider={showDivider}
            dividerMs={shownMs}
            providerId={providerId}
            accountUuid={accountUuid}
            variant={variant}
            displayName={displayName}
            avatar={avatar}
            cueAgents={cueAgentsStable}
            cueActiveAgent={cueActiveStable}
            member={memberFor(msg)}
            compact={compact}
            onCancel={onCancel}
            onRetry={onRetry}
            onApproval={onApproval}
            onSyncGroupReply={onSyncGroupReply}
            onResend={onResend}
            approvalBusy={approvalBusy}
            ios={isIos}
            selecting={selectingId === msg.id}
            onOpenMenu={openMenu}
            onQuickQuote={onQuote}
            onToast={showToast}
            onExitSelect={exitSelect}
            read={readKeys.has(`${owner}|${msg.id}`)}
            readRevealed={isIos && readRevealId === msg.id}
            onRevealRead={toggleReadReveal}
            multiMode={multiMode}
            multiChecked={multiIds.has(msg.id)}
            onToggleMulti={toggleMulti}
          />
        );
      })}
      {typingRow}
      {toast ? (
        <div className="msg-copy-toast" role="status">
          {toast}
        </div>
      ) : null}
      {menu ? (
        <div
          ref={menuRef}
          className={`msg-menu${isIos ? " ios" : " desktop"}`}
          role="menu"
          style={{ left: `${menuPos.left}px`, top: `${menuPos.top}px` }}
          onMouseDown={(ev) => ev.preventDefault()}
          onContextMenu={(ev) => ev.preventDefault()}
          onTouchStart={(ev) => ev.stopPropagation()}
        >
          {menu.text ? (
            <>
              <button type="button" role="menuitem" className="msg-menu-item" onClick={menuSelect}>
                {t("选择")}
              </button>
              <button type="button" role="menuitem" className="msg-menu-item" onClick={menuCopy}>
                {t("复制")}
              </button>
              <button type="button" role="menuitem" className="msg-menu-item" onClick={menuQuote}>
                {t("引用")}
              </button>
            </>
          ) : null}
          {menu.resendMsg && onResend ? (
            <button type="button" role="menuitem" className="msg-menu-item" onClick={menuResend}>
              {t("重发")}
            </button>
          ) : null}
          <button type="button" role="menuitem" className="msg-menu-item" onClick={menuMulti}>
            {t("多选")}
          </button>
          <button type="button" role="menuitem" className="msg-menu-item danger" onClick={menuDelete}>
            {t("删除")}
          </button>
        </div>
      ) : null}
      {pendingDelete ? (
        <IosSheet
          onClose={() => {
            if (!deleteBusy) setPendingDelete(null);
          }}
          busy={deleteBusy}
        >
          <div className="ios-sheet-title">{t("删除聊天消息")}</div>
          <div className="ios-sheet-desc">{deletePromptText(pendingDelete.length)}</div>
          <button
            type="button"
            className="ios-sheet-btn danger"
            disabled={deleteBusy}
            onClick={() => doDeleteIds(pendingDelete)}
          >
            {deleteBusy ? t("删除中…") : t("删除")}
          </button>
          <button
            type="button"
            className="ios-sheet-btn cancel"
            disabled={deleteBusy}
            onClick={() => setPendingDelete(null)}
          >
            {t("取消")}
          </button>
        </IosSheet>
      ) : null}
    </div>
  );
}

/** Utility used by chat panes: resolve an account record for a group member key. */
export function findMemberAccount(snapshot: ManagerSnapshot, providerId: string, uuid: string): AccountRecord | undefined {
  return snapshot.accounts.find((a) => a.providerId === providerId && a.uuid === uuid);
}
