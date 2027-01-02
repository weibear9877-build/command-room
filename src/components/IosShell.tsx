import React, { useCallback, useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import type { AccountProxyLatency, AccountRecord, GroupChatMessage, GroupChatRecord, ManagerSnapshot, ProviderInfo } from "../types";
import { onEvent } from "../lib/ipc";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  closeIosChat,
  closeModal,
  notifyInlineError,
  refreshProxyLatencies,
  selectGroup,
  setIosTab,
  setModal,
  switchToAccount,
  useStore,
  type IosTab,
} from "../lib/store";
import { useIosTabSwipe, useIosViewportFit } from "../lib/ios";
import { latestMessageTimestamp } from "../lib/format";
import { buildSidebarQuotaSummary, localizeAccountAlias, resolveAccountPresence, resolveQuotaState } from "../lib/quota";
import { AccountAvatar, appPortalTarget, GroupAvatar, IosSheet } from "./common";
import { Icon } from "./Icons";
import { IosTabBar } from "./IosTabBar";
import { IosSwipeRow, type IosSwipeAction } from "./IosSwipeRow";
import { IosSettingsPane, iosSettingsSubTitle, type IosSettingsSub } from "./IosSettingsPane";
import { CueAgentAvatarModal } from "./CueHeaderBar";
import { SyncPane } from "./SyncPane";
import { Stage } from "./Stage";
import { IosMailAddSheet, IosMailPane } from "./IosMailPane";
import type { MailAccount } from "../lib/ipc";
import { t, tBackend } from "../i18n";

const PINNED_KEY = "maam.desktop.pinnedIds";
// v38（需求 14）：iOS「仅从消息列表移出」的会话隐藏记录（key → 隐藏时的最后消息时间戳；本地持久化）。
const HIDDEN_CONVS_KEY = "maam.ios.hiddenConversations.v1";
// v39.7：通讯录分类折叠状态（sectionKey → true = 已折叠；本地持久化）。
const CONTACT_COLLAPSED_KEY = "maam.ios.contactCollapsed.v1";
const TAB_ORDER: IosTab[] = ["messages", "contacts", "sync", "settings"];

function loadCollapsedSections(): Set<string> {
  try {
    const raw = localStorage.getItem(CONTACT_COLLAPSED_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    return new Set(Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

function saveCollapsedSections(next: Set<string>): void {
  try {
    localStorage.setItem(CONTACT_COLLAPSED_KEY, JSON.stringify([...next]));
  } catch {
    // ignore
  }
}

/** v39.7：iOS 底部行动表（portal 挂到 .app 顶层，z-index 高于底部 Tab 栏，不被裁剪）。 */
/** v39.7：通讯录账号行的代理延迟小标签（与桌面侧栏 LatencyBadge 同阈值同配色；未测/测速中不占位）。 */
function IosLatencyTag({ latency }: { latency?: AccountProxyLatency }) {
  if (!latency || latency.status === "pending") return null;
  let level = "direct";
  let text = t("直连");
  let title = t("该账号未配置代理（直连，无延迟数据）");
  if (latency.status === "direct") {
    level = "direct";
    text = t("直连");
  } else if (latency.status === "ok" && typeof latency.latencyMs === "number") {
    const ms = Math.max(0, Math.round(latency.latencyMs));
    text = `${ms}ms`;
    if (ms < 300) {
      level = "fast";
      title = t("当前配置代理延迟约 {0} ms（畅通）", ms);
    } else if (ms < 800) {
      level = "mid";
      title = t("当前配置代理延迟约 {0} ms（偏慢）", ms);
    } else {
      level = "slow";
      title = t("当前配置代理延迟高达 {0} ms（几乎不可用）", ms);
    }
  } else {
    level = "bad";
    text = t("超时");
    title = t("当前配置代理不可达 / 测速超时");
  }
  return (
    <span className={`ios-lat ${level}`} title={title}>
      {text}
    </span>
  );
}

function loadHiddenConvs(): Record<string, number> {
  try {
    const raw = localStorage.getItem(HIDDEN_CONVS_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object") return {};
    const out: Record<string, number> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (typeof v === "number" && Number.isFinite(v)) out[k] = v;
    }
    return out;
  } catch {
    return {};
  }
}

function saveHiddenConvs(next: Record<string, number>): void {
  try {
    localStorage.setItem(HIDDEN_CONVS_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
}

/** v38：按会话 key 计算当前最新消息时间戳（用于「隐藏后有新消息就自动重新出现」）。 */
function conversationTs(snapshot: ManagerSnapshot, key: string): number {
  if (key.startsWith("group:")) {
    const gid = key.slice("group:".length);
    const g = snapshot.groupChats.find((x) => x.id === gid);
    if (!g) return 0;
    return latestMessageTimestamp(g.messages) || g.createdAtMs || 0;
  }
  const rest = key.startsWith("acc:") ? key.slice("acc:".length) : "";
  const sep = rest.indexOf(":");
  if (sep <= 0) return 0;
  const pid = rest.slice(0, sep);
  const uuid = rest.slice(sep + 1);
  const dc = (snapshot.cueDirectChats ?? []).find(
    (c) => (c.providerId ?? "cue") === pid && c.accountUuid === uuid
  );
  if (!dc) return 0;
  const acc = snapshot.accounts.find((a) => a.providerId === pid && a.uuid === uuid);
  return latestMessageTimestamp(dc.messages) || acc?.createdAtMs || 0;
}


function loadPinnedIds(): Set<string> {
  try {
    const raw = localStorage.getItem(PINNED_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    return new Set(Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : []);
  } catch {
    return new Set();
  }
}

function savePinnedIds(next: Set<string>): void {
  try {
    localStorage.setItem(PINNED_KEY, JSON.stringify([...next]));
  } catch {
    // ignore
  }
}

/** 微信风列表时间：今天 HH:mm / 昨天 / M月D日 / YYYY/M/D。 */
function formatIosListTime(ts: number): string {
  if (!ts) return "";
  const d = new Date(ts);
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const targetStart = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const diffDays = Math.round((todayStart - targetStart) / 86_400_000);
  if (diffDays === 0) return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (diffDays === 1) return t("昨天");
  if (d.getFullYear() === now.getFullYear()) return t("{0}月{1}日", d.getMonth() + 1, d.getDate());
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

function conversationPreview(messages: GroupChatMessage[], isGroup: boolean): string {
  const last = messages[messages.length - 1];
  if (!last) return "";
  const content = (last.content ?? "").trim().replace(/\s+/g, " ");
  const text = content || (last.media && last.media.length > 0 ? t("[图片]") : "");
  const who = last.role === "user" ? t("我") : last.senderName || (isGroup ? "AI" : "");
  if (!who) return text;
  return `${who}: ${text}`;
}

interface IosConversation {
  key: string;
  kind: "direct" | "group";
  ts: number;
  preview: string;
  acc?: AccountRecord;
  provider?: ProviderInfo;
  group?: GroupChatRecord;
}

// ---------- 顶栏（极简：居中标题；消息页右上角 搜索 / ↻ 测延迟 / ＋ 建群；通讯录页右上角 搜索 / ↻ / 多选） ----------
function IosTopBar({
  tab,
  settingsSub,
  onSettingsBack,
  latencyTesting,
  onRefreshLatency,
  onAdd,
  searchOpen,
  onToggleSearch,
  batchMode,
  onToggleBatch,
}: {
  tab: IosTab;
  settingsSub: IosSettingsSub;
  onSettingsBack: () => void;
  latencyTesting: boolean;
  onRefreshLatency: () => void;
  onAdd: () => void;
  searchOpen: boolean;
  onToggleSearch: () => void;
  batchMode: boolean;
  onToggleBatch: () => void;
}) {
  let title = "Alan";
  let left: React.ReactNode = null;
  let right: React.ReactNode = null;
  const searchBtn = (
    <button
      type="button"
      className={`ios-topbar-btn ${searchOpen ? "active" : ""}`}
      title={searchOpen ? t("收起搜索") : t("搜索")}
      aria-label={searchOpen ? t("收起搜索") : t("搜索")}
      aria-pressed={searchOpen}
      onClick={onToggleSearch}
    >
      <Icon name="search" size={19} strokeWidth={2.1} />
    </button>
  );
  const refreshBtn = (
    <button
      type="button"
      className={`ios-topbar-btn ${latencyTesting ? "spinning" : ""}`}
      title={t("测延迟")}
      aria-label={t("测延迟")}
      aria-busy={latencyTesting}
      onClick={onRefreshLatency}
    >
      <Icon name="refresh" size={19} strokeWidth={2.1} />
    </button>
  );
  if (tab === "messages") {
    title = "Alan";
    right = (
      <>
        {searchBtn}
        {refreshBtn}
        <button
          type="button"
          className="ios-topbar-btn"
          title={t("发起多 AI 群聊")}
          aria-label={t("新建 / 建群")}
          onClick={onAdd}
        >
          <Icon name="plus" size={22} strokeWidth={2.2} />
        </button>
      </>
    );
  } else if (tab === "contacts") {
    title = t("通讯录");
    right = (
      <>
        {searchBtn}
        {refreshBtn}
        <button
          type="button"
          className="ios-topbar-btn"
          title={batchMode ? t("退出多选") : t("多选")}
          aria-label={batchMode ? t("退出多选") : t("多选")}
          aria-pressed={batchMode}
          onClick={onToggleBatch}
        >
          <Icon name={batchMode ? "close" : "check"} size={17} />
        </button>
      </>
    );
  } else if (tab === "sync") {
    title = t("同步");
  } else if (tab === "settings") {
    title = settingsSub ? iosSettingsSubTitle(settingsSub) : t("设置");
    if (settingsSub) {
      left = (
        <button type="button" className="ios-topbar-back" onClick={onSettingsBack} aria-label={t("返回")}>
          <Icon name="chevron-left" size={22} strokeWidth={2.4} />
          <span>{t("设置")}</span>
        </button>
      );
    }
  }
  return (
    <header className="ios-topbar">
      <div className="ios-topbar-left">{left}</div>
      <div className="ios-topbar-title">{title}</div>
      <div className="ios-topbar-right">{right}</div>
    </header>
  );
}

// ---------- 消息 Tab：只显示有聊天记录 / 时间戳的最近会话（单聊 + 群聊混排，置顶在最上） ----------
function IosMessagesTab({
  snapshot,
  providerMap,
  pins,
  onTogglePin,
  onOpenAccountSettings,
  hiddenConvs,
  onHideConversation,
  openKey,
  onOpenKeyChange,
  query,
  onPickCueAvatar,
  mailAccounts,
  onOpenMail,
  onAddMail,
}: {
  snapshot: ManagerSnapshot;
  providerMap: Map<string, ProviderInfo>;
  pins: Set<string>;
  onTogglePin: (id: string) => void;
  onOpenAccountSettings: (acc: AccountRecord) => void;
  hiddenConvs: Record<string, number>;
  onHideConversation: (key: string, ts: number) => void;
  openKey: string;
  onOpenKeyChange: (key: string) => void;
  /** v39.7：消息页搜索关键词（按会话名 / 账号名 / 预览文字实时过滤）。 */
  query: string;
  onPickCueAvatar: (acc: AccountRecord) => void;
  /** V1.1.23（第 5 项）：内置纯协议邮箱账号（消息页顶部「邮箱」入口）。 */
  mailAccounts: MailAccount[];
  onOpenMail: (id: string) => void;
  onAddMail: () => void;
}) {
  const unread = useStore((s) => s.unread);
  // v38（需求 14）：删除会话确认弹窗（仅从消息列表移出 / 清空当前聊天记录 / 取消）。
  const [deleteTarget, setDeleteTarget] = useState<IosConversation | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const clearConversationMessages = async (c: IosConversation) => {
    if (deleteBusy) return;
    setDeleteBusy(true);
    try {
      if (c.kind === "group" && c.group) {
        acceptSnapshot(await api.clearGroupMessages(c.group.id));
      } else if (c.acc) {
        acceptSnapshot(await api.clearDirectChat(c.acc.providerId, c.acc.uuid));
      }
      setDeleteTarget(null);
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setDeleteBusy(false);
    }
  };
  const conversations = useMemo<IosConversation[]>(() => {
    const out: IosConversation[] = [];
    for (const dc of snapshot.cueDirectChats ?? []) {
      const msgs = dc.messages ?? [];
      if (msgs.length === 0) continue;
      const pid = dc.providerId ?? "cue";
      const acc = snapshot.accounts.find((a) => a.providerId === pid && a.uuid === dc.accountUuid);
      if (!acc) continue;
      const ts = latestMessageTimestamp(msgs) || acc.createdAtMs || 0;
      out.push({
        key: `acc:${acc.providerId}:${acc.uuid}`,
        kind: "direct",
        ts,
        preview: conversationPreview(msgs, false),
        acc,
        provider: providerMap.get(acc.providerId),
      });
    }
    for (const g of snapshot.groupChats) {
      const msgs = g.messages ?? [];
      if (msgs.length === 0) continue;
      const ts = latestMessageTimestamp(msgs) || g.createdAtMs || 0;
      out.push({
        key: `group:${g.id}`,
        kind: "group",
        ts,
        preview: conversationPreview(msgs, true),
        group: g,
      });
    }
    out.sort((a, b) => {
      const pa = pins.has(a.key) ? 1 : 0;
      const pb = pins.has(b.key) ? 1 : 0;
      if (pa !== pb) return pb - pa;
      return b.ts - a.ts;
    });
    // v38（需求 14）：「仅从消息列表移出」的会话不再显示；若有新消息（ts 更新）则自动重新出现。
    return out.filter((c) => {
      const hiddenAt = hiddenConvs[c.key];
      return hiddenAt === undefined || c.ts > hiddenAt;
    });
  }, [snapshot, providerMap, pins, hiddenConvs]);

  // v39.7：搜索过滤（会话名 / 账号名 / 平台名 / 预览文字，实时）。
  const visibleConversations = useMemo<IosConversation[]>(() => {
    const q = query.trim().toLowerCase();
    if (!q) return conversations;
    return conversations.filter((c) => {
      const name = c.kind === "group" && c.group ? c.group.name : c.acc ? localizeAccountAlias(c.acc.alias) : "";
      const raw = c.acc ? c.acc.alias : "";
      const prov = c.provider ? `${c.provider.name} ${c.provider.shortName}` : "";
      return `${name} ${raw} ${prov} ${c.preview}`.toLowerCase().includes(q);
    });
  }, [conversations, query]);

  const qLower = query.trim().toLowerCase();
  const visibleMail = !qLower
    ? mailAccounts
    : mailAccounts.filter((m) => `${m.alias ?? ""} ${m.email} ${m.provider}`.toLowerCase().includes(qLower));
  const mailSection =
    qLower && visibleMail.length === 0 ? null : (
      <div className="ios-mail-section">
        <div className="ios-mail-section-head">
          <span>{t("邮箱")}</span>
          <button type="button" className="ios-mail-add-link" onClick={onAddMail}>
            ＋ {t("添加邮箱")}
          </button>
        </div>
        {visibleMail.map((m) => (
          <button key={m.id} type="button" className="ios-mail-entry-row" onClick={() => onOpenMail(m.id)}>
            <span className={`ios-mail-entry-ico ${m.provider}`}>{m.provider === "gmail" ? "G" : m.provider === "outlook" ? "O" : "@"}</span>
            <span className="ios-mail-entry-main">
              <span className="ios-mail-entry-name">{(m.alias || "").trim() || m.email || t("邮箱账号")}</span>
              <span className="ios-mail-entry-sub">
                {m.provider === "gmail" ? "Gmail" : m.provider === "outlook" ? "Outlook" : t("IMAP")}
                {m.email ? ` · ${m.email}` : ""}
                {m.lastError ? ` · ${m.lastError.slice(0, 24)}` : m.connected ? ` · ${t("已连接")}` : ` · ${t("未连接")}`}
              </span>
            </span>
            {(m.unread ?? 0) > 0 ? <span className="ios-msg-badge">{m.unread! > 99 ? "99+" : m.unread}</span> : null}
            <span className="ios-mail-entry-arrow">›</span>
          </button>
        ))}
      </div>
    );

  if (conversations.length === 0) {
    return (
      <>
        {mailSection}
        <div className="ios-msg-empty">
          <div>{t("暂无聊天会话")}</div>
          <div className="ios-msg-empty-sub">
            {t("点右上角 ＋ 发起群聊；也可以到「同步」里拉取电脑端的账号与聊天记录。")}
          </div>
        </div>
      </>
    );
  }

  if (visibleConversations.length === 0) {
    return (
      <>
        {mailSection}
        <div className="ios-msg-empty">
          <div>{t("没有匹配的会话")}</div>
          <div className="ios-msg-empty-sub">{t("换个关键词试试，或点右上角搜索按钮收起搜索框。")}</div>
        </div>
      </>
    );
  }

  return (
    <>
    {mailSection}
    <div className="ios-msg-list">
      {visibleConversations.map((c) => {
        const pinned = pins.has(c.key);
        const count = unread[c.key] ?? 0;
        // v38（需求 14）：左滑操作顺序严格固定 —— 单聊：账号设置 → 置顶 → 删除；群聊：置顶 → 删除。
        const actions: IosSwipeAction[] = [];
        if (c.kind === "direct" && c.acc) {
          const target = c.acc;
          actions.push({
            key: "settings",
            label: t("账号设置"),
            icon: "settings",
            className: "settings",
            onClick: () => onOpenAccountSettings(target),
          });
        }
        actions.push({
          key: "pin",
          label: pinned ? t("取消置顶") : t("置顶"),
          icon: "pin",
          className: `pin ${pinned ? "active" : ""}`,
          onClick: () => onTogglePin(c.key),
        });
        actions.push({
          key: "delete",
          label: t("删除"),
          icon: "trash",
          className: "delete",
          onClick: () => setDeleteTarget(c),
        });
        return (
          <IosSwipeRow
            key={c.key}
            open={openKey === c.key}
            onOpenChange={(o) => onOpenKeyChange(o ? c.key : "")}
            actions={actions}
            className={pinned ? "pinned" : ""}
            onClick={() => {
              onOpenKeyChange("");
              if (c.kind === "group" && c.group) selectGroup(c.group.id);
              else if (c.acc) void switchToAccount(c.acc.providerId, c.acc.uuid);
            }}
          >
            <div className="ios-conv-row">
              {c.kind === "group" && c.group ? (
                <GroupAvatar snapshot={snapshot} group={c.group} size={46} />
              ) : c.acc ? (
                <AccountAvatar
                  acc={c.acc}
                  provider={c.provider}
                  size={46}
                  onAvatarClick={c.acc.providerId === "cue" ? () => onPickCueAvatar(c.acc as AccountRecord) : undefined}
                />
              ) : null}
              <div className="ios-msg-main">
                <div className="ios-msg-top">
                  <span className="ios-msg-name">
                    {c.kind === "group" && c.group ? (
                      c.group.name
                    ) : c.acc ? (
                      localizeAccountAlias(c.acc.alias)
                    ) : (
                      ""
                    )}
                    {c.kind === "group" ? <span className="ios-msg-tag">{t("群")}</span> : null}
                  </span>
                  <span className="ios-msg-time">{formatIosListTime(c.ts)}</span>
                </div>
                <div className="ios-msg-bottom">
                  <span className="ios-msg-preview">{c.preview}</span>
                  {count > 0 ? <span className="ios-msg-badge">{count > 99 ? "99+" : count}</span> : null}
                </div>
              </div>
            </div>
          </IosSwipeRow>
        );
      })}
    </div>
    {deleteTarget ? (
      <IosSheet onClose={() => setDeleteTarget(null)} busy={deleteBusy}>
        <div className="ios-sheet-title">{t("删除会话")}</div>
        <div className="ios-sheet-desc">
          {deleteTarget.kind === "group" && deleteTarget.group
            ? t("「{0}」：仅处理本机聊天记录；群聊成员、账号与登录凭据（Cookie / 代理 / 指纹）全部保留。", deleteTarget.group.name)
            : t("「{0}」：仅处理本机聊天记录；账号、登录凭据（Cookie / 代理 / 指纹）全部保留，不会退出登录。", deleteTarget.acc ? localizeAccountAlias(deleteTarget.acc.alias) : "")}
        </div>
        <button
          type="button"
          className="ios-sheet-btn"
          disabled={deleteBusy}
          onClick={() => {
            onHideConversation(deleteTarget.key, deleteTarget.ts);
            setDeleteTarget(null);
          }}
        >
          {t("仅从消息列表移出")}
        </button>
        <div className="ios-sheet-sub">
          {t("只是不在「消息」列表里显示，聊天记录完整保留；有新消息到达、或从「通讯录」点开会自动重新出现。")}
        </div>
        <button
          type="button"
          className="ios-sheet-btn danger"
          disabled={deleteBusy}
          onClick={() => void clearConversationMessages(deleteTarget)}
        >
          {deleteBusy ? t("清空中…") : t("清空当前聊天记录")}
        </button>
        <div className="ios-sheet-sub">{t("只清空当前会话的消息内容，账号与登录凭据保持不变。")}</div>
        <button
          type="button"
          className="ios-sheet-btn cancel"
          disabled={deleteBusy}
          onClick={() => setDeleteTarget(null)}
        >
          {t("取消")}
        </button>
      </IosSheet>
    ) : null}
    </>
  );
}

// ---------- 通讯录 Tab：按账号类别分组（群聊 / Muse / Hark / Cue / Outlook ...） ----------
interface IosContactSection {
  key: string;
  title: string;
  groups?: GroupChatRecord[];
  provider?: ProviderInfo;
  accounts?: AccountRecord[];
}

type ContactDeleteTarget =
  | { kind: "account"; acc: AccountRecord }
  | { kind: "group"; group: GroupChatRecord };

function IosContactsTab({
  snapshot,
  providerMap,
  pins,
  onTogglePin,
  onSetPins,
  onRemoveKeys,
  onOpenAccountSettings,
  onUnhideConversation,
  openKey,
  onOpenKeyChange,
  query,
  onPickCueAvatar,
  batchMode,
  onExitBatch,
}: {
  snapshot: ManagerSnapshot;
  providerMap: Map<string, ProviderInfo>;
  pins: Set<string>;
  onTogglePin: (id: string) => void;
  onSetPins: (ids: string[], pinned: boolean) => void;
  onRemoveKeys: (keys: string[]) => void;
  onOpenAccountSettings: (acc: AccountRecord) => void;
  onUnhideConversation: (key: string) => void;
  openKey: string;
  onOpenKeyChange: (key: string) => void;
  /** v39.7：通讯录搜索关键词（实时过滤群聊与账号）。 */
  query: string;
  onPickCueAvatar: (acc: AccountRecord) => void;
  /** v39.7：多选模式（由顶栏「多选 / 退出」按钮控制）。 */
  batchMode: boolean;
  onExitBatch: () => void;
}) {
  const unread = useStore((s) => s.unread);
  const hiddenProviders = useStore((s) => s.hiddenProviders);
  const proxyLatency = useStore((s) => s.proxyLatency);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => loadCollapsedSections());
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [deleteTarget, setDeleteTarget] = useState<ContactDeleteTarget | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false);
  const [batchBusy, setBatchBusy] = useState(false);

  // 退出多选时清空勾选
  useEffect(() => {
    if (!batchMode) setChecked(new Set());
  }, [batchMode]);

  const toggleCollapsed = (key: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      saveCollapsedSections(next);
      return next;
    });
  };

  const sections = useMemo<IosContactSection[]>(() => {
    const base: IosContactSection[] = [];
    if (snapshot.groupChats.length > 0) {
      const groups = snapshot.groupChats
        .slice()
        .sort((a, b) => latestMessageTimestamp(b.messages) - latestMessageTimestamp(a.messages));
      base.push({ key: "groups", title: t("群聊"), groups });
    }
    for (const p of snapshot.providers) {
      if (!p.enabled || hiddenProviders[p.id]) continue;
      const accounts = snapshot.accounts.filter((a) => a.providerId === p.id);
      if (accounts.length === 0) continue;
      base.push({ key: `provider:${p.id}`, title: p.shortName || p.name || p.id, provider: p, accounts });
    }
    const q = query.trim().toLowerCase();
    if (!q) return base;
    const out: IosContactSection[] = [];
    for (const sec of base) {
      if (sec.groups) {
        const gs = sec.groups.filter((g) => g.name.toLowerCase().includes(q));
        if (gs.length > 0) out.push({ ...sec, groups: gs });
      } else if (sec.accounts) {
        const provName = sec.provider ? `${sec.provider.name} ${sec.provider.shortName}` : "";
        const as = sec.accounts.filter((a) =>
          `${localizeAccountAlias(a.alias)} ${a.alias} ${provName}`.toLowerCase().includes(q)
        );
        if (as.length > 0) out.push({ ...sec, accounts: as });
      }
    }
    return out;
  }, [snapshot, hiddenProviders, query]);

  // 当前可见（过滤后）的全部可勾选项 key
  const visibleKeys = useMemo(() => {
    const out: string[] = [];
    for (const sec of sections) {
      if (sec.groups) for (const g of sec.groups) out.push(`group:${g.id}`);
      else if (sec.accounts) for (const a of sec.accounts) out.push(`acc:${a.providerId}:${a.uuid}`);
    }
    return out;
  }, [sections]);
  const allSelected = visibleKeys.length > 0 && visibleKeys.every((k) => checked.has(k));

  const checkedAccounts = useMemo(
    () => snapshot.accounts.filter((a) => checked.has(`acc:${a.providerId}:${a.uuid}`)),
    [snapshot.accounts, checked]
  );
  const checkedGroupCount = useMemo(() => {
    let n = 0;
    for (const k of checked) if (k.startsWith("group:")) n += 1;
    return n;
  }, [checked]);

  const toggleChecked = (key: string) => {
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const cleanKeys = (keys: string[]) => {
    onRemoveKeys(keys);
    setChecked((prev) => {
      const next = new Set(prev);
      for (const k of keys) next.delete(k);
      return next;
    });
  };

  // 方案 C（零改后端）：后端 remove_account 会同时移除账号记录、该账号直聊记录（聊天记录）与 profiles/<uuid>（Cookie/指纹）。
  const deleteAccount = async (acc: AccountRecord): Promise<void> => {
    try {
      acceptSnapshot(await api.removeAccount(acc.providerId, acc.uuid));
      cleanKeys([`acc:${acc.providerId}:${acc.uuid}`]);
    } catch (err) {
      notifyInlineError(err);
    }
  };

  const deleteGroup = async (groupId: string): Promise<void> => {
    try {
      acceptSnapshot(await api.deleteGroupChat(groupId));
      cleanKeys([`group:${groupId}`]);
    } catch (err) {
      notifyInlineError(err);
    }
  };

  const clearGroup = async (groupId: string): Promise<void> => {
    try {
      acceptSnapshot(await api.clearGroupMessages(groupId));
    } catch (err) {
      notifyInlineError(err);
    }
  };

  const confirmSingleDelete = async () => {
    if (!deleteTarget || deleteBusy) return;
    setDeleteBusy(true);
    try {
      if (deleteTarget.kind === "account") await deleteAccount(deleteTarget.acc);
      else await deleteGroup(deleteTarget.group.id);
      setDeleteTarget(null);
    } finally {
      setDeleteBusy(false);
    }
  };

  const confirmClearGroup = async () => {
    if (!deleteTarget || deleteTarget.kind !== "group" || deleteBusy) return;
    setDeleteBusy(true);
    try {
      await clearGroup(deleteTarget.group.id);
      setDeleteTarget(null);
    } finally {
      setDeleteBusy(false);
    }
  };

  const confirmBatchDelete = async () => {
    if (batchBusy) return;
    const targets = checkedAccounts;
    if (targets.length === 0) {
      setBatchDeleteOpen(false);
      return;
    }
    setBatchBusy(true);
    try {
      for (const acc of targets) {
        try {
          acceptSnapshot(await api.removeAccount(acc.providerId, acc.uuid));
        } catch (err) {
          notifyInlineError(err);
        }
      }
      cleanKeys(targets.map((a) => `acc:${a.providerId}:${a.uuid}`));
      setBatchDeleteOpen(false);
      onExitBatch();
    } finally {
      setBatchBusy(false);
    }
  };

  if (sections.length === 0) {
    if (query.trim()) {
      return (
        <div className="ios-msg-empty">
          <div>{t("没有匹配的群聊或账号")}</div>
          <div className="ios-msg-empty-sub">{t("换个关键词试试，或点右上角搜索按钮收起搜索框。")}</div>
        </div>
      );
    }
    return (
      <div className="ios-msg-empty">
        <div>{t("暂无账号或群聊")}</div>
        <div className="ios-msg-empty-sub">{t("点「消息」右上角 ＋ 发起群聊，或到「同步」里拉取电脑端的账号与聊天记录。")}</div>
      </div>
    );
  }

  const portalTarget = appPortalTarget();

  return (
    <div className="ios-contact-wrap">
      {sections.map((sec) => {
        const isCollapsed = collapsed.has(sec.key);
        return (
          <div className="ios-contact-section" key={sec.key} data-section={sec.key}>
            <button
              type="button"
              className={`ios-contact-section-head ${isCollapsed ? "collapsed" : ""}`}
              aria-expanded={!isCollapsed}
              onClick={() => toggleCollapsed(sec.key)}
            >
              <span className="ios-contact-section-title">
                <Icon name="chevron-down" size={13} strokeWidth={2.4} className="ios-contact-chevron" />
                <span>{sec.title}</span>
              </span>
              <span className="ios-contact-section-count">{sec.groups ? sec.groups.length : sec.accounts?.length ?? 0}</span>
            </button>
            {!isCollapsed ? (
              <div className="ios-contact-list">
                {sec.groups
                  ? sec.groups.map((g) => {
                      const key = `group:${g.id}`;
                      const pinned = pins.has(key);
                      const count = unread[key] ?? 0;
                      const isChecked = checked.has(key);
                      return (
                        <IosSwipeRow
                          key={key}
                          open={batchMode ? false : openKey === key}
                          onOpenChange={(o) => onOpenKeyChange(o ? key : "")}
                          className={`${pinned ? "pinned" : ""} ${batchMode ? "batch" : ""}`.trim()}
                          actions={
                            batchMode
                              ? []
                              : [
                                  {
                                    key: "pin",
                                    label: pinned ? t("取消置顶") : t("置顶"),
                                    icon: "pin",
                                    className: `pin ${pinned ? "active" : ""}`,
                                    onClick: () => onTogglePin(key),
                                  },
                                  {
                                    key: "delete",
                                    label: t("删除"),
                                    icon: "trash",
                                    className: "delete",
                                    onClick: () => setDeleteTarget({ kind: "group", group: g }),
                                  },
                                ]
                          }
                          onClick={() => {
                            if (batchMode) {
                              toggleChecked(key);
                              return;
                            }
                            onOpenKeyChange("");
                            // v38（需求 14）：从「通讯录」点开自动取消「仅从消息列表移出」的隐藏。
                            onUnhideConversation(key);
                            selectGroup(g.id);
                          }}
                        >
                          <div className="ios-contact-row">
                            {batchMode ? (
                              <span className={`ios-check ${isChecked ? "checked" : ""}`} aria-checked={isChecked} role="checkbox">
                                {isChecked ? <Icon name="check" size={12} strokeWidth={2.8} /> : null}
                              </span>
                            ) : null}
                            <GroupAvatar snapshot={snapshot} group={g} size={44} />
                            <div className="ios-msg-main">
                              <div className="ios-msg-top">
                                <span className="ios-msg-name">{g.name}</span>
                                {count > 0 ? <span className="ios-msg-badge">{count > 99 ? "99+" : count}</span> : null}
                              </div>
                              <div className="ios-msg-bottom">
                                <span className="ios-msg-preview">{t("{0} 个成员", g.members.length)}</span>
                              </div>
                            </div>
                          </div>
                        </IosSwipeRow>
                      );
                    })
                  : (sec.accounts ?? []).map((acc) => {
                      const key = `acc:${acc.providerId}:${acc.uuid}`;
                      const pinned = pins.has(key);
                      const count = unread[key] ?? 0;
                      const isChecked = checked.has(key);
                      const presence = resolveAccountPresence(snapshot, acc);
                      // v39.7（第 11 项）：通讯录额度与重置时间完全复用电脑端侧栏 AccountRow / QuotaStrip 的同一套逻辑
                      // （buildSidebarQuotaSummary → quotaRemainingLabel 日剩/周剩/月剩 + formatCompactSidebarReset 重置时间）。
                      const quota = buildSidebarQuotaSummary(acc, presence, resolveQuotaState(acc));
                      const quotaLine = quota
                        ? [quota.wideText, quota.resetText ? `· ${quota.resetText}` : ""].filter(Boolean).join(" ")
                        : "";
                      const showQuotaLine = Boolean(quotaLine) && presence.state !== "offline";
                      const sub =
                        presence.state === "offline"
                          ? t("需重登")
                          : quotaLine ||
                            (acc.quotaText && acc.quotaText !== "协议已连接" ? tBackend(acc.quotaText) : presence.label);
                      const latency = proxyLatency[`${acc.providerId}:${acc.uuid}`];
                      return (
                        <IosSwipeRow
                          key={key}
                          open={batchMode ? false : openKey === key}
                          onOpenChange={(o) => onOpenKeyChange(o ? key : "")}
                          className={`${pinned ? "pinned" : ""} ${batchMode ? "batch" : ""}`.trim()}
                          actions={
                            batchMode
                              ? []
                              : [
                                  {
                                    key: "settings",
                                    label: t("账号设置"),
                                    icon: "settings",
                                    className: "settings",
                                    onClick: () => onOpenAccountSettings(acc),
                                  },
                                  {
                                    key: "pin",
                                    label: pinned ? t("取消置顶") : t("置顶"),
                                    icon: "pin",
                                    className: `pin ${pinned ? "active" : ""}`,
                                    onClick: () => onTogglePin(key),
                                  },
                                  {
                                    key: "delete",
                                    label: t("删除"),
                                    icon: "trash",
                                    className: "delete",
                                    onClick: () => setDeleteTarget({ kind: "account", acc }),
                                  },
                                ]
                          }
                          onClick={() => {
                            if (batchMode) {
                              toggleChecked(key);
                              return;
                            }
                            onOpenKeyChange("");
                            // v38（需求 14）：从「通讯录」点开自动取消「仅从消息列表移出」的隐藏。
                            onUnhideConversation(key);
                            void switchToAccount(acc.providerId, acc.uuid);
                          }}
                        >
                          <div className="ios-contact-row">
                            {batchMode ? (
                              <span className={`ios-check ${isChecked ? "checked" : ""}`} aria-checked={isChecked} role="checkbox">
                                {isChecked ? <Icon name="check" size={12} strokeWidth={2.8} /> : null}
                              </span>
                            ) : null}
                            <AccountAvatar
                              acc={acc}
                              provider={providerMap.get(acc.providerId)}
                              size={44}
                              presence={presence.state}
                              onAvatarClick={
                                acc.providerId === "cue" && !batchMode ? () => onPickCueAvatar(acc) : undefined
                              }
                            />
                            <div className="ios-msg-main">
                              <div className="ios-msg-top">
                                <span className="ios-msg-name">{localizeAccountAlias(acc.alias)}</span>
                                {count > 0 ? <span className="ios-msg-badge">{count > 99 ? "99+" : count}</span> : null}
                              </div>
                              <div className="ios-msg-bottom">
                                <span className={`ios-msg-preview ${showQuotaLine ? "ios-quota-text" : ""}`.trim()}>{sub}</span>
                                <IosLatencyTag latency={latency} />
                              </div>
                            </div>
                          </div>
                        </IosSwipeRow>
                      );
                    })}
              </div>
            ) : null}
          </div>
        );
      })}

      {/* v39.7：多选模式底部批量操作条（盖在 Tab 栏之上；群聊仅支持置顶/取消置顶，不支持多选删除） */}
      {batchMode && portalTarget
        ? createPortal(
            <div className="ios-batchbar" role="toolbar" aria-label={t("批量操作")}>
              {checkedAccounts.length === 0 && checkedGroupCount > 0 ? (
                <div className="ios-batchbar-hint">{t("多选仅支持删除账号；群聊请左滑单独删除")}</div>
              ) : null}
              <div className="ios-batchbar-row">
                <button
                  type="button"
                  className="ios-batch-btn"
                  onClick={() => setChecked(allSelected ? new Set() : new Set(visibleKeys))}
                >
                  {allSelected ? t("取消全选") : t("全选")}
                </button>
                <button
                  type="button"
                  className="ios-batch-btn"
                  disabled={checked.size === 0}
                  onClick={() => onSetPins([...checked], true)}
                >
                  {t("置顶")}
                </button>
                <button
                  type="button"
                  className="ios-batch-btn"
                  disabled={checked.size === 0}
                  onClick={() => onSetPins([...checked], false)}
                >
                  {t("取消置顶")}
                </button>
                <button
                  type="button"
                  className="ios-batch-btn danger"
                  disabled={checkedAccounts.length === 0}
                  onClick={() => setBatchDeleteOpen(true)}
                >
                  {checkedAccounts.length > 0 ? t("删除账号（{0}）", checkedAccounts.length) : t("删除账号")}
                </button>
              </div>
            </div>,
            portalTarget
          )
        : null}

      {/* 单条删除确认（账号：诚实单一确认；群聊：清空记录 / 删除群聊） */}
      {deleteTarget ? (
        <IosSheet onClose={() => setDeleteTarget(null)} busy={deleteBusy}>
          {deleteTarget.kind === "account" ? (
            <>
              <div className="ios-sheet-title">{t("删除账号")}</div>
              <div className="ios-sheet-desc">
                {t(
                  "「{0}」：将从 Alan 移除该账号，并同时清除本机聊天记录与登录凭据（Cookie / 代理 / 指纹资料），不可恢复；不会删除远端平台账号。",
                  localizeAccountAlias(deleteTarget.acc.alias)
                )}
              </div>
              <button
                type="button"
                className="ios-sheet-btn danger"
                disabled={deleteBusy}
                onClick={() => void confirmSingleDelete()}
              >
                {deleteBusy ? t("删除中…") : t("删除账号并清空聊天记录")}
              </button>
              <div className="ios-sheet-sub">{t("删除后聊天记录、Cookie、代理与指纹资料一并清除，无法找回。")}</div>
              <button
                type="button"
                className="ios-sheet-btn cancel"
                disabled={deleteBusy}
                onClick={() => setDeleteTarget(null)}
              >
                {t("取消")}
              </button>
            </>
          ) : (
            <>
              <div className="ios-sheet-title">{t("删除群聊")}</div>
              <div className="ios-sheet-desc">{t("「{0}」：请选择要执行的操作。", deleteTarget.group.name)}</div>
              <button type="button" className="ios-sheet-btn" disabled={deleteBusy} onClick={() => void confirmClearGroup()}>
                {t("清空聊天记录（保留群聊）")}
              </button>
              <div className="ios-sheet-sub">{t("只清空本群消息，群聊与成员设置保留。")}</div>
              <button
                type="button"
                className="ios-sheet-btn danger"
                disabled={deleteBusy}
                onClick={() => void confirmSingleDelete()}
              >
                {deleteBusy ? t("处理中…") : t("删除群聊（连同聊天记录）")}
              </button>
              <div className="ios-sheet-sub">{t("整个群聊连同聊天记录一起删除，不可恢复。")}</div>
              <button
                type="button"
                className="ios-sheet-btn cancel"
                disabled={deleteBusy}
                onClick={() => setDeleteTarget(null)}
              >
                {t("取消")}
              </button>
            </>
          )}
        </IosSheet>
      ) : null}

      {/* 批量删除账号确认 */}
      {batchDeleteOpen ? (
        <IosSheet onClose={() => setBatchDeleteOpen(false)} busy={batchBusy}>
          <div className="ios-sheet-title">{t("批量删除账号")}</div>
          <div className="ios-sheet-desc">
            {checkedGroupCount > 0
              ? t(
                  "已选 {0} 个账号（另有 {1} 个群聊不会删除）。删除账号会同时清除本机聊天记录与登录凭据（Cookie / 代理 / 指纹），不可恢复；不会删除远端平台账号。",
                  checkedAccounts.length,
                  checkedGroupCount
                )
              : t(
                  "已选 {0} 个账号。删除账号会同时清除本机聊天记录与登录凭据（Cookie / 代理 / 指纹），不可恢复；不会删除远端平台账号。",
                  checkedAccounts.length
                )}
          </div>
          <button
            type="button"
            className="ios-sheet-btn danger"
            disabled={batchBusy || checkedAccounts.length === 0}
            onClick={() => void confirmBatchDelete()}
          >
            {batchBusy ? t("删除中…") : t("删除 {0} 个账号并清空聊天记录", checkedAccounts.length)}
          </button>
          <button
            type="button"
            className="ios-sheet-btn cancel"
            disabled={batchBusy}
            onClick={() => setBatchDeleteOpen(false)}
          >
            {t("取消")}
          </button>
        </IosSheet>
      ) : null}
    </div>
  );
}

// ---------- 消息页右上角 ＋ 菜单（v39.7：精简到只剩「发起多 AI 群聊」） ----------
function IosAddMenu({ onClose }: { snapshot: ManagerSnapshot; onClose: () => void }) {
  return (
    <>
      <div className="ios-add-menu-scrim" onClick={onClose} />
      <div className="ios-add-menu" role="menu">
        <button
          type="button"
          className="ctx-item"
          onClick={() => {
            onClose();
            void setModal({ kind: "group" });
          }}
        >
          <Icon name="group" size={15} /> {t("发起多 AI 群聊")}
        </button>
      </div>
    </>
  );
}

/**
 * v37：iOS 微信风全屏四 Tab 外壳（消息 · 通讯录 · 同步 · 设置）。
 * 取代 v36.2 的悬浮 Dock / 半边抽屉：全屏 Tab 页面 + 底部全宽 Tab 栏；
 * 点任意会话 / 账号 → 全屏聊天页（隐藏 Tab 栏，顶栏「‹ 返回」+ 居中账号名 +「协议 · xxx ms」）。
 * 桌面端不会渲染此组件，零影响。
 */
export function IosShell() {
  const snapshot = useStore((s) => s.snapshot);
  const iosTab = useStore((s) => s.iosTab);
  const iosChatOpen = useStore((s) => s.iosChatOpen);
  const stageCleared = useStore((s) => s.stageCleared);
  const stageFocus = useStore((s) => s.stageFocus);
  const modal = useStore((s) => s.modal);

  const [pins, setPins] = useState<Set<string>>(() => loadPinnedIds());
  // v38（需求 14）：仅从消息列表移出的会话（key → 隐藏时的最后消息时间戳，本地持久化）。
  const [hiddenConvs, setHiddenConvs] = useState<Record<string, number>>(() => loadHiddenConvs());
  const [openKey, setOpenKey] = useState("");
  const [addMenuOpen, setAddMenuOpen] = useState(false);
  const [settingsSub, setSettingsSub] = useState<IosSettingsSub>(null);
  // v39.7：消息/通讯录共用搜索框开关与关键词；通讯录多选模式；Cue 账号头像弹窗目标。
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [contactBatch, setContactBatch] = useState(false);
  const [cueAvatarTarget, setCueAvatarTarget] = useState<AccountRecord | null>(null);
  // v37：「延迟测速不乱转」——只在手动点右上角 ↻ 时短暂旋转（不过度依赖后端 pending 状态）。
  const [latencySpin, setLatencySpin] = useState(false);
  // V1.1.23（第 5 项）：内置纯协议邮箱（消息页顶部入口 + 同窗邮箱会话窗口）。
  const [mailAccounts, setMailAccounts] = useState<MailAccount[]>([]);
  const [mailOpenId, setMailOpenId] = useState<string | null>(null);
  const [mailAddOpen, setMailAddOpen] = useState(false);
  const spinTimerRef = useState<{ id: number | null }>(() => ({ id: null }))[0];
  const latencyInitRef = useState<{ done: boolean }>(() => ({ done: false }))[0];

  useIosViewportFit(Boolean(snapshot));

  // v37：延迟测速「不乱转」——仅在打开 App 第一次自动测一次；之后只有手动点右上角 ↻ 才重测。
  // 探测完成事件只读取缓存结果刷新数字，绝不再强制重测、也没有 5 分钟周期轮询 / 下拉即测。
  // V1.1.23：进入消息页 / 关闭邮箱窗口后重读本机邮箱账号列表。
  useEffect(() => {
    if (!snapshot || iosTab !== "messages" || mailOpenId) return;
    void api
      .mailListAccounts()
      .then((r) => setMailAccounts(r.accounts ?? []))
      .catch(() => {});
  }, [snapshot, iosTab, mailOpenId]);

  useEffect(() => {
    if (!snapshot || latencyInitRef.done) return;
    latencyInitRef.done = true;
    void refreshProxyLatencies(false);
  }, [snapshot, latencyInitRef]);

  useEffect(() => {
    const unlisten = onEvent("fp-proxy-latency", () => {
      void refreshProxyLatencies(false);
    });
    return () => {
      void unlisten.then((fn) => fn()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    return () => {
      if (spinTimerRef.id !== null) window.clearTimeout(spinTimerRef.id);
    };
  }, [spinTimerRef]);

  const manualLatencyTest = useCallback(async () => {
    if (latencySpin) return;
    setLatencySpin(true);
    try {
      // 直接强制重测（不经过 retestProxyLatencies 的 proxyLatencyTesting 锁，避免「待测」卡住时点不动）
      await refreshProxyLatencies(true);
    } catch {
      // ignore
    }
    if (spinTimerRef.id !== null) window.clearTimeout(spinTimerRef.id);
    spinTimerRef.id = window.setTimeout(() => {
      spinTimerRef.id = null;
      setLatencySpin(false);
    }, 1200);
  }, [latencySpin, spinTimerRef]);

  // 桥接旧 openSettings(...)：iOS 上「设置 / 同步」是主 Tab 页面而不是弹窗（同时退出全屏聊天页）。
  useEffect(() => {
    if (modal.kind !== "settings") return;
    setIosTab(modal.section === "sync" ? "sync" : "settings");
    closeIosChat();
    void closeModal();
  }, [modal]);

  // 切换主 Tab 时：关闭 ＋ 菜单 / 搜索并清空关键词 / 退出多选，设置子页回到根页。
  useEffect(() => {
    setAddMenuOpen(false);
    setSearchOpen(false);
    setQuery("");
    setContactBatch(false);
    if (iosTab !== "settings") setSettingsSub(null);
  }, [iosTab]);

  const activeGroupId = snapshot?.activeGroupId ?? null;
  const activeAccount = snapshot?.activeAccount ?? null;
  const chatTargetExists = Boolean(activeGroupId || activeAccount || stageFocus);
  const mailOpenAccount = mailOpenId ? mailAccounts.find((a) => a.id === mailOpenId) ?? null : null;
  const inChat = Boolean(snapshot) && (Boolean(mailOpenAccount) || (iosChatOpen && !stageCleared && chatTargetExists));

  const togglePin = useCallback((id: string) => {
    setPins((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      savePinnedIds(next);
      return next;
    });
  }, []);

  // v39.7：通讯录多选 —— 批量置顶 / 取消置顶（群聊与账号都支持）。
  const setPinsBulk = useCallback((ids: string[], pinned: boolean) => {
    setPins((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (pinned) next.add(id);
        else next.delete(id);
      }
      savePinnedIds(next);
      return next;
    });
  }, []);

  // v39.7：删除账号/群聊后清理对应的置顶与隐藏会话记录。
  const removeKeys = useCallback((keys: string[]) => {
    if (keys.length === 0) return;
    setPins((prev) => {
      const next = new Set(prev);
      let changed = false;
      for (const k of keys) if (next.delete(k)) changed = true;
      if (!changed) return prev;
      savePinnedIds(next);
      return next;
    });
    setHiddenConvs((prev) => {
      const next = { ...prev };
      let changed = false;
      for (const k of keys) {
        if (k in next) {
          delete next[k];
          changed = true;
        }
      }
      if (!changed) return prev;
      saveHiddenConvs(next);
      return next;
    });
  }, []);

  const toggleSearch = () => {
    if (searchOpen) {
      setSearchOpen(false);
      setQuery("");
    } else {
      setSearchOpen(true);
    }
  };

  // v38（需求 14）：「仅从消息列表移出」——隐藏会话（记录隐藏时的时间戳）。
  const hideConversation = useCallback((key: string, ts: number) => {
    setHiddenConvs((prev) => {
      const next = { ...prev, [key]: ts || Date.now() };
      saveHiddenConvs(next);
      return next;
    });
  }, []);
  // v38（需求 14）：从「通讯录」点开会话 → 自动取消隐藏。
  const unhideConversation = useCallback((key: string) => {
    setHiddenConvs((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      saveHiddenConvs(next);
      return next;
    });
  }, []);
  // v38（需求 14）：隐藏后有新消息到达 → 自动重新出现（清除隐藏记录）。
  useEffect(() => {
    if (!snapshot) return;
    setHiddenConvs((prev) => {
      const keys = Object.keys(prev);
      if (keys.length === 0) return prev;
      let changed = false;
      const next = { ...prev };
      for (const k of keys) {
        const ts = conversationTs(snapshot, k);
        if (ts > prev[k]) {
          delete next[k];
          changed = true;
        }
      }
      if (!changed) return prev;
      saveHiddenConvs(next);
      return next;
    });
  }, [snapshot]);

  const openAccountSettings = useCallback((acc: AccountRecord) => {
    void setModal({ kind: "account", mode: "rename", providerId: acc.providerId, account: acc });
  }, []);

  const providerMap = useMemo(
    () => new Map((snapshot?.providers ?? []).map((p) => [p.id, p])),
    [snapshot]
  );

  // 主 Tab 左右滑动切换（聊天页 / 弹窗 / 输入框内不触发；列表行左滑由 IosSwipeRow 方向锁隔离）
  const tabIdx = TAB_ORDER.indexOf(iosTab);
  const goPrev = useCallback(() => {
    const i = TAB_ORDER.indexOf(iosTab);
    if (i > 0) setIosTab(TAB_ORDER[i - 1]);
  }, [iosTab]);
  const goNext = useCallback(() => {
    const i = TAB_ORDER.indexOf(iosTab);
    if (i >= 0 && i < TAB_ORDER.length - 1) setIosTab(TAB_ORDER[i + 1]);
  }, [iosTab]);
  useIosTabSwipe(Boolean(snapshot) && !inChat, goPrev, goNext);

  if (!snapshot) return <div className="ios-shell" />;

  return (
    <div className={`ios-shell ${contactBatch ? "batch-on" : ""}`.trim()}>
      {inChat ? (
        <div className="ios-chat-view">
          {mailOpenAccount ? (
            <IosMailPane
              account={mailOpenAccount}
              onBack={() => setMailOpenId(null)}
              onAccountsUpdated={(list) => setMailAccounts(list)}
            />
          ) : (
            <Stage />
          )}
        </div>
      ) : (
        <>
          <IosTopBar
            tab={iosTab}
            settingsSub={settingsSub}
            onSettingsBack={() => setSettingsSub(null)}
            latencyTesting={latencySpin}
            onRefreshLatency={() => void manualLatencyTest()}
            onAdd={() => setAddMenuOpen((v) => !v)}
            searchOpen={searchOpen}
            onToggleSearch={toggleSearch}
            batchMode={contactBatch}
            onToggleBatch={() => {
              setOpenKey("");
              setContactBatch((v) => !v);
            }}
          />
          {searchOpen && (iosTab === "messages" || iosTab === "contacts") ? (
            <div className="ios-search-bar" data-ios-search="1">
              <Icon name="search" size={15} strokeWidth={2.2} className="ios-search-ico" />
              <input
                className="ios-search-input"
                type="search"
                enterKeyHint="search"
                autoFocus
                value={query}
                placeholder={
                  iosTab === "messages" ? t("搜索会话、账号或预览文字") : t("搜索群聊或账号")
                }
                aria-label={iosTab === "messages" ? t("搜索会话") : t("搜索通讯录")}
                onChange={(ev) => setQuery(ev.target.value)}
              />
              {query ? (
                <button
                  type="button"
                  className="ios-search-clear"
                  aria-label={t("清除搜索")}
                  onClick={() => setQuery("")}
                >
                  <Icon name="close" size={12} strokeWidth={2.6} />
                </button>
              ) : null}
            </div>
          ) : null}
          <div className="ios-tab-content" data-tab={iosTab} data-tab-idx={tabIdx}>
            {iosTab === "messages" ? (
              <IosMessagesTab
                snapshot={snapshot}
                providerMap={providerMap}
                pins={pins}
                onTogglePin={togglePin}
                onOpenAccountSettings={openAccountSettings}
                hiddenConvs={hiddenConvs}
                onHideConversation={hideConversation}
                openKey={openKey}
                onOpenKeyChange={setOpenKey}
                query={searchOpen && iosTab === "messages" ? query : ""}
                onPickCueAvatar={setCueAvatarTarget}
                mailAccounts={mailAccounts}
                onOpenMail={(id) => setMailOpenId(id)}
                onAddMail={() => setMailAddOpen(true)}
              />
            ) : null}
            {iosTab === "contacts" ? (
              <IosContactsTab
                snapshot={snapshot}
                providerMap={providerMap}
                pins={pins}
                onTogglePin={togglePin}
                onSetPins={setPinsBulk}
                onRemoveKeys={removeKeys}
                onOpenAccountSettings={openAccountSettings}
                onUnhideConversation={unhideConversation}
                openKey={openKey}
                onOpenKeyChange={setOpenKey}
                query={searchOpen && iosTab === "contacts" ? query : ""}
                onPickCueAvatar={setCueAvatarTarget}
                batchMode={contactBatch}
                onExitBatch={() => setContactBatch(false)}
              />
            ) : null}
            {iosTab === "sync" ? (
              <div className="ios-sync-page">
                <SyncPane />
              </div>
            ) : null}
            {iosTab === "settings" ? (
              <IosSettingsPane
                sub={settingsSub}
                onSub={setSettingsSub}
                onOpenSync={() => {
                  setSettingsSub(null);
                  setIosTab("sync");
                }}
              />
            ) : null}
          </div>
          <IosTabBar />
          {addMenuOpen ? <IosAddMenu snapshot={snapshot} onClose={() => setAddMenuOpen(false)} /> : null}
        </>
      )}
      {cueAvatarTarget ? (
        <CueAgentAvatarModal acc={cueAvatarTarget} onClose={() => setCueAvatarTarget(null)} />
      ) : null}
      {mailAddOpen ? (
        <IosMailAddSheet
          onClose={() => setMailAddOpen(false)}
          onAdded={(list) => setMailAccounts(list)}
        />
      ) : null}
    </div>
  );
}
