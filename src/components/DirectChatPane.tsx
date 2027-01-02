import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AccountRecord, CueAgentProfile, CueGroupMemberInfo, DirectUploadAttachment, GroupChatMessage, ProviderInfo } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  applyStreamOverrides,
  clearStage,
  closeIosChat,
  confirmAction,
  notifyInlineError,
  setModal,
  switchToAccount,
  toggleDetailDrawer,
  useStore,
} from "../lib/store";
import {
  formatCompactSidebarReset,
  fpAccountRouteLabel,
  localizeAccountAlias,
  quotaRemainingLabel,
  quotaRemainingPercent,
  quotaValueNumbers,
  resolveAccountPresence,
  resolveQuotaState,
  splitQuotaValue,
  supportsLightweightMode,
  resolveAccountPoolSummary,
  findBestAvailableAccount,
} from "../lib/quota";
import { shortRoutePillLabel as shortRoute } from "../lib/format";
import { formatChatDividerTime } from "../lib/format";
import { forceResyncCurrentFp } from "../lib/fp";
import { useIosEdgeSwipe } from "../lib/ios";
import { buildQuotedContent, type QuotedMessage } from "../lib/replyQuote";
import { CueAgentAvatar, CueHeaderBar } from "./CueHeaderBar";
import { IosSyncMenu } from "./IosSyncMenu";
import { MessageList } from "./MessageList";
import { Composer, clearDraft } from "./Composer";
import { IconButton, PresenceDot, ProviderLogo, SafeAvatarImg, Segmented, Spinner } from "./common";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";

export function useFpAccountState(uuid: string, auth = false) {
  const [st, setSt] = useState<{ seed: number; customSeed: boolean; detached: boolean; running: boolean } | null>(null);
  const load = useCallback(() => {
    if (!uuid) return;
    void api
      .getFpAccountState(uuid, auth)
      .then((r) => setSt({ seed: r.seed, customSeed: r.customSeed, detached: r.detached, running: r.running }))
      .catch(() => {});
  }, [uuid, auth]);
  useEffect(() => {
    setSt(null);
    load();
    const onResync = () => load();
    window.addEventListener("commandroom:fp-resync", onResync);
    return () => window.removeEventListener("commandroom:fp-resync", onResync);
  }, [load]);
  return { state: st, reload: load };
}

export function buildConversationMarkdown(title: string, messages: GroupChatMessage[]): string {
  const lines = [`# ${title}`, ""];
  for (const m of messages) {
    const who = m.role === "user" ? t("我") : m.senderName || "AI";
    lines.push(`## ${who} · ${formatChatDividerTime(m.createdAtMs)}`, "", m.content.trim(), "");
    for (const media of m.media ?? []) {
      lines.push(`- [${media.kind}] ${media.name ?? media.url}`);
    }
    if ((m.media?.length ?? 0) > 0) lines.push("");
  }
  return lines.join("\n");
}

// v39.6.5：Cue 频道群聊的 @ 候选成员——按 uuid + agentUid 轻量缓存（5 分钟）/ 防重复请求。
const CUE_MENTION_CACHE_TTL_MS = 5 * 60 * 1000;
const cueMentionMembersCache = new Map<string, { at: number; members: CueGroupMemberInfo[] }>();
const cueMentionMembersInFlight = new Map<string, Promise<CueGroupMemberInfo[]>>();

function loadCueGroupMentionMembers(uuid: string, groupId: string): Promise<CueGroupMemberInfo[]> {
  const key = `${uuid}:${groupId}`;
  const cached = cueMentionMembersCache.get(key);
  if (cached && cached.members.length > 0 && Date.now() - cached.at < CUE_MENTION_CACHE_TTL_MS) {
    return Promise.resolve(cached.members);
  }
  const pending = cueMentionMembersInFlight.get(key);
  if (pending) return pending;
  const req = api
    .getCueGroupMembers(uuid, groupId)
    .then((view) => {
      const members = view.members ?? [];
      cueMentionMembersCache.set(key, { at: Date.now(), members });
      return members;
    })
    .finally(() => {
      cueMentionMembersInFlight.delete(key);
    });
  cueMentionMembersInFlight.set(key, req);
  return req;
}

export function directChatView(acc: AccountRecord, snapshot: import("../types").ManagerSnapshot) {
  const pid = acc.providerId;
  const chat = (snapshot.cueDirectChats ?? []).find((c) => (c.providerId ?? "cue") === pid && c.accountUuid === acc.uuid);
  const allMessages = chat?.messages ?? [];
  const activeTopicId = chat?.activeTopicId ?? "";
  const owner = `direct:${pid}:${acc.uuid}:${activeTopicId}`;
  const historyStart = snapshot.historyStarts?.[owner] ?? 0;
  const cueAgents = pid === "cue" ? acc.cueAgents ?? [] : [];
  const topicAgentUid = activeTopicId.startsWith("cue-agent-") ? activeTopicId.slice("cue-agent-".length) : "";
  const activeCueAgent: CueAgentProfile | undefined =
    (topicAgentUid ? cueAgents.find((a) => a.agentUid === topicAgentUid) : undefined) ??
    cueAgents.find((a) => a.agentUid === acc.activeCueAgentUid) ??
    cueAgents.find((a) => !a.isChannel) ??
    cueAgents[0];
  const typingRaw = pid === "cue" ? snapshot.cueStreamTyping?.[acc.uuid] : undefined;
  const typing = typingRaw && allMessages.some((m) => m.id === typingRaw.anchorMsgId) ? typingRaw : undefined;
  return { chat, allMessages, owner, historyStart, cueAgents, activeCueAgent, typing };
}

export function DirectChatPane({
  acc,
  provider,
  snapshot,
  compact = false,
}: {
  acc: AccountRecord;
  provider?: ProviderInfo;
  snapshot: import("../types").ManagerSnapshot;
  compact?: boolean;
}) {
  const cueAvatarPrefs = useStore((s) => s.cueAvatarPrefs);
  // v38（H7）：流式文本覆盖（60fps 只更新这个独立槽位，不再重建整份 snapshot）。
  const streamText = useStore((s) => s.streamText);
  const { chat, allMessages, owner, historyStart, cueAgents, activeCueAgent, typing } = directChatView(acc, snapshot);
  const streamKey = `direct:${acc.providerId}:${acc.uuid}`;
  const displayMessages = useMemo(
    () => applyStreamOverrides(streamKey, allMessages, streamText),
    [streamKey, allMessages, streamText]
  );
  const isCue = acc.providerId === "cue";
  const displayName = localizeAccountAlias(acc.alias);
  const presence = resolveAccountPresence(snapshot, acc);
  const quotaState = resolveQuotaState(acc);
  const fpState = useFpAccountState(acc.uuid);
  const platform = snapshot.platform;
  const supportsMode = supportsLightweightMode(acc, platform);
  // v37：iOS 聊天页顶栏副标题「协议 · xxx ms」（无延迟数据时仅「协议」）。
  const proxyLatency = useStore((s) => s.proxyLatency[`${acc.providerId}:${acc.uuid}`]);
  // v37：iOS 详情页左边缘右滑返回主列表（桌面端不绑定，零开销）。
  useIosEdgeSwipe(() => closeIosChat(), platform === "ios" && !compact);

  const [sending, setSending] = useState(false);
  const [stageError, setStageError] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [topicsOpen, setTopicsOpen] = useState(false);
  const [approvalBusy, setApprovalBusy] = useState(false);
  // V1.1.23（第 1 项）：会话页右上角「↻」—— 单点弹出苹果风圆角毛玻璃 6 项同步菜单（从电脑同步 / 从网页同步）。
  const [syncBusy, setSyncBusy] = useState(false);
  const [syncMenuOpen, setSyncMenuOpen] = useState(false);
  const canManualSync = acc.providerId !== "pickle";
  const doDirectSync = useCallback(
    async (source: "computer" | "web", windowMs: number | null, force: boolean) => {
      if (syncBusy || !canManualSync) return;
      setSyncBusy(true);
      try {
        const res =
          source === "web"
            ? await api.refreshDirectChatIncremental(acc.providerId, acc.uuid, windowMs, force)
            : await api.syncFromPhoneNow(windowMs, force);
        if (res?.message) notifyInlineError(res.message);
      } catch (err) {
        notifyInlineError(err);
      } finally {
        setSyncBusy(false);
        try {
          acceptSnapshot(await api.getManagerState());
        } catch {
          /* 快照事件仍会自动推送 */
        }
      }
    },
    [syncBusy, canManualSync, acc.providerId, acc.uuid]
  );
  // v35.2：按回车发送时先乐观上屏的用户气泡（id 以 optimistic- 开头），后端 acceptSnapshot
  // 返回正式消息后对齐正式 ID；发送失败则回滚移除。
  const [optimistic, setOptimistic] = useState<GroupChatMessage[]>([]);
  // v39.7.1：整个协议会话窗口（含聊天区任意位置）拖入本地文件 → 交给本面板自己的 Composer 作为待发附件。
  const composerDropRef = useRef<((files: File[]) => void) | null>(null);
  const [dragFilesOver, setDragFilesOver] = useState(false);
  const dragDepthRef = useRef(0);
  const paneDragHasFiles = (ev: React.DragEvent) => Boolean(ev.dataTransfer?.types?.includes("Files"));
  const onPaneDragEnter = (ev: React.DragEvent) => {
    if (!paneDragHasFiles(ev)) return;
    dragDepthRef.current += 1;
    if (!dragFilesOver) setDragFilesOver(true);
  };
  const onPaneDragOver = (ev: React.DragEvent) => {
    if (!paneDragHasFiles(ev)) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = "copy";
  };
  const onPaneDragLeave = (ev: React.DragEvent) => {
    if (!paneDragHasFiles(ev)) return;
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0 && dragFilesOver) setDragFilesOver(false);
  };
  const onPaneDrop = (ev: React.DragEvent) => {
    if (!paneDragHasFiles(ev)) return;
    dragDepthRef.current = 0;
    if (dragFilesOver) setDragFilesOver(false);
    const target = ev.target as Element | null;
    // 落在 .composer 上时由 Composer 自己处理（它已 preventDefault），这里只收尾拖拽高亮，绝不重复添加。
    if (ev.defaultPrevented || (target && typeof target.closest === "function" && target.closest(".composer"))) return;
    ev.preventDefault();
    const fl = ev.dataTransfer?.files;
    if (fl && fl.length > 0) composerDropRef.current?.(Array.from(fl));
  };
  const paneDropProps = {
    onDragEnter: onPaneDragEnter,
    onDragOver: onPaneDragOver,
    onDragLeave: onPaneDragLeave,
    onDrop: onPaneDrop,
  };
  // v35.5：发送瞬间秒出的 AI「思考中…」占位气泡（id 以 optimistic-thinking- 开头）；
  // 后端真实快照（正式用户气泡 + AI 思考/回复气泡）到达时无缝接管，发送失败一起回滚。
  const [thinkingPlaceholder, setThinkingPlaceholder] = useState<{ id: string; userText: string } | null>(null);
  // v39.2：引用回复状态（独立于 ManagerSnapshot；引用的是气泡全文，不截断）
  const [quote, setQuote] = useState<QuotedMessage | null>(null);
  const quoteRef = useRef<QuotedMessage | null>(null);
  quoteRef.current = quote;
  const onQuote = useCallback((q: QuotedMessage) => setQuote(q), []);
  const cancelQuote = useCallback(() => setQuote(null), []);
  // v39.6.5：Cue 频道群聊（isChannel === true）才拉取群成员作为 @ 候选；普通直聊 / 非频道账号不传。
  const activeCueGroupId = isCue && activeCueAgent?.isChannel === true ? activeCueAgent.agentUid ?? "" : "";
  const [cueMentionMembers, setCueMentionMembers] = useState<CueGroupMemberInfo[]>([]);
  useEffect(() => {
    if (!activeCueGroupId) {
      setCueMentionMembers([]);
      return;
    }
    let alive = true;
    void loadCueGroupMentionMembers(acc.uuid, activeCueGroupId)
      .then((members) => {
        if (alive) setCueMentionMembers(members);
      })
      .catch(() => {
        if (alive) setCueMentionMembers([]);
      });
    return () => {
      alive = false;
    };
  }, [acc.uuid, activeCueGroupId]);
  const mentionCandidates = useMemo(
    () =>
      activeCueGroupId
        ? cueMentionMembers.map((m) => ({
            id: m.agentId,
            label: m.name || m.email || m.agentId,
            sub: provider?.shortName ?? "Cue",
          }))
        : undefined,
    [activeCueGroupId, cueMentionMembers, provider?.shortName]
  );
  // v39.7（第 13 项）：删除单聊消息（单条 / 多选）——乐观临时消息同步剔除，再调后端按 ID 删除并刷新快照。
  const deleteMessages = async (ids: string[]) => {
    const idSet = new Set(ids);
    setOptimistic((prev) => prev.filter((m) => !idSet.has(m.id)));
    setThinkingPlaceholder((cur) => (cur && idSet.has(cur.id) ? null : cur));
    setQuote((cur) => (cur && idSet.has(cur.id) ? null : cur));
    try {
      const snap = await api.deleteDirectMessages(acc.providerId, acc.uuid, ids);
      acceptSnapshot(snap);
    } catch (err) {
      notifyInlineError(err);
    }
  };
  const topicsRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setStageError("");
    setSearchOpen(false);
    setSearchQuery("");
    setTopicsOpen(false);
  }, [acc.uuid, acc.providerId]);

  useEffect(() => {
    if (!topicsOpen) return;
    const close = (ev: MouseEvent) => {
      const el = topicsRef.current;
      if (el && ev.target instanceof Node && el.contains(ev.target)) return;
      setTopicsOpen(false);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [topicsOpen]);

  const quotaPill = useMemo(() => {
    const d = acc.quotaDetail;
    if (d) {
      const planRem = quotaRemainingLabel(d.planUsedPercent, d.planLabel, d.planSubtext, {
        fallbackText: splitQuotaValue(d.planValue).main,
      });
      const planPart =
        quotaRemainingPercent(d.planUsedPercent) !== null && quotaValueNumbers(d.planValue)
          ? `${planRem}${quotaValueNumbers(d.planValue)}`
          : planRem;
      const parts = [planPart];
      if (d.extraLabel || d.extraUsedPercent !== null || d.extraValue) {
        parts.push(
          quotaRemainingLabel(d.extraUsedPercent, d.extraLabel, d.extraSubtext, { extra: true, fallbackText: d.extraValue ?? "" })
        );
      }
      return parts.filter(Boolean).join(" · ");
    }
    if (acc.quotaText && acc.quotaText !== "协议已连接") return tBackend(acc.quotaText.replace(/^余\s*/, "剩余 "));
    return "";
  }, [acc]);

  const routeLabel = fpAccountRouteLabel(snapshot, acc);
  const poolSummary = resolveAccountPoolSummary(snapshot, acc);
  const routeShort = shortRoute(routeLabel, poolSummary?.pinnedNodeIndex ?? null);
  const resetShort = formatCompactSidebarReset(acc.quotaDetail?.planSubtext ?? null);

  // 切换账号/清空当前对话时丢掉残留的乐观气泡
  useEffect(() => {
    setOptimistic([]);
    setThinkingPlaceholder(null);
    setQuote(null);
  }, [acc.uuid, acc.providerId, chat?.activeTopicId]);

  const doSend = async (text: string, attachments: DirectUploadAttachment[], opts?: { raw?: boolean }) => {
    setSending(true);
    setStageError("");
    // v39.2：仅当用户主动点了「引用」才把被引用全文拼进发送内容；普通直聊依然原文发送，零干扰。
    const activeQuote = opts?.raw ? null : quoteRef.current;
    const outgoing = activeQuote ? buildQuotedContent(activeQuote, text) : text;
    const tempId = `optimistic-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    // v35.2 乐观上屏：用户气泡立即出现（含附件缩略信息），输入框由 Composer 在提交前清空。
    const optimisticMessage: GroupChatMessage = {
      id: tempId,
      role: "user",
      sender: null,
      senderName: "",
      content: outgoing,
      createdAtMs: Date.now(),
      status: "done",
      targets: [],
      error: null,
      media: attachments.map((att, idx) => {
        const isImage = Boolean(att.mimeType?.startsWith("image/"));
        return {
          kind: isImage ? "image" : "file",
          // 图片才内联 data URL 立即预览；其余文件只显示文件名（避免把大文件塞进内存）。
          url: isImage ? `data:${att.mimeType || "image/png"};base64,${att.dataBase64}` : "",
          mimeType: att.mimeType || null,
          name: att.name || `attachment-${idx + 1}`,
          sizeBytes: att.size ?? null,
        };
      }),
    };
    setOptimistic((prev) => [...prev, optimisticMessage]);
    // v35.5：紧跟一条乐观 AI「思考中…」占位气泡，发送瞬间就能看到 AI 在思考。
    const thinkingId = `optimistic-thinking-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    setThinkingPlaceholder({ id: thinkingId, userText: outgoing });
    try {
      const snap = await api.sendDirectMessage({
        providerId: acc.providerId,
        uuid: acc.uuid,
        content: outgoing,
        attachments: attachments.length > 0 ? attachments : undefined,
      });
      // 后端已接受并写入正式消息：先移除本次乐观用户气泡，再用正式快照对齐正式 ID。
      setOptimistic((prev) => prev.filter((m) => m.id !== tempId));
      acceptSnapshot(snap);
      // v39.2：发送完成后自动清空引用条（若期间用户又换了引用目标则不动）
      if (activeQuote) setQuote((cur) => (cur && cur.id === activeQuote.id ? null : cur));
      // 若正式快照里已经出现 AI 思考/回复气泡，占位立即退场；否则保留占位直到下一份真实快照接管。
      const pidForChat = acc.providerId;
      const chatNow = (snap.cueDirectChats ?? []).find(
        (c) => (c.providerId ?? "cue") === pidForChat && c.accountUuid === acc.uuid
      );
      const tailMsg = chatNow?.messages?.[chatNow.messages.length - 1];
      if (tailMsg && tailMsg.role !== "user") setThinkingPlaceholder(null);
    } catch (err) {
      // 失败回滚：移除乐观用户气泡与「思考中…」占位气泡，Composer 也会把草稿与附件还原回输入框。
      setOptimistic((prev) => prev.filter((m) => m.id !== tempId));
      setThinkingPlaceholder(null);
      setStageError(String(err));
      notifyInlineError(err);
      throw err;
    } finally {
      setSending(false);
    }
  };

  // v35.5：回调保持引用稳定，配合 MessageList 的 React.memo 历史消息行（流式刷新不重绘已定稿行）。
  const cancel = useCallback(
    async (msgId: string) => {
      if (!msgId || msgId.startsWith("optimistic-")) return;
      try {
        acceptSnapshot(await api.cancelDirectMessage(acc.providerId, acc.uuid, msgId));
      } catch (err) {
        notifyInlineError(err);
      }
    },
    [acc.providerId, acc.uuid]
  );
  const retry = useCallback(
    async (msgId: string) => {
      if (msgId.startsWith("optimistic-")) return;
      try {
        acceptSnapshot(await api.retryDirectMessage(acc.providerId, acc.uuid, msgId));
      } catch (err) {
        notifyInlineError(err);
      }
    },
    [acc.providerId, acc.uuid]
  );
  const approve = useCallback(
    async (msgId: string, decision: string) => {
      if (approvalBusy) return;
      setApprovalBusy(true);
      try {
        acceptSnapshot(await api.resolveDirectApproval(acc.providerId, acc.uuid, msgId, decision));
      } catch (err) {
        notifyInlineError(err);
      } finally {
        setApprovalBusy(false);
      }
    },
    [acc.providerId, acc.uuid, approvalBusy]
  );
  const resend = useCallback(
    (msg: GroupChatMessage) => {
      // v39.2：重发按原始内容直发，不再叠加当前引用
      void doSend(msg.content, [], { raw: true }).catch(() => {});
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [acc.providerId, acc.uuid]
  );

  const exportMd = async () => {
    if (allMessages.length === 0) return;
    try {
      const content = buildConversationMarkdown(t("{0} 单聊记录", displayName), allMessages);
      await api.exportChatMarkdown(t("{0}-对话记录.md", displayName), content);
    } catch (err) {
      setStageError(String(err));
    }
  };

  const newTopic = () => {
    setTopicsOpen(false);
    const go = () => {
      void api
        .clearDirectChat(acc.providerId, acc.uuid)
        .then(acceptSnapshot)
        .catch((err) => setStageError(String(err)));
    };
    if (allMessages.length === 0) {
      go();
      return;
    }
    confirmAction(
      t("新对话"),
      isCue ? t("开始新对话后，当前对话会归档为历史话题，可随时切回。确定继续？") : t("开始新对话会清空当前对话记录，确定继续？"),
      t("新对话"),
      false,
      go
    );
  };

  const switchTopic = async (topicId: string) => {
    setTopicsOpen(false);
    try {
      acceptSnapshot(await api.switchDirectChatTopic(acc.providerId, acc.uuid, topicId));
    } catch (err) {
      notifyInlineError(err);
    }
  };
  const clearOrDeleteTopic = (topicId: string) => {
    setTopicsOpen(false);
    confirmAction(
      t("删除话题"),
      topicId === "__current__" ? t("清空当前对话记录？此操作不可恢复。") : t("删除这个历史话题？此操作不可恢复。"),
      t("删除"),
      true,
      () => {
        void api.deleteDirectChatTopic(acc.providerId, acc.uuid, topicId).then(acceptSnapshot).catch(notifyInlineError);
      }
    );
  };

  const switchToWeb = async () => {
    // v35：iOS 端纯协议单锁——前端不提供任何切回网页模式入口。
    if (platform === "ios") {
      notifyInlineError("iOS 版仅支持纯协议模式，请在电脑端指纹浏览器登录后同步");
      return;
    }
    try {
      // v33.0：后端 set_account_lightweight_chat(false) 会对当前账号只拉起一次独立原生浏览器窗口；
      // 前端不再补 ensure（否则与后端重复，关掉窗口后会被第二个补拉出来）。
      const snap = await api.setAccountLightweightChat(acc.providerId, acc.uuid, false);
      acceptSnapshot(snap);
      forceResyncCurrentFp();
      requestAnimationFrame(() => forceResyncCurrentFp());
    } catch (err) {
      setStageError(String(err));
    }
  };

  const archivedTopics = chat?.archivedTopics ?? [];
  const hasTopics = archivedTopics.length > 0;
  const activeTopicTitle = chat?.activeTopicTitle?.trim() || t("当前对话");
  const canNewTopic = allMessages.length > 0 || Boolean(chat?.threadUrl);

  // v35.5：头像节点用 useMemo 保持引用稳定，避免流式刷新时所有历史消息行因 avatar 新引用而重绘。
  // 依赖签名串（而不是对象引用）：快照每次反序列化都会重建 cueAgents/provider 对象，签名相同即复用同一节点。
  // v39.7：改为轻量字段拼接（不再 JSON.stringify 整组对象/整张头像偏好表，只取 CueAgentAvatar 实际用到的字段）。
  const avatarName = activeCueAgent?.name ?? displayName;
  const avatarSig = [
    isCue ? 1 : 0,
    activeCueAgent?.agentUid ?? "",
    avatarName,
    activeCueAgent?.isManus ? 1 : 0,
    activeCueAgent?.iconType ?? "",
    activeCueAgent?.icon ?? "",
    activeCueAgent?.avatarUrl ?? "",
    displayName,
    acc.avatarUrl ?? "",
    acc.uuid,
    cueAvatarPrefs[activeCueAgent?.agentUid ?? ""] ?? "",
    cueAvatarPrefs[`name:${avatarName}`] ?? "",
    provider?.id ?? "",
    provider?.name ?? "",
    provider?.shortName ?? "",
  ].join("\u0001");
  const bubbleAvatar: React.ReactNode = useMemo(
    () =>
      isCue ? (
        (() => {
          const av = activeCueAgent;
          return (
            <CueAgentAvatar
              prefs={cueAvatarPrefs}
              uid={av?.agentUid}
              name={av?.name ?? displayName}
              isManus={av?.isManus}
              official={{ iconType: av?.iconType, icon: av?.icon, avatarUrl: av?.avatarUrl }}
              size={28}
            />
          );
        })()
      ) : acc.avatarUrl && (acc.avatarUrl.startsWith("data:image/") || acc.avatarUrl.startsWith("http://") || acc.avatarUrl.startsWith("https://")) ? (
        <SafeAvatarImg
          src={acc.avatarUrl}
          className="msg-avatar-img"
          fallback={<ProviderLogo provider={provider} size={22} />}
        />
      ) : (
        <ProviderLogo provider={provider} size={22} />
      ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [avatarSig]
  );

  const typingRow = typing ? (
    <div className="cue-typing-row">
      <span className="typing-dots" aria-hidden="true">
        <i />
        <i />
        <i />
      </span>
      <span>{t("{0} 输入中…", typing.names.join("、"))}</span>
      <button type="button" className="mini-link" onClick={() => void cancel(typing.anchorMsgId)}>
        {t("停止")}
      </button>
    </div>
  ) : null;

  // v35.4（M11）：渲染乐观气泡时，若 allMessages 末尾已有同内容的正式用户气泡（例如快照先于 sendDirectMessage
  // 返回到达），把对应乐观气泡去重隐藏并随快照清理，避免同一句话显示两遍。
  const visibleOptimistic = useMemo(() => {
    if (optimistic.length === 0) return optimistic;
    const tail = allMessages.slice(-(optimistic.length + 2));
    const usedFormal = new Set<string>();
    const kept: GroupChatMessage[] = [];
    for (const om of optimistic) {
      const content = (om.content ?? "").trim();
      const dup = [...tail]
        .reverse()
        .find(
          (m) =>
            m.role === "user" &&
            !usedFormal.has(m.id) &&
            (m.content ?? "").trim() === content
        );
      if (dup) {
        usedFormal.add(dup.id);
        continue;
      }
      kept.push(om);
    }
    return kept.length === optimistic.length ? optimistic : kept;
  }, [allMessages, optimistic]);
  useEffect(() => {
    if (visibleOptimistic !== optimistic) setOptimistic(visibleOptimistic);
  }, [visibleOptimistic, optimistic]);

  // v35.5：「思考中…」占位气泡：若正式快照中已出现对应的 AI 思考/回复气泡则立即隐藏，由真实消息无缝接管。
  const visibleThinking = useMemo(() => {
    if (!thinkingPlaceholder) return null;
    const tail = allMessages.slice(-8);
    let userIdx = -1;
    for (let i = tail.length - 1; i >= 0; i -= 1) {
      const m = tail[i];
      if (m.role === "user" && (m.content ?? "").trim() === thinkingPlaceholder.userText.trim()) {
        userIdx = i;
        break;
      }
    }
    if (userIdx >= 0 && tail.slice(userIdx + 1).some((m) => m.role !== "user")) return null;
    const placeholder: GroupChatMessage = {
      id: thinkingPlaceholder.id,
      role: "assistant",
      sender: null,
      senderName: "",
      content: "",
      createdAtMs: Date.now(),
      status: "sending",
      targets: [],
      error: null,
      media: [],
    };
    return placeholder;
  }, [allMessages, thinkingPlaceholder]);
  useEffect(() => {
    if (thinkingPlaceholder && visibleThinking === null) setThinkingPlaceholder(null);
  }, [thinkingPlaceholder, visibleThinking]);

  // v35.2：把尚未落库的乐观用户气泡接在真实消息末尾（按时间顺序）；v35.5 紧跟 AI「思考中…」占位气泡。
  // v38（H7）：真实消息先套用流式文本覆盖（displayMessages），流式效果与之前一致。
  const messages =
    visibleOptimistic.length > 0 || visibleThinking
      ? [...displayMessages, ...visibleOptimistic, ...(visibleThinking ? [visibleThinking] : [])]
      : displayMessages;

  // v39.7.2：乐观上屏后的发送按钮状态——只要「最后一条用户消息之后」已经出现 AI 的 思考中… / 输入中…（带停止）气泡，
  // 就说明已进入「等对方回复」阶段：右下角发送按钮不再一直转圈/锁死显示「发送中…」，只在实际提交本地 IPC 时转圈；
  // 只看最后一条用户消息之后的助手消息，避免历史遗留的旧 sending/streaming 气泡把按钮长期锁死。
  const awaitingReply = useMemo(() => {
    let lastUserIdx = -1;
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      if (messages[i].role === "user") {
        lastUserIdx = i;
        break;
      }
    }
    return messages
      .slice(lastUserIdx + 1)
      .some(
        (m) =>
          m.role !== "user" &&
          (m.status === "sending" || m.status === "streaming" || m.status === "queued")
      );
  }, [messages]);

  const body = (
    <>
      {stageError ? (
        <div className="inline-error chat-error" role="alert">
          {tBackend(stageError)}
        </div>
      ) : null}
      <MessageList
        snapshot={snapshot}
        owner={owner}
        messages={messages}
        historyStart={historyStart}
        providerId={acc.providerId}
        accountUuid={acc.uuid}
        variant="direct"
        displayName={displayName}
        avatar={bubbleAvatar}
        cueAgents={isCue ? cueAgents : undefined}
        cueActiveAgent={isCue ? activeCueAgent : undefined}
        searchQuery={searchQuery}
        typingRow={typingRow}
        compact={compact}
        emptyTitle={
          isCue
            ? t("{0} 原生单聊已就绪", provider?.shortName ?? "Cue")
            : acc.providerId === "pickle"
              ? t("{0} 原生协议单聊已就绪", provider?.shortName ?? "Pickle")
              : t("{0} 原生轻量单聊已就绪", provider?.shortName ?? acc.providerId)
        }
        emptyDesc={
          acc.providerId === "pickle"
            ? t("已直连 Pickle 协议（独立设备身份 / 独立代理 / SSE 流式回复），支持图片、附件与授权审批卡片。")
            : acc.providerId === "muse"
            ? t("已直连 Muse 协议，支持实时流式回复与图片/文件附件。")
            : acc.providerId === "hark"
              ? t("已直连 Hark 协议，支持实时流式回复。")
              : acc.providerId === "dot"
                ? t("已通过 OpenAI 官方 OAuth 授权直连 ChatGPT Dot，支持实时流式单聊与多 AI 群聊协同。")
                : acc.providerId === "gemini"
                  ? t("已接入 Gemini 原生协议，支持流式对话与附件上传。")
                  : acc.providerId === "xiaodou"
                    ? t("已直连小豆 App 原生协议，支持实时流式单聊。")
                    : t("直接发送消息即可一对一对话，支持流式协议回复。")
        }
        onCancel={(id) => void cancel(id)}
        onRetry={(id) => void retry(id)}
        onApproval={(id, decision) => void approve(id, decision)}
        onResend={resend}
        approvalBusy={approvalBusy}
        onQuote={onQuote}
        onDeleteMessages={deleteMessages}
      />
      <Composer
        draftKey={`${acc.providerId}:${acc.uuid}`}
        providerId={acc.providerId}
        placeholder=""
        sending={sending && !awaitingReply}
        compact={compact}
        isIos={platform === "ios"}
        quote={quote}
        onCancelQuote={cancelQuote}
        mentionCandidates={mentionCandidates}
        dropHandlerRef={composerDropRef}
        onSend={doSend}
        onError={(m) => setStageError(m)}
      />
    </>
  );

  if (compact) {
    return (
      <div
        className={`direct-pane compact${dragFilesOver ? " is-drag-over" : ""}`}
        data-direct-provider={acc.providerId}
        data-cue-uuid={acc.uuid}
        {...paneDropProps}
      >
        {body}
      </div>
    );
  }

  const iosChatSubtitle = `${t("协议")}${
    proxyLatency && proxyLatency.status === "ok" && typeof proxyLatency.latencyMs === "number"
      ? ` · ${Math.max(0, Math.round(proxyLatency.latencyMs))} ms`
      : ""
  }`;

  return (
    <div
      className={`direct-pane${dragFilesOver ? " is-drag-over" : ""}`}
      data-direct-provider={acc.providerId}
      data-cue-uuid={acc.uuid}
      {...paneDropProps}
    >
      {platform === "ios" ? (
        <>
        <header className="pane-header ios-chat-header">
          <button type="button" className="ios-chat-back" onClick={() => closeIosChat()} aria-label={t("返回")}>
            <Icon name="chevron-left" size={22} strokeWidth={2.4} />
            <span>{t("返回")}</span>
          </button>
          <div className="ios-chat-title">
            <div className="ios-chat-name">{displayName}</div>
            <div className="ios-chat-sub">{iosChatSubtitle}</div>
          </div>
          <div className="ios-chat-actions">
            {canManualSync ? (
              <button
                type="button"
                className={`ios-chat-sync${syncBusy ? " spinning" : ""}`}
                disabled={syncBusy}
                onClick={() => setSyncMenuOpen((v) => !v)}
                aria-label={t("同步")}
                aria-expanded={syncMenuOpen}
                title={t("同步")}
              >
                <Icon name="refresh" size={19} strokeWidth={2.1} />
              </button>
            ) : null}
            <button
              type="button"
              className="ios-chat-more"
              onClick={() =>
                void setModal({ kind: "account", mode: "rename", providerId: acc.providerId, account: acc })
              }
              aria-label={t("账号设置")}
              title={t("账号设置")}
            >
              <Icon name="more" size={20} />
            </button>
          </div>
        </header>
        {syncMenuOpen ? (
          <IosSyncMenu
            busy={syncBusy}
            onClose={() => setSyncMenuOpen(false)}
            onComputerSync={(windowMs, force) => void doDirectSync("computer", windowMs, force)}
            onWebSync={(windowMs, force) => void doDirectSync("web", windowMs, force)}
          />
        ) : null}
        </>
      ) : (
      <header className="pane-header">
        <div className="pane-head-left">
          <PresenceDot state={presence.state} title={presence.label} />
          <span className="pane-title">{displayName}</span>
          {/* v35.1：浅灰底短名称胶囊只显示极简短名，去掉重复的「· 协议 / 原生协议」绿色长胶囊 */}
          <span className="tag" title={provider?.name ?? provider?.shortName ?? acc.providerId}>
            {provider?.shortName ?? acc.providerId}
          </span>
          {supportsMode ? (
            <Segmented
              ariaLabel={t("对话模式切换")}
              options={[
                { value: "proto", label: t("协议"), tone: "proto" },
                { value: "web", label: t("网页"), tone: "web" },
              ]}
              value="proto"
              onChange={(v) => {
                if (v === "web") void switchToWeb();
              }}
            />
          ) : null}
          {presence.state === "limited" ? (
            <button
              type="button"
              className="pill-pill critical"
              title={t("当前账号已达限额，点击智能切到有余量的账号")}
              onClick={() => {
                const best = findBestAvailableAccount(snapshot, acc.providerId, acc.uuid);
                if (best) void switchToAccount(best.providerId, best.uuid);
              }}
            >
              {t("已限额{0} · 智能切号", resetShort ? ` · ${resetShort}` : "")}
            </button>
          ) : quotaPill ? (
            <span className={`pill-pill pane-quota ${quotaState.status}`} title={quotaPill}>
              {quotaPill}
            </span>
          ) : null}
          {routeLabel ? (
            <span className="pill-pill route" title={routeLabel}>
              {routeShort}
            </span>
          ) : null}
          {platform === "windows" ? (
            <span className={`pill-pill fp ${fpState.state?.customSeed ? "custom" : ""}`} title={t("当前指纹种子号")}>
              FP #{fpState.state ? fpState.state.seed : "…"}
            </span>
          ) : null}
        </div>
        <div className="pane-head-actions">
          <IconButton name="search" className="hdr-sec1" title={t("搜索当前对话")} active={searchOpen} onClick={() => setSearchOpen((v) => !v)} />
          <IconButton name="download" className="hdr-sec1" title={t("导出为 Markdown")} disabled={allMessages.length === 0} onClick={() => void exportMd()} />
          {hasTopics ? (
            <div className="topics-wrap hdr-sec2" ref={topicsRef}>
              <button type="button" className={`hdr-btn ${topicsOpen ? "active" : ""}`} onClick={() => setTopicsOpen((v) => !v)} title={t("切换历史话题")}>
                <Icon name="history" size={14} />
                <span>{t("话题({0})", archivedTopics.length)}</span>
              </button>
              {topicsOpen ? (
                <div className="topics-popover" role="menu">
                  <div className="topics-head">
                    <span>{t("历史话题 ({0})", archivedTopics.length)}</span>
                    <button type="button" className="mini-link" onClick={() => setTopicsOpen(false)}>
                      {t("关闭")}
                    </button>
                  </div>
                  <div className="topic-item active">
                    <div className="topic-main">
                      <div className="topic-title">{activeTopicTitle}</div>
                      <div className="topic-meta">{t("进行中 · {0} 条消息", allMessages.length + historyStart)}</div>
                    </div>
                    {allMessages.length > 0 ? (
                      <button type="button" className="mini-link danger" onClick={() => clearOrDeleteTopic("__current__")}>
                        {t("清空")}
                      </button>
                    ) : null}
                  </div>
                  {archivedTopics.map((tp) => (
                    <div key={tp.id} className="topic-item">
                      <button type="button" className="topic-pick" onClick={() => void switchTopic(tp.id)}>
                        <div className="topic-title">{tp.title}</div>
                        <div className="topic-meta">
                          {tp.messages.length > 0
                            ? t("{0} · {1} 条消息", formatChatDividerTime(tp.updatedAtMs), tp.messages.length)
                            : formatChatDividerTime(tp.updatedAtMs)}
                        </div>
                      </button>
                      <button type="button" className="mini-link danger" title={t("删除话题")} onClick={() => clearOrDeleteTopic(tp.id)}>
                        <Icon name="close" size={11} strokeWidth={2.4} />
                      </button>
                    </div>
                  ))}
                </div>
              ) : null}
            </div>
          ) : null}
          <button type="button" className="hdr-btn hdr-sec2" disabled={!canNewTopic} onClick={newTopic} title={t("新对话")}>
            {t("新对话")}
          </button>
          <IconButton
            name="refresh"
            className="hdr-sec1"
            title={t("刷新额度与连接状态")}
            onClick={() => {
              void api
                .refreshCueAccountStatus(acc.uuid)
                .then(acceptSnapshot)
                .catch((err) => notifyInlineError(err));
            }}
          />
          <IconButton name="more" className="hdr-sec2" title={t("展开详情面板")} onClick={() => toggleDetailDrawer()} />
          {/* v33.0：单屏顶栏 × —— 只清空右侧舞台，不关闭/不休眠该账号或浏览器窗口 */}
          <IconButton name="close" className="hdr-close" title={t("关闭右侧屏幕")} onClick={() => clearStage()} />
        </div>
      </header>
      )}

      {isCue ? <CueHeaderBar acc={acc} snapshot={snapshot} /> : null}

      {searchOpen ? (
        <div className="chat-search-bar">
          <Icon name="search" size={13} />
          <input
            className="chat-search-input"
            placeholder={t("搜索当前对话消息内容…")}
            value={searchQuery}
            onChange={(ev) => setSearchQuery(ev.target.value)}
            autoFocus
          />
          <button type="button" className="mini-link" onClick={() => { setSearchOpen(false); setSearchQuery(""); }}>
            {t("关闭")}
          </button>
        </div>
      ) : null}

      {body}
    </div>
  );
}

export function clearComposerDraft(providerId: string, uuid: string): void {
  clearDraft(`${providerId}:${uuid}`);
}

export { Spinner, IconButton };
