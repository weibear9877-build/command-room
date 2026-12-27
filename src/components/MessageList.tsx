import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type {
  AccountRecord,
  CueAgentProfile,
  GroupChatMessage,
  GroupMediaAttachment,
  ManagerSnapshot,
  ProviderInfo,
} from "../types";
import * as api from "../lib/ipc";
import { notifyInlineError, useStore } from "../lib/store";
import {
  getOrCreateMediaBlobUrl,
  lookupCachedMediaUrl,
  peekCachedMediaUrl,
  rememberCachedMediaUrl,
  releaseMediaBlobUrl,
  retainMediaBlobUrl,
  type HelmMediaDragPayload,
} from "../lib/media";
import { formatChatDividerTime, formatFileBytes, shouldShowChatTimeDivider } from "../lib/format";
import { resolveCueAgentAvatar } from "../lib/cue";
import { localizeAccountAlias, resolveAccountAvatarUrl } from "../lib/quota";
import { renderMarkdown, stripInternalWidgetTags } from "../lib/markdown";
import { ProviderLogo, Spinner } from "./common";
import { t, tBackend } from "../i18n";

const CHAT_PAGE_SIZE = 100;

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
            <img src={src} alt={name} draggable={false} />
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
  const snippet = item.textPreview?.trim().slice(0, 140) ?? "";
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
}: BubbleProps) {
  const cueAvatarPrefs = useStore((s) => s.cueAvatarPrefs);
  const [approvalText, setApprovalText] = useState("");
  const [copied, setCopied] = useState(false);

  const isCue = providerId === "cue";
  const isManualStop = msg.status === "error" && ["已手动停止生成", "已停止生成"].includes((msg.error ?? "").trim());
  const isCueDeliveredNoReply = isCue && msg.status === "error" && (msg.error ?? "").trim() === "Cue 未返回有效回复";
  const isError = msg.status === "error" && !isManualStop && !isCueDeliveredNoReply;
  const isCueGroupChat = isCue && Boolean(cueActiveAgent?.isChannel);

  if (msg.role === "user") {
    const media = msg.media ?? [];
    const statusHtml =
      msg.status === "sending" || msg.status === "queued" ? (
        <span className="msg-user-status sending">{t("发送中…")}</span>
      ) : msg.status === "done" ? (
        <span className="msg-user-status done">{t("已读")}</span>
      ) : null;
    const copy = () => {
      void navigator.clipboard.writeText(msg.content).catch(() => {});
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    };
    return (
      <div className={`msg-row user ${compact ? "compact" : ""}`} data-msg-id={msg.id}>
        <div className="msg-user-col">
          {msg.content.trim() || media.length > 0 ? (
            <div className="bubble user">
              {media.length > 0 ? (
                <div className="msg-media">
                  {media.map((m, i) => (
                    <MediaView key={i} item={m} providerId={providerId} accountUuid={accountUuid} />
                  ))}
                </div>
              ) : null}
              {msg.content.trim() ? <div className="msg-text">{renderMarkdown(msg.content)}</div> : null}
            </div>
          ) : null}
          <div className="msg-actions user">
            {msg.content.trim() ? (
              <button type="button" className="mini-link" onClick={copy}>
                {copied ? t("已复制") : t("复制")}
              </button>
            ) : null}
            {onResend && (msg.content.trim() || media.length > 0) ? (
              <button type="button" className="mini-link" onClick={() => onResend(msg)}>
                {t("重发")}
              </button>
            ) : null}
            {statusHtml}
          </div>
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
        <img src={av.src} alt="" className="msg-avatar-img" />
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
            <img src={member.avatarUrl} alt="" className="msg-avatar-img" draggable={false} />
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
    (msg.status === "sending" || msg.status === "streaming" || isManualStop || isCueDeliveredNoReply)
  ) {
    return null;
  }

  const isGroup = variant === "group";
  const rawContent = msg.content;
  const displayContent = providerId === "muse" ? stripInternalWidgetTags(rawContent) : rawContent;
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
    void navigator.clipboard.writeText(displayContent).catch(() => {});
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1200);
  };

  const approval = msg.status === "waiting_approval" && msg.pendingApproval ? msg.pendingApproval : null;

  return (
    <div className={`msg-row assistant ${compact ? "compact" : ""}`} data-msg-id={msg.id}>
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
        <div className={`bubble assistant ${isError || msg.status === "needs_auth" ? "has-error" : ""}`}>
          {displayContent.trim() ? <div className="msg-text">{renderMarkdown(displayContent)}</div> : null}
          {media.length > 0 ? (
            <div className="msg-media">
              {media.map((m, i) => (
                <MediaView key={i} item={m} providerId={providerId} accountUuid={accountUuid} />
              ))}
            </div>
          ) : null}
          {!displayContent.trim() && media.length === 0 ? (
            isCueDeliveredNoReply ? (
              <div className="msg-text neutral">{t("收到，主人")}</div>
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
        {displayContent.trim() ? (
          <div className="msg-actions assistant">
            <button type="button" className="mini-link" onClick={copy}>
              {copied ? t("已复制") : t("复制")}
            </button>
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
  if (pa && pb && JSON.stringify(pa) !== JSON.stringify(pb)) return false;
  return true;
}

const MessageRow = React.memo(
  function MessageRow({
    msg,
    showDivider,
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
  }: MessageRowProps) {
    return (
      <React.Fragment>
        {showDivider ? (
          <div className="chat-time-divider">
            <span>{formatChatDividerTime(msg.createdAtMs)}</span>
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
        />
      </React.Fragment>
    );
  },
  (prev, next) =>
    prev.showDivider === next.showDivider &&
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
}: MessageListProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [visibleLimit, setVisibleLimit] = useState(CHAT_PAGE_SIZE);
  const [older, setOlder] = useState<GroupChatMessage[]>([]);
  const [olderCursor, setOlderCursor] = useState<number>(historyStart);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const ownerRef = useRef(owner);
  const atBottomRef = useRef(true);
  const prevCountRef = useRef(0);
  const prevTailRef = useRef("");

  // reset pagination when switching chat / topic
  useEffect(() => {
    if (ownerRef.current !== owner) {
      ownerRef.current = owner;
      setVisibleLimit(CHAT_PAGE_SIZE);
      setOlder([]);
      setOlderCursor(historyStart);
      atBottomRef.current = true;
    } else {
      setOlderCursor((cur) => (cur > historyStart ? cur : historyStart));
    }
  }, [owner, historyStart]);

  // v35.5：快照每次反序列化都会重建 cueAgents / cueActiveAgent 数组与对象；按内容签名稳定引用，
  // 让 React.memo 的历史消息行在流式刷新时真正跳过重绘。
  const cueAgentsSig = cueAgents ? JSON.stringify(cueAgents) : "";
  const cueAgentsStable = useMemo(() => cueAgents, [cueAgentsSig]);
  const cueActiveSig = cueActiveAgent ? JSON.stringify(cueActiveAgent) : "";
  const cueActiveStable = useMemo(() => cueActiveAgent, [cueActiveSig]);

  // v36.1：群聊里按每条消息的 sender（providerId + uuid）解析实际回复成员；按内容签名缓存稳定引用，
  // 让 React.memo 的历史消息行在流式刷新时跳过重绘。
  const memberCacheRef = useRef(new Map<string, GroupMemberView>());
  const memberFor = (msg: GroupChatMessage): GroupMemberView | undefined => {
    if (variant !== "group") return undefined;
    const sender = msg.sender;
    if (!sender) return undefined;
    const acc = snapshot.accounts.find((a) => a.providerId === sender.providerId && a.uuid === sender.uuid);
    const prov = snapshot.providers.find((p) => p.id === sender.providerId);
    const name = acc ? localizeAccountAlias(acc.alias) : (msg.senderName || sender.uuid.slice(0, 6));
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
    const prevCount = prevCountRef.current;
    prevCountRef.current = filtered.length;
    const tailId = tailMsg?.id ?? "";
    const tailKey = `${tailId}:${tailLen}:${tailStatus}`;
    const prevTail = prevTailRef.current;
    prevTailRef.current = tailKey;
    const tailGrew = prevTail !== "" && prevTail.split(":")[0] === tailId && prevTail !== tailKey;
    if (filtered.length > prevCount || atBottomRef.current || tailGrew) {
      el.scrollTop = el.scrollHeight;
      atBottomRef.current = true;
    }
  }, [filtered.length, owner, typingRow, tailMsg?.id, tailLen, tailStatus]);

  const onScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    atBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 80;
  }, []);

  // v37：iOS 键盘弹起 / 收起时可视视口高度变化——原本贴在底部的消息列表继续贴着最新消息，
  // 配合全屏聊天页高度跟随可视视口，输入栏永远在键盘上方且不遮最新消息。
  useEffect(() => {
    const stick = () => {
      if (!atBottomRef.current) return;
      const el = scrollRef.current;
      if (el) el.scrollTop = el.scrollHeight;
    };
    const vv = typeof window !== "undefined" ? window.visualViewport : null;
    if (vv) vv.addEventListener("resize", stick);
    window.addEventListener("resize", stick);
    return () => {
      if (vv) vv.removeEventListener("resize", stick);
      window.removeEventListener("resize", stick);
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

  const visible = windowed.visible;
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
      {visible.map((msg) => {
        const showDivider = shouldShowChatTimeDivider(prevMs, msg.createdAtMs);
        prevMs = msg.createdAtMs;
        return (
          <MessageRow
            key={msg.id}
            msg={msg}
            showDivider={showDivider}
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
          />
        );
      })}
      {typingRow}
    </div>
  );
}

/** Utility used by chat panes: resolve an account record for a group member key. */
export function findMemberAccount(snapshot: ManagerSnapshot, providerId: string, uuid: string): AccountRecord | undefined {
  return snapshot.accounts.find((a) => a.providerId === providerId && a.uuid === uuid);
}
