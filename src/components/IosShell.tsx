import React, { useCallback, useEffect, useMemo, useState } from "react";
import type { AccountRecord, GroupChatMessage, GroupChatRecord, ManagerSnapshot, ProviderInfo } from "../types";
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
import { localizeAccountAlias, resolveAccountPresence } from "../lib/quota";
import { AccountAvatar, GroupAvatar, ProviderLogo } from "./common";
import { Icon } from "./Icons";
import { IosTabBar } from "./IosTabBar";
import { IosSwipeRow, type IosSwipeAction } from "./IosSwipeRow";
import { IosSettingsPane, iosSettingsSubTitle, type IosSettingsSub } from "./IosSettingsPane";
import { SyncPane } from "./SyncPane";
import { Stage } from "./Stage";
import { t, tBackend } from "../i18n";

const PINNED_KEY = "maam.desktop.pinnedIds";
// v38（需求 14）：iOS「仅从消息列表移出」的会话隐藏记录（key → 隐藏时的最后消息时间戳；本地持久化）。
const HIDDEN_CONVS_KEY = "maam.ios.hiddenConversations.v1";
const TAB_ORDER: IosTab[] = ["messages", "contacts", "sync", "settings"];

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

// ---------- 顶栏（极简：居中标题；消息页右上角仅 ↻ 测延迟 与 ＋ 新建/建群） ----------
function IosTopBar({
  tab,
  settingsSub,
  onSettingsBack,
  latencyTesting,
  onRefreshLatency,
  onAdd,
}: {
  tab: IosTab;
  settingsSub: IosSettingsSub;
  onSettingsBack: () => void;
  latencyTesting: boolean;
  onRefreshLatency: () => void;
  onAdd: () => void;
}) {
  let title = "Helm";
  let left: React.ReactNode = null;
  let right: React.ReactNode = null;
  if (tab === "messages") {
    title = "Helm";
    right = (
      <>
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
        <button
          type="button"
          className="ios-topbar-btn"
          title={t("新建 / 建群")}
          aria-label={t("新建 / 建群")}
          onClick={onAdd}
        >
          <Icon name="plus" size={22} strokeWidth={2.2} />
        </button>
      </>
    );
  } else if (tab === "contacts") {
    title = t("通讯录");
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

  if (conversations.length === 0) {
    return (
      <div className="ios-msg-empty">
        <div>{t("暂无聊天会话")}</div>
        <div className="ios-msg-empty-sub">
          {t("点右上角 ＋ 新建账号或发起群聊；也可以到「同步」里拉取电脑端的账号与聊天记录。")}
        </div>
      </div>
    );
  }

  return (
    <>
    <div className="ios-msg-list">
      {conversations.map((c) => {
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
                <AccountAvatar acc={c.acc} provider={c.provider} size={46} />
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
      <div className="ios-sheet-scrim" onClick={() => { if (!deleteBusy) setDeleteTarget(null); }}>
        <div className="ios-sheet" role="dialog" aria-modal="true" onClick={(ev) => ev.stopPropagation()}>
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
        </div>
      </div>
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

function IosContactsTab({
  snapshot,
  providerMap,
  pins,
  onTogglePin,
  onOpenAccountSettings,
  onUnhideConversation,
  openKey,
  onOpenKeyChange,
}: {
  snapshot: ManagerSnapshot;
  providerMap: Map<string, ProviderInfo>;
  pins: Set<string>;
  onTogglePin: (id: string) => void;
  onOpenAccountSettings: (acc: AccountRecord) => void;
  onUnhideConversation: (key: string) => void;
  openKey: string;
  onOpenKeyChange: (key: string) => void;
}) {
  const unread = useStore((s) => s.unread);
  const hiddenProviders = useStore((s) => s.hiddenProviders);

  const sections = useMemo<IosContactSection[]>(() => {
    const out: IosContactSection[] = [];
    if (snapshot.groupChats.length > 0) {
      const groups = snapshot.groupChats
        .slice()
        .sort((a, b) => latestMessageTimestamp(b.messages) - latestMessageTimestamp(a.messages));
      out.push({ key: "groups", title: t("群聊"), groups });
    }
    for (const p of snapshot.providers) {
      if (!p.enabled || hiddenProviders[p.id]) continue;
      const accounts = snapshot.accounts.filter((a) => a.providerId === p.id);
      if (accounts.length === 0) continue;
      out.push({ key: `provider:${p.id}`, title: p.shortName || p.name || p.id, provider: p, accounts });
    }
    return out;
  }, [snapshot, hiddenProviders]);

  if (sections.length === 0) {
    return (
      <div className="ios-msg-empty">
        <div>{t("暂无账号或群聊")}</div>
        <div className="ios-msg-empty-sub">{t("点「消息」右上角 ＋ 新建账号或发起群聊。")}</div>
      </div>
    );
  }

  return (
    <div className="ios-contact-wrap">
      {sections.map((sec) => (
        <div className="ios-contact-section" key={sec.key}>
          <div className="ios-contact-section-head">
            <span>{sec.title}</span>
            <span className="ios-contact-section-count">{sec.groups ? sec.groups.length : sec.accounts?.length ?? 0}</span>
          </div>
          <div className="ios-contact-list">
            {sec.groups
              ? sec.groups.map((g) => {
                  const key = `group:${g.id}`;
                  const pinned = pins.has(key);
                  const count = unread[key] ?? 0;
                  return (
                    <IosSwipeRow
                      key={key}
                      open={openKey === key}
                      onOpenChange={(o) => onOpenKeyChange(o ? key : "")}
                      className={pinned ? "pinned" : ""}
                      actions={[
                        {
                          key: "pin",
                          label: pinned ? t("取消置顶") : t("置顶"),
                          icon: "pin",
                          className: `pin ${pinned ? "active" : ""}`,
                          onClick: () => onTogglePin(key),
                        },
                      ]}
                      onClick={() => {
                        onOpenKeyChange("");
                        // v38（需求 14）：从「通讯录」点开自动取消「仅从消息列表移出」的隐藏。
                        onUnhideConversation(key);
                        selectGroup(g.id);
                      }}
                    >
                      <div className="ios-contact-row">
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
                  const presence = resolveAccountPresence(snapshot, acc);
                  const sub =
                    presence.state === "offline"
                      ? t("需重登")
                      : acc.quotaText && acc.quotaText !== "协议已连接"
                        ? tBackend(acc.quotaText)
                        : presence.label;
                  return (
                    <IosSwipeRow
                      key={key}
                      open={openKey === key}
                      onOpenChange={(o) => onOpenKeyChange(o ? key : "")}
                      className={pinned ? "pinned" : ""}
                      actions={[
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
                      ]}
                      onClick={() => {
                        onOpenKeyChange("");
                        // v38（需求 14）：从「通讯录」点开自动取消「仅从消息列表移出」的隐藏。
                        onUnhideConversation(key);
                        void switchToAccount(acc.providerId, acc.uuid);
                      }}
                    >
                      <div className="ios-contact-row">
                        <AccountAvatar acc={acc} provider={providerMap.get(acc.providerId)} size={44} presence={presence.state} />
                        <div className="ios-msg-main">
                          <div className="ios-msg-top">
                            <span className="ios-msg-name">{localizeAccountAlias(acc.alias)}</span>
                            {count > 0 ? <span className="ios-msg-badge">{count > 99 ? "99+" : count}</span> : null}
                          </div>
                          <div className="ios-msg-bottom">
                            <span className="ios-msg-preview">{sub}</span>
                          </div>
                        </div>
                      </div>
                    </IosSwipeRow>
                  );
                })}
          </div>
        </div>
      ))}
    </div>
  );
}

// ---------- 消息页右上角 ＋ 菜单（新建 / 建群 / 自定义平台 / 管理账号与平台） ----------
function IosAddMenu({ snapshot, onClose }: { snapshot: ManagerSnapshot; onClose: () => void }) {
  const hiddenProviders = useStore((s) => s.hiddenProviders);
  const providers = snapshot.providers.filter((p) => p.enabled && !hiddenProviders[p.id]);
  const run = (fn: () => void) => {
    onClose();
    fn();
  };
  return (
    <>
      <div className="ios-add-menu-scrim" onClick={onClose} />
      <div className="ios-add-menu" role="menu">
        <button
          type="button"
          className="ctx-item"
          onClick={() => run(() => void setModal({ kind: "group" }))}
        >
          <Icon name="group" size={15} /> {t("发起多 AI 群聊")}
        </button>
        <div className="ctx-sep" />
        {providers.map((p) => (
          <button
            key={p.id}
            type="button"
            className="ctx-item"
            onClick={() => run(() => void setModal({ kind: "account", mode: "add", providerId: p.id }))}
          >
            <ProviderLogo provider={p} size={15} /> {t("新增 {0} 账号", p.shortName)}
          </button>
        ))}
        <div className="ctx-sep" />
        <button
          type="button"
          className="ctx-item"
          onClick={() => run(() => void setModal({ kind: "customProvider" }))}
        >
          <Icon name="plus" size={15} /> {t("新增自定义平台")}
        </button>
        <button
          type="button"
          className="ctx-item"
          onClick={() => run(() => void setModal({ kind: "manage" }))}
        >
          <Icon name="settings" size={15} /> {t("管理账号与平台")}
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
  // v37：「延迟测速不乱转」——只在手动点右上角 ↻ 时短暂旋转（不过度依赖后端 pending 状态）。
  const [latencySpin, setLatencySpin] = useState(false);
  const spinTimerRef = useState<{ id: number | null }>(() => ({ id: null }))[0];
  const latencyInitRef = useState<{ done: boolean }>(() => ({ done: false }))[0];

  useIosViewportFit(Boolean(snapshot));

  // v37：延迟测速「不乱转」——仅在打开 App 第一次自动测一次；之后只有手动点右上角 ↻ 才重测。
  // 探测完成事件只读取缓存结果刷新数字，绝不再强制重测、也没有 5 分钟周期轮询 / 下拉即测。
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

  // 切换主 Tab 时：关闭 ＋ 菜单，设置子页回到根页。
  useEffect(() => {
    setAddMenuOpen(false);
    if (iosTab !== "settings") setSettingsSub(null);
  }, [iosTab]);

  const activeGroupId = snapshot?.activeGroupId ?? null;
  const activeAccount = snapshot?.activeAccount ?? null;
  const chatTargetExists = Boolean(activeGroupId || activeAccount || stageFocus);
  const inChat = Boolean(snapshot) && iosChatOpen && !stageCleared && chatTargetExists;

  const togglePin = useCallback((id: string) => {
    setPins((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      savePinnedIds(next);
      return next;
    });
  }, []);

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
    <div className="ios-shell">
      {inChat ? (
        <div className="ios-chat-view">
          <Stage />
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
          />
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
              />
            ) : null}
            {iosTab === "contacts" ? (
              <IosContactsTab
                snapshot={snapshot}
                providerMap={providerMap}
                pins={pins}
                onTogglePin={togglePin}
                onOpenAccountSettings={openAccountSettings}
                onUnhideConversation={unhideConversation}
                openKey={openKey}
                onOpenKeyChange={setOpenKey}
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
    </div>
  );
}
