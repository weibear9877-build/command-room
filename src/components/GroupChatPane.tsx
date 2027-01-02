import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { DirectUploadAttachment, GroupChatMessage, GroupChatRecord, ManagerSnapshot } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, applyStreamOverrides, clearStage, closeIosChat, confirmAction, notifyInlineError, setModal, toggleDetailDrawer, useStore } from "../lib/store";
import { useIosEdgeSwipe } from "../lib/ios";
import { formatChatDividerTime } from "../lib/format";
import { localizeAccountAlias } from "../lib/quota";
import { buildQuotedContent, type QuotedMessage } from "../lib/replyQuote";
import { kickGroupMember } from "../lib/groupMembers";
import { MessageList } from "./MessageList";
import { IosSyncMenu } from "./IosSyncMenu";
import { Composer } from "./Composer";
import { AccountAvatar, GroupAvatar, IconButton, ProviderLogo, Segmented } from "./common";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";

type GroupOptimisticBatch = {
  tempId: string;
  userMsg: GroupChatMessage;
  placeholders: GroupChatMessage[];
  /** 发送前正式消息里同内容用户气泡的数量（用于判断正式快照已接管后隐藏乐观气泡） */
  prevMatchCount: number;
};

export function GroupChatPane({ group, snapshot }: { group: GroupChatRecord; snapshot: ManagerSnapshot }) {
  // v37：iOS 群聊详情页左边缘右滑返回主列表（桌面端不绑定，零开销）。
  useIosEdgeSwipe(() => closeIosChat(), snapshot.platform === "ios");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  // v36.1：群聊乐观秒上屏（对齐单聊）：点击发送瞬间立即渲染自己的蓝气泡 + 各回复成员的「思考中…」占位。
  const [optimisticBatches, setOptimisticBatches] = useState<GroupOptimisticBatch[]>([]);
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const groupRef = useRef(group);
  groupRef.current = group;
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [approvalBusy, setApprovalBusy] = useState(false);
  // V1.1.23（第 1 项）：iOS 群聊页右上角「↻」—— 单点弹出苹果风圆角毛玻璃 6 项同步菜单。
  const [groupSyncBusy, setGroupSyncBusy] = useState(false);
  const [groupSyncMenuOpen, setGroupSyncMenuOpen] = useState(false);
  const doGroupSync = useCallback(
    async (source: "computer" | "web", windowMs: number | null, force: boolean) => {
      if (groupSyncBusy) return;
      setGroupSyncBusy(true);
      try {
        const res =
          source === "web"
            ? await api.refreshGroupChatIncremental(group.id, windowMs, force)
            : await api.syncFromPhoneNow(windowMs, force);
        if (res?.message) notifyInlineError(res.message);
      } catch (err) {
        notifyInlineError(err);
      } finally {
        setGroupSyncBusy(false);
        try {
          acceptSnapshot(await api.getManagerState());
        } catch {
          /* 快照事件仍会自动推送 */
        }
      }
    },
    [groupSyncBusy, group.id]
  );
  // v39.7.1：整个群聊会话窗口（含聊天区任意位置）拖入本地文件 → 交给本面板自己的 Composer 作为待发附件。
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
  // v39.2：群聊引用回复（独立于 ManagerSnapshot；引用气泡全文不截断）
  const [quote, setQuote] = useState<QuotedMessage | null>(null);
  const quoteRef = useRef<QuotedMessage | null>(null);
  quoteRef.current = quote;
  const onQuote = useCallback((q: QuotedMessage) => setQuote(q), []);
  const cancelQuote = useCallback(() => setQuote(null), []);
  // v39.7（第 13 项）：删除群聊消息（单条 / 多选）——乐观临时批次同步剔除，再调后端按 ID 删除并刷新快照。
  const deleteMessages = async (ids: string[]) => {
    const idSet = new Set(ids);
    setOptimisticBatches((prev) =>
      prev.filter((b) => !idSet.has(b.tempId) && !b.placeholders.some((p) => idSet.has(p.id)))
    );
    setQuote((cur) => (cur && idSet.has(cur.id) ? null : cur));
    try {
      const snap = await api.deleteGroupMessages(group.id, ids);
      acceptSnapshot(snap);
    } catch (err) {
      notifyInlineError(err);
    }
  };
  const owner = `group:${group.id}`;
  const historyStart = snapshot.historyStarts?.[owner] ?? 0;
  // v38（H7）：流式文本覆盖（60fps 只更新这个独立槽位，不再重建整份 snapshot）。
  const streamText = useStore((s) => s.streamText);
  const messages = group.messages;
  const workflowMode = group.workflowMode ?? "parallel";
  const formalMessages = useMemo(
    () => applyStreamOverrides(owner, group.messages, streamText),
    [owner, group.messages, streamText]
  );
  // 正式快照中同内容用户消息数量已增加 → 正式气泡已接管，移除对应乐观批次（避免同一句话显示两遍）。
  const visibleBatches = useMemo(() => {
    if (optimisticBatches.length === 0) return optimisticBatches;
    return optimisticBatches.filter((b) => {
      const text = (b.userMsg.content ?? "").trim();
      const count = formalMessages.filter((m) => m.role === "user" && (m.content ?? "").trim() === text).length;
      return count <= b.prevMatchCount;
    });
  }, [optimisticBatches, formalMessages]);
  useEffect(() => {
    if (visibleBatches !== optimisticBatches && visibleBatches.length !== optimisticBatches.length) {
      setOptimisticBatches(visibleBatches);
    }
  }, [visibleBatches, optimisticBatches]);
  useEffect(() => {
    setOptimisticBatches([]);
    setQuote(null);
  }, [group.id]);
  const optimisticMessages = useMemo(
    () => visibleBatches.flatMap((b) => [b.userMsg, ...b.placeholders]),
    [visibleBatches]
  );
  const renderedMessages = optimisticMessages.length > 0 ? [...formalMessages, ...optimisticMessages] : formalMessages;
  const busyMembers = useMemo(
    () =>
      renderedMessages
        .filter((m) => m.role !== "user" && ["queued", "sending", "streaming"].includes(m.status))
        .map((m) => m.senderName || t("AI")),
    [renderedMessages]
  );
  const typingNames = Array.from(new Set(busyMembers));

  useEffect(() => {
    setError("");
    setSearchOpen(false);
    setSearchQuery("");
  }, [group.id]);

  // v35.5：回调引用稳定，配合 MessageList 的 React.memo 历史消息行（流式刷新不重绘已定稿行）。
  const groupId = group.id;
  const doSend = useCallback(
    async (text: string, attachments: DirectUploadAttachment[], opts?: { raw?: boolean }) => {
      setSending(true);
      setError("");
      // v39.2：仅当用户主动点了「引用」才拼引用全文；普通群聊保持原文发送。
      const activeQuote = opts?.raw ? null : quoteRef.current;
      const outgoing = activeQuote ? buildQuotedContent(activeQuote, text) : text;
      const tempId = `optimistic-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const now = Date.now();
      // v36.1 乐观上屏：用户蓝气泡 + 每个预期回复成员的「思考中…」占位（带 sender，气泡显示成员头像与备注名）。
      const optimisticUser: GroupChatMessage = {
        id: tempId,
        role: "user",
        sender: null,
        senderName: "",
        content: outgoing,
        createdAtMs: now,
        status: "done",
        targets: [],
        error: null,
        media: attachments.map((att, idx) => {
          const isImage = Boolean(att.mimeType?.startsWith("image/"));
          return {
            kind: isImage ? "image" : "file",
            url: isImage ? `data:${att.mimeType || "image/png"};base64,${att.dataBase64}` : "",
            mimeType: att.mimeType || null,
            name: att.name || `attachment-${idx + 1}`,
            sizeBytes: att.size ?? null,
          };
        }),
      };
      const snapNow = snapshotRef.current;
      const grpNow = snapNow.groupChats?.find((g) => g.id === groupId) ?? groupRef.current;
      const membersNow = grpNow?.members ?? [];
      const aliasOf = (m: { providerId: string; uuid: string }) => {
        const acc = snapNow.accounts.find((a) => a.providerId === m.providerId && a.uuid === m.uuid);
        return acc ? localizeAccountAlias(acc.alias) : m.uuid.slice(0, 6);
      };
      // 文本里 @ 了具体成员就只给这些成员占位，否则给全部成员占位（与后端并行群发一致）。
      const lowerText = text.toLowerCase();
      const mentioned = membersNow.filter((m) => {
        const alias = aliasOf(m);
        return Boolean(alias) && lowerText.includes(`@${alias.toLowerCase()}`);
      });
      const replyTargets = mentioned.length > 0 ? mentioned : membersNow;
      const placeholders: GroupChatMessage[] = replyTargets.map((m, i) => ({
        id: `optimistic-thinking-${now}-${i}-${Math.random().toString(36).slice(2, 6)}`,
        role: "assistant",
        sender: m,
        senderName: aliasOf(m),
        content: "",
        createdAtMs: now + i + 1,
        status: "sending",
        targets: [],
        error: null,
        media: [],
      }));
      const prevMatchCount = (grpNow?.messages ?? []).filter(
        (m) => m.role === "user" && (m.content ?? "").trim() === outgoing.trim()
      ).length;
      setOptimisticBatches((prev) => [...prev, { tempId, userMsg: optimisticUser, placeholders, prevMatchCount }]);
      try {
        const snap = await api.sendGroupMessage({
          groupId,
          content: outgoing,
          targetMembers: null,
          autoChannels: null,
          attachments: attachments.length > 0 ? attachments : undefined,
          replyToId: activeQuote && !activeQuote.id.startsWith("optimistic-") ? activeQuote.id : null,
        });
        // 正式快照已包含用户气泡与各成员的 queued 占位 → 撤下乐观批次，无缝交给正式消息。
        setOptimisticBatches((prev) => prev.filter((b) => b.tempId !== tempId));
        acceptSnapshot(snap);
        // v39.2：发送完成后自动清空引用条（若期间用户又换了引用目标则不动）
        if (activeQuote) setQuote((cur) => (cur && cur.id === activeQuote.id ? null : cur));
      } catch (err) {
        setOptimisticBatches((prev) => prev.filter((b) => b.tempId !== tempId));
        setError(String(err));
        notifyInlineError(err);
        throw err;
      } finally {
        setSending(false);
      }
    },
    [groupId]
  );

  const stop = useCallback(async () => {
    try {
      acceptSnapshot(await api.stopGroupRelay(groupId));
    } catch (err) {
      notifyInlineError(err);
    }
  }, [groupId]);

  const retry = useCallback(
    async (msgId: string) => {
      try {
        acceptSnapshot(await api.retryGroupMessage(groupId, msgId));
      } catch (err) {
        notifyInlineError(err);
      }
    },
    [groupId]
  );

  const approve = useCallback(
    async (msgId: string, decision: string, inputText?: string | null) => {
      if (approvalBusy) return;
      setApprovalBusy(true);
      try {
        acceptSnapshot(await api.resolveGroupApproval(groupId, msgId, decision, inputText ?? null));
      } catch (err) {
        notifyInlineError(err);
      } finally {
        setApprovalBusy(false);
      }
    },
    [groupId, approvalBusy]
  );

  const syncReply = useCallback(
    async (msgId: string) => {
      try {
        acceptSnapshot(await api.syncGroupMessageReply(groupId, msgId));
      } catch (err) {
        notifyInlineError(err);
      }
    },
    [groupId]
  );

  const resend = useCallback(
    (msg: GroupChatMessage) => {
      // v39.2：重发按原始内容直发，不再叠加当前引用
      void doSend(msg.content, [], { raw: true }).catch(() => {});
    },
    [doSend]
  );
  const onCancelMsg = useCallback((_msgId: string) => void stop(), [stop]);
  const onRetryMsg = useCallback((id: string) => void retry(id), [retry]);
  const onApproveMsg = useCallback(
    (id: string, decision: string, inputText?: string | null) => void approve(id, decision, inputText),
    [approve]
  );
  const onSyncReplyMsg = useCallback((id: string) => void syncReply(id), [syncReply]);
  const groupAvatar = useMemo(() => <Icon name="group" size={16} />, []);
  // v39.6.5：@ 候选成员——与 aliasOf 保持一致（本地化后的账号备注名）；sub 放平台短名。
  const mentionCandidates = useMemo(
    () =>
      group.members.map((m) => {
        const acc = snapshot.accounts.find((a) => a.providerId === m.providerId && a.uuid === m.uuid);
        const prov = snapshot.providers.find((p) => p.id === m.providerId);
        return {
          id: `${m.providerId}:${m.uuid}`,
          label: acc ? localizeAccountAlias(acc.alias) : m.uuid.slice(0, 6),
          sub: prov?.shortName ?? m.providerId,
        };
      }),
    [group.members, snapshot.accounts, snapshot.providers]
  );

  const exportMd = async () => {
    if (messages.length === 0) return;
    const lines = [`# ${group.name} 群聊记录`, ""];
    for (const m of messages) {
      const who = m.role === "user" ? t("我") : m.senderName || "AI";
      lines.push(`## ${who} · ${formatChatDividerTime(m.createdAtMs)}`, "", m.content.trim(), "");
    }
    try {
      await api.exportChatMarkdown(t("{0}-群聊记录.md", group.name), lines.join("\n"));
    } catch (err) {
      setError(String(err));
    }
  };

  const newTopic = () => {
    confirmAction(
      t("开始新话题"),
      t("将清空群聊当前可见消息并开启新话题。共享上下文会保留，成员与工作流设置不变。"),
      t("保留上下文并新开"),
      false,
      () => {
        void api.startGroupNewTopic(group.id, true).then(acceptSnapshot).catch(notifyInlineError);
      }
    );
  };

  const clearMessages = () => {
    confirmAction(t("清空群聊记录"), t("确定清空该群聊的全部消息记录吗？此操作不可恢复。"), t("清空"), true, () => {
      void api.clearGroupMessages(group.id).then(acceptSnapshot).catch(notifyInlineError);
    });
  };

  const typingRow =
    typingNames.length > 0 ? (
      <div className="cue-typing-row">
        <span className="typing-dots" aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
        <span>{t("{0} 输入中…", typingNames.join("、"))}</span>
        <button type="button" className="mini-link" onClick={() => void stop()}>
          {t("停止")}
        </button>
      </div>
    ) : null;

  const memberChips = (
    <div className="group-members-row">
      {group.members.map((m) => {
        const acc = snapshot.accounts.find((a) => a.providerId === m.providerId && a.uuid === m.uuid);
        const prov = snapshot.providers.find((p) => p.id === m.providerId);
        return (
          <span key={`${m.providerId}:${m.uuid}`} className="member-chip" title={`${acc ? localizeAccountAlias(acc.alias) : m.uuid} · ${prov?.shortName ?? m.providerId}`}>
            {acc ? (
              <AccountAvatar acc={acc} provider={prov} size={18} showLogo={false} />
            ) : (
              <ProviderLogo provider={prov} size={14} />
            )}
            <span>{acc ? localizeAccountAlias(acc.alias) : m.uuid}</span>
            {snapshot.platform === "ios" ? (
              // v39.7.5：iOS 群详情对应位置（顶部成员条）——每位成员一个轻量 × 一键移出（至少保留 1 人保护）。
              <button
                type="button"
                className="member-chip-kick"
                title={group.members.length <= 1 ? t("群聊至少需要保留 1 个成员") : t("移出该成员")}
                aria-label={t("移出该成员")}
                onClick={(ev) => {
                  ev.stopPropagation();
                  kickGroupMember(snapshot, group, m);
                }}
              >
                ×
              </button>
            ) : null}
          </span>
        );
      })}
      <span className="member-chip muted">{t("{0} 个成员", group.members.length)}</span>
    </div>
  );

  return (
    <div className={`group-pane${dragFilesOver ? " is-drag-over" : ""}`} {...paneDropProps}>
      {snapshot.platform === "ios" ? (
        <>
        <header className="pane-header ios-chat-header">
          <button type="button" className="ios-chat-back" onClick={() => closeIosChat()} aria-label={t("返回")}>
            <Icon name="chevron-left" size={22} strokeWidth={2.4} />
            <span>{t("返回")}</span>
          </button>
          <div className="ios-chat-title">
            <div className="ios-chat-name">{group.name}</div>
            <div className="ios-chat-sub">{t("群聊 · {0} 人", group.members.length)}</div>
          </div>
          <div className="ios-chat-actions">
            <button
              type="button"
              className={`ios-chat-sync${groupSyncBusy ? " spinning" : ""}`}
              disabled={groupSyncBusy}
              onClick={() => setGroupSyncMenuOpen((v) => !v)}
              aria-label={t("同步")}
              aria-expanded={groupSyncMenuOpen}
              title={t("同步")}
            >
              <Icon name="refresh" size={19} strokeWidth={2.1} />
            </button>
          </div>
        </header>
        {groupSyncMenuOpen ? (
          <IosSyncMenu
            busy={groupSyncBusy}
            onClose={() => setGroupSyncMenuOpen(false)}
            onComputerSync={(windowMs, force) => void doGroupSync("computer", windowMs, force)}
            onWebSync={(windowMs, force) => void doGroupSync("web", windowMs, force)}
          />
        ) : null}
        </>
      ) : (
      <header className="pane-header">
        <div className="pane-head-left">
          <GroupAvatar snapshot={snapshot} group={group} size={26} />
          <span className="pane-title">{group.name}</span>
          <span className="tag group">{t("群({0})", group.members.length)}</span>
          <Segmented
            ariaLabel={t("群聊工作流")}
            value={workflowMode}
            onChange={(mode) => {
              void api
                .updateGroupWorkflow({
                  groupId: group.id,
                  workflowMode: mode,
                  maxRelayHops: group.maxRelayHops ?? 2,
                  commander: group.commander ?? null,
                })
                .then(acceptSnapshot)
                .catch(notifyInlineError);
            }}
            options={[
              { value: "parallel", label: t("并行"), title: t("并行广播") },
              { value: "review", label: t("评审"), title: t("串行交叉评审") },
              { value: "a2a_relay", label: t("接力"), title: t("接力协同 (A2A)") },
              { value: "commander", label: t("指挥官"), title: t("指挥官派活") },
            ]}
          />
        </div>
        <div className="pane-head-actions">
          <IconButton name="search" className="hdr-sec1" title={t("搜索当前群聊")} active={searchOpen} onClick={() => setSearchOpen((v) => !v)} />
          <IconButton name="download" className="hdr-sec1" title={t("导出为 Markdown")} disabled={messages.length === 0} onClick={() => void exportMd()} />
          <button type="button" className="hdr-btn hdr-sec2" onClick={newTopic} title={t("开始新话题")}>
            {t("新话题")}
          </button>
          <IconButton name="edit" className="hdr-sec2" title={t("编辑群名与成员")} onClick={() => void setModal({ kind: "group", group })} />
          <IconButton name="trash" className="hdr-sec2" title={t("清空群聊记录")} disabled={messages.length === 0} onClick={clearMessages} />
          <IconButton name="more" className="hdr-sec2" title={t("展开详情面板")} onClick={() => toggleDetailDrawer()} />
          {/* v33.0：单屏顶栏 × —— 只清空右侧舞台（保留群聊记录与全部账号） */}
          <IconButton name="close" className="hdr-close" title={t("关闭右侧屏幕")} onClick={() => clearStage()} />
        </div>
      </header>
      )}
      {memberChips}
      {searchOpen ? (
        <div className="chat-search-bar">
          <Icon name="search" size={13} />
          <input
            className="chat-search-input"
            placeholder={t("搜索当前群聊消息内容…")}
            value={searchQuery}
            onChange={(ev) => setSearchQuery(ev.target.value)}
            autoFocus
          />
          <button
            type="button"
            className="mini-link"
            onClick={() => {
              setSearchOpen(false);
              setSearchQuery("");
            }}
          >
            {t("关闭")}
          </button>
        </div>
      ) : null}
      {error ? (
        <div className="inline-error chat-error" role="alert">
          {tBackend(error)}
        </div>
      ) : null}
      <MessageList
        snapshot={snapshot}
        owner={owner}
        messages={renderedMessages}
        historyStart={historyStart}
        providerId="__group__"
        accountUuid={group.id}
        variant="group"
        displayName={group.name}
        avatar={groupAvatar}
        searchQuery={searchQuery}
        typingRow={typingRow}
        emptyTitle={t("开始和 {0} 位 AI 成员协同", group.members.length)}
        emptyDesc={t("直接发送消息即可让全部成员并行/按工作流派发回复；所有协议与网页账号都可以混编入群。")}
        onCancel={onCancelMsg}
        onRetry={onRetryMsg}
        onApproval={onApproveMsg}
        onSyncGroupReply={onSyncReplyMsg}
        onResend={resend}
        approvalBusy={approvalBusy}
        onQuote={onQuote}
        onDeleteMessages={deleteMessages}
      />
      <Composer
        draftKey={`group:${group.id}`}
        providerId="__group__"
        placeholder=""
        sending={sending}
        isIos={snapshot.platform === "ios"}
        quote={quote}
        onCancelQuote={cancelQuote}
        mentionCandidates={mentionCandidates}
        dropHandlerRef={composerDropRef}
        onSend={doSend}
        onError={(m) => setError(m)}
      />
    </div>
  );
}
