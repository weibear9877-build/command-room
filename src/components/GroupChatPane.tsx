import { useCallback, useEffect, useMemo, useState } from "react";
import type { DirectUploadAttachment, GroupChatMessage, GroupChatRecord, ManagerSnapshot } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, clearStage, confirmAction, notifyInlineError, setModal, toggleDetailDrawer } from "../lib/store";
import { formatChatDividerTime } from "../lib/format";
import { localizeAccountAlias } from "../lib/quota";
import { MessageList } from "./MessageList";
import { Composer } from "./Composer";
import { AccountAvatar, IconButton, ProviderLogo, Segmented } from "./common";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";

function GroupAvatar({ snapshot, group, size = 34 }: { snapshot: ManagerSnapshot; group: GroupChatRecord; size?: number }) {
  const members = group.members.slice(0, 4);
  const cell = Math.floor((size - 4) / 2);
  return (
    <span className="group-avatar" style={{ width: size, height: size }}>
      {members.map((m, i) => {
        const acc = snapshot.accounts.find((a) => a.providerId === m.providerId && a.uuid === m.uuid);
        const prov = snapshot.providers.find((p) => p.id === m.providerId);
        return (
          <span key={`${m.providerId}:${m.uuid}`} className="group-avatar-cell" style={{ width: cell, height: cell, order: i }}>
            {acc?.avatarUrl ? <img src={acc.avatarUrl} alt="" className="avatar-img" draggable={false} /> : acc ? <span className="group-avatar-initial">{localizeAccountAlias(acc.alias)[0]?.toUpperCase()}</span> : <ProviderLogo provider={prov} size={cell - 4} />}
          </span>
        );
      })}
    </span>
  );
}

export function GroupChatPane({ group, snapshot }: { group: GroupChatRecord; snapshot: ManagerSnapshot }) {
  const [sending, setSending] = useState(false);
  const [error, setError] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [approvalBusy, setApprovalBusy] = useState(false);
  const owner = `group:${group.id}`;
  const historyStart = snapshot.historyStarts?.[owner] ?? 0;
  const messages = group.messages;
  const workflowMode = group.workflowMode ?? "parallel";
  const busyMembers = useMemo(
    () =>
      messages
        .filter((m) => m.role !== "user" && ["queued", "sending", "streaming"].includes(m.status))
        .map((m) => m.senderName || t("AI")),
    [messages]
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
    async (text: string, attachments: DirectUploadAttachment[]) => {
      setSending(true);
      setError("");
      try {
        const snap = await api.sendGroupMessage({
          groupId,
          content: text,
          targetMembers: null,
          autoChannels: null,
          attachments: attachments.length > 0 ? attachments : undefined,
          replyToId: null,
        });
        acceptSnapshot(snap);
      } catch (err) {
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
      void doSend(msg.content, []).catch(() => {});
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
          </span>
        );
      })}
      <span className="member-chip muted">{t("{0} 个成员", group.members.length)}</span>
    </div>
  );

  return (
    <div className="group-pane">
      <header className="pane-header wx-drag-region">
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
        messages={messages}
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
      />
      <Composer
        draftKey={`group:${group.id}`}
        providerId="__group__"
        placeholder={t("给 {0} 发消息", group.name)}
        sending={sending}
        onSend={doSend}
        onError={(m) => setError(m)}
      />
    </div>
  );
}
