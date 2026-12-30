import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AccountProxyLatency, AccountRecord, CueDirectChatRecord, GroupChatMessage, GroupChatRecord, ManagerSnapshot, ProviderInfo } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  accountDragActive,
  clearUnread,
  confirmAction,
  getActiveAccountDrag,
  getState,
  HELM_ACCOUNT_MIME,
  notifyInlineError,
  parseSplitSlotKey,
  readAccountDragPayload,
  retestProxyLatencies,
  selectGroup,
  setActiveAccountDrag,
  setModal,
  setSideMode,
  setSidebarCollapsed,
  splitKeyOf,
  switchToAccount,
  useFpRunningWatcher,
  useProxyLatencyWatcher,
  useStore,
} from "../lib/store";
import {
  buildSidebarQuotaSummary,
  localizeAccountAlias,
  resolveAccountPresence,
  resolveQuotaState,
  supportsLightweightMode,
  usesNativeDirectStage,
  type AccountPresence,
  type SidebarQuotaSummary,
} from "../lib/quota";
import { formatShortTime, latestMessageTimestamp } from "../lib/format";
import {
  AccountAvatar,
  GroupAvatarCells,
  groupAvatarCells,
  PresenceDot,
  ProviderLogo,
  QuotaCard,
  sameGroupAvatarCells,
  type GroupAvatarCell,
} from "./common";
import { Icon } from "./Icons";
import { CueAgentAvatarModal } from "./CueHeaderBar";
import { t, tBackend } from "../i18n";

const PINNED_KEY = "maam.desktop.pinnedIds";
const COLLAPSED_KEY = "maam.desktop.collapsedGroups";

function loadStringArray(key: string): string[] {
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function saveStringArray(key: string, values: Iterable<string>): void {
  try {
    localStorage.setItem(key, JSON.stringify([...values]));
  } catch {
    // ignore
  }
}

// ===== v39.7（第 12 项）：桌面端「消息」视图（与 iOS 消息 Tab 同一套最近会话逻辑）=====
const DESKTOP_HIDDEN_CONVS_KEY = "maam.desktop.hiddenConversations.v1";

function loadDesktopHiddenConvs(): Record<string, number> {
  try {
    const raw = localStorage.getItem(DESKTOP_HIDDEN_CONVS_KEY);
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

function saveDesktopHiddenConvs(next: Record<string, number>): void {
  try {
    localStorage.setItem(DESKTOP_HIDDEN_CONVS_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
}

/** 按会话 key 计算当前最新消息时间戳（用于「移出消息列表」后有新消息自动重新出现）。 */
function convTsOf(snapshot: ManagerSnapshot, key: string): number {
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

/** 微信风列表时间：今天 HH:mm / 昨天 / M月D日 / YYYY/M/D（与 iOS 消息列表一致）。 */
function formatConvListTime(ts: number): string {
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

function convPreviewText(messages: GroupChatMessage[], isGroup: boolean): string {
  const last = messages[messages.length - 1];
  if (!last) return "";
  const content = (last.content ?? "").trim().replace(/\s+/g, " ");
  const text = content || (last.media && last.media.length > 0 ? t("[图片]") : "");
  const who = last.role === "user" ? t("我") : last.senderName || (isGroup ? "AI" : "");
  if (!who) return text;
  return `${who}: ${text}`;
}

interface SideConversation {
  key: string;
  kind: "direct" | "group";
  ts: number;
  preview: string;
  acc?: AccountRecord;
  provider?: ProviderInfo;
  group?: GroupChatRecord;
}

interface ConvMenuState {
  x: number;
  y: number;
  key: string;
}

/** v39.7：消息会话右键菜单（置顶 / 取消置顶 / 移出消息列表）。 */
function ConvContextMenu({
  ctx,
  pinned,
  onTogglePin,
  onHide,
  onClose,
}: {
  ctx: ConvMenuState;
  pinned: boolean;
  onTogglePin: (key: string) => void;
  onHide: () => void;
  onClose: () => void;
}) {
  useEffect(() => {
    const close = () => onClose();
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
    };
  }, [onClose]);
  return (
    <div className="ctx-menu" style={{ left: ctx.x, top: ctx.y }} onMouseDown={(ev) => ev.stopPropagation()} role="menu">
      <button
        type="button"
        className="ctx-item"
        onClick={() => {
          onClose();
          onTogglePin(ctx.key);
        }}
      >
        <Icon name="pin" size={13} /> {pinned ? t("取消置顶") : t("置顶")}
      </button>
      <button
        type="button"
        className="ctx-item"
        onClick={() => {
          onClose();
          onHide();
        }}
      >
        <Icon name="close" size={13} strokeWidth={2.2} /> {t("移出消息列表")}
      </button>
    </div>
  );
}

// ---------- Quota strip ----------
function QuotaStrip({ acc, summary }: { acc: AccountRecord; summary: SidebarQuotaSummary | null }) {
  if (!summary) return null;
  const bar =
    summary.barPct !== null ? (
      <span className={`qs-track ${summary.tone}`}>
        <i style={{ width: `${Math.max(0, Math.min(100, summary.barPct))}%` }} />
      </span>
    ) : null;
  return (
    <div className="qs-strip" data-quota-uuid={acc.uuid} data-quota-provider={acc.providerId}>
      {bar}
      <span className="qs-text qs-text-full">{summary.wideText}</span>
      <span className="qs-text qs-text-mid">{summary.narrowText}</span>
      {summary.resetText ? <span className="qs-reset">· {summary.resetText}</span> : null}
    </div>
  );
}

interface QuotaHoverState {
  providerId: string;
  uuid: string;
  top: number;
  left: number;
  width: number;
}

// ---------- Account row ----------
interface AccountRowProps {
  acc: AccountRecord;
  provider?: ProviderInfo;
  active: boolean;
  /** v33.2：左侧竖条颜色 — 协议账号在右侧舞台/分屏打开 = "proto"（绿）；网页账号独立窗口正在运行 = "web"（蓝）；空 = 不亮条。 */
  litKind: "proto" | "web" | "";
  /** v33.2：该账号正在右侧舞台（单屏或 2/4 分屏格）上显示 — 作为浅灰选中底色依据。 */
  stageSelected: boolean;
  presence: AccountPresence;
  quota: SidebarQuotaSummary | null;
  preview: string;
  previewWarn: boolean;
  timeText: string;
  pinned: boolean;
  unread: number;
  batchMode: boolean;
  checked: boolean;
  switching: boolean;
  /** v32.3: sidebar drag & drop — this row is currently being dragged / is a drop target. */
  dragging: boolean;
  dragOver: boolean;
  /** v32.3: windows web-capable provider — show the 1-click globe button (open / focus standalone browser window). */
  canOpenWindow: boolean;
  /** v33.0: 支持协议模式的服务（Muse / Hark / 小豆 / Cue / Dot / Gemini）— 悬停操作条左侧的「协议聊天」图标。 */
  canOpenProtocol: boolean;
  /** v33.0: 当前模式小徽标：协议（淡绿）/ 网页（淡蓝灰）。 */
  modeKind: "proto" | "web";
  /** v33.1: 当前配置代理的轻量延迟徽标（后端按唯一节点去重低频探测）。 */
  latency?: AccountProxyLatency;
  onClick: (acc: AccountRecord) => void;
  onContextMenu: (ev: React.MouseEvent, acc: AccountRecord) => void;
  onToggleCheck: (key: string) => void;
  onTogglePin: (id: string) => void;
  onRemove: (acc: AccountRecord) => void;
  /** v39.7：Cue 账号点击头像换头像（桌面侧栏）。 */
  onPickAvatar: (acc: AccountRecord) => void;
  onHoverQuota: (acc: AccountRecord, el: HTMLElement | null) => void;
  onOpenWindow: (acc: AccountRecord) => void;
  onOpenProtocol: (acc: AccountRecord) => void;
  onDragStart: (acc: AccountRecord, ev: React.DragEvent) => void;
  onDragOver: (acc: AccountRecord, ev: React.DragEvent) => void;
  onDragLeave: (acc: AccountRecord) => void;
  onDrop: (acc: AccountRecord, ev: React.DragEvent) => void;
  onDragEnd: () => void;
}

const AccountRow = React.memo(function AccountRow({
  acc,
  provider,
  active,
  litKind,
  stageSelected,
  presence,
  quota,
  preview,
  previewWarn,
  timeText,
  pinned,
  unread,
  batchMode,
  checked,
  switching,
  dragging,
  dragOver,
  canOpenWindow,
  canOpenProtocol,
  modeKind,
  latency,
  onClick,
  onContextMenu,
  onToggleCheck,
  onTogglePin,
  onRemove,
  onPickAvatar,
  onHoverQuota,
  onOpenWindow,
  onOpenProtocol,
  onDragStart,
  onDragOver,
  onDragLeave,
  onDrop,
  onDragEnd,
}: AccountRowProps) {
  const id = `acc:${acc.providerId}:${acc.uuid}`;
  // v32.3: never start a row drag when the press began on the hover action buttons (globe / pin / trash).
  const opsDownRef = useRef(false);
  return (
    <div
      className={`sb-row ${litKind ? `open lit-${litKind}` : ""} ${active ? "active" : ""} ${!litKind && stageSelected ? "sel" : ""} ${switching ? "switching" : ""} ${pinned ? "pinned" : ""} ${dragging ? "dragging" : ""} ${dragOver ? "drag-over" : ""}`}
      data-account-key={`${acc.providerId}:${acc.uuid}`}
      data-mode={modeKind}
      data-web-running={modeKind === "web" && litKind === "web" ? "1" : "0"}
      draggable={!batchMode}
      onMouseDown={(ev) => {
        opsDownRef.current = Boolean((ev.target as HTMLElement).closest(".sb-row-ops"));
      }}
      onDragStart={(ev) => {
        if (opsDownRef.current) {
          ev.preventDefault();
          return;
        }
        onDragStart(acc, ev);
      }}
      onDragOver={(ev) => onDragOver(acc, ev)}
      onDragLeave={() => onDragLeave(acc)}
      onDrop={(ev) => onDrop(acc, ev)}
      onDragEnd={onDragEnd}
      onClick={() => onClick(acc)}
      onContextMenu={(ev) => onContextMenu(ev, acc)}
      role="button"
      tabIndex={0}
      onKeyDown={(ev) => {
        if (ev.key === "Enter") onClick(acc);
      }}
    >
      {batchMode ? (
        <span
          className={`sb-check ${checked ? "checked" : ""}`}
          onClick={(ev) => {
            ev.stopPropagation();
            onToggleCheck(id);
          }}
          role="checkbox"
          aria-checked={checked}
        >
          {checked ? <Icon name="check" size={11} strokeWidth={2.6} /> : null}
        </span>
      ) : null}
      <AccountAvatar
        acc={acc}
        provider={provider}
        presence={presence.state}
        onAvatarClick={acc.providerId === "cue" && !batchMode ? () => onPickAvatar(acc) : undefined}
      />
      <div className="sb-row-main">
        <div className="sb-row-top">
          <span className="sb-name">{localizeAccountAlias(acc.alias)}</span>
          {/* v35.2：右侧统一徽标簇（协议/网页 + 延迟 + 时间），等宽徽标与等宽数字纵向对齐；无时间时不留空位，直接紧贴最右 */}
          <span className="sb-row-meta">
            <span
              className={`sb-mode-badge ${modeKind}`}
              title={modeKind === "proto" ? t("当前为协议模式（原生协议聊天）") : t("当前为网页模式（独立指纹浏览器窗口）")}
            >
              {modeKind === "proto" ? t("协议") : t("网页")}
            </span>
            {latency ? <LatencyBadge latency={latency} /> : null}
            {timeText ? <span className="sb-time">{timeText}</span> : null}
          </span>
        </div>
        {preview || unread > 0 ? (
          <div className={`sb-preview ${previewWarn ? "warn" : ""}`}>
            <span className="sb-preview-text">{preview}</span>
            {/* v35.2：未读蓝色角标移到第二行预览文字末尾，不再占用第一行右侧徽标宽度 */}
            {unread > 0 ? <span className="sb-unread">{unread > 99 ? "99+" : unread}</span> : null}
          </div>
        ) : null}
        {presence.state !== "offline" ? (
          <div
            className="qs-hover-zone"
            onMouseEnter={(ev) => onHoverQuota(acc, ev.currentTarget)}
            onMouseLeave={() => onHoverQuota(acc, null)}
          >
            <QuotaStrip acc={acc} summary={quota} />
          </div>
        ) : null}
      </div>
      {!batchMode ? (
        <span className="sb-row-ops" onClick={(ev) => ev.stopPropagation()}>
          {canOpenProtocol ? (
            <button
              type="button"
              className="sb-op proto-chat"
              title={t("打开协议聊天")}
              aria-label={t("打开协议聊天")}
              onClick={() => onOpenProtocol(acc)}
            >
              <Icon name="proto-chat" size={13} />
            </button>
          ) : null}
          {canOpenWindow ? (
            <button type="button" className="sb-op globe" title={t("打开 / 置顶浏览器窗口")} aria-label={t("打开 / 置顶浏览器窗口")} onClick={() => onOpenWindow(acc)}>
              <Icon name="globe" size={13} />
            </button>
          ) : null}
          <button type="button" className={`sb-op ${pinned ? "active" : ""}`} title={pinned ? t("取消置顶") : t("置顶会话")} onClick={() => onTogglePin(id)}>
            <Icon name="pin" size={13} />
          </button>
          <button type="button" className="sb-op danger" title={t("移除该账号")} onClick={() => onRemove(acc)}>
            <Icon name="trash" size={13} />
          </button>
        </span>
      ) : null}
    </div>
  );
}, accountRowPropsEqual);

// v38（H7）：AccountRow 自定义比较器——按实际渲染的标量 props 比较（不依赖对象引用），
// 快照重建时未变化的账号行直接跳过重绘。
function sameQuota(a: SidebarQuotaSummary | null, b: SidebarQuotaSummary | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.tone === b.tone &&
    a.barPct === b.barPct &&
    a.wideText === b.wideText &&
    a.narrowText === b.narrowText &&
    a.resetText === b.resetText &&
    a.title === b.title
  );
}

function sameLatency(a?: AccountProxyLatency, b?: AccountProxyLatency): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.status === b.status && a.latencyMs === b.latencyMs && a.providerId === b.providerId && a.uuid === b.uuid;
}

function accountRowPropsEqual(prev: AccountRowProps, next: AccountRowProps): boolean {
  const a = prev.acc;
  const b = next.acc;
  if (a !== b) {
    if (
      a.providerId !== b.providerId ||
      a.uuid !== b.uuid ||
      a.alias !== b.alias ||
      a.autoAlias !== b.autoAlias ||
      (a.avatarUrl ?? "") !== (b.avatarUrl ?? "")
    ) {
      return false;
    }
  }
  if (prev.provider !== next.provider) {
    if (
      prev.provider?.id !== next.provider?.id ||
      prev.provider?.name !== next.provider?.name ||
      prev.provider?.shortName !== next.provider?.shortName
    ) {
      return false;
    }
  }
  if (
    prev.active !== next.active ||
    prev.litKind !== next.litKind ||
    prev.stageSelected !== next.stageSelected ||
    prev.presence.state !== next.presence.state ||
    prev.preview !== next.preview ||
    prev.previewWarn !== next.previewWarn ||
    prev.timeText !== next.timeText ||
    prev.pinned !== next.pinned ||
    prev.unread !== next.unread ||
    prev.batchMode !== next.batchMode ||
    prev.checked !== next.checked ||
    prev.switching !== next.switching ||
    prev.dragging !== next.dragging ||
    prev.dragOver !== next.dragOver ||
    prev.canOpenWindow !== next.canOpenWindow ||
    prev.canOpenProtocol !== next.canOpenProtocol ||
    prev.modeKind !== next.modeKind
  ) {
    return false;
  }
  if (!sameQuota(prev.quota, next.quota) || !sameLatency(prev.latency, next.latency)) return false;
  return (
    prev.onClick === next.onClick &&
    prev.onContextMenu === next.onContextMenu &&
    prev.onToggleCheck === next.onToggleCheck &&
    prev.onTogglePin === next.onTogglePin &&
    prev.onRemove === next.onRemove &&
    prev.onPickAvatar === next.onPickAvatar &&
    prev.onHoverQuota === next.onHoverQuota &&
    prev.onOpenWindow === next.onOpenWindow &&
    prev.onOpenProtocol === next.onOpenProtocol &&
    prev.onDragStart === next.onDragStart &&
    prev.onDragOver === next.onDragOver &&
    prev.onDragLeave === next.onDragLeave &&
    prev.onDrop === next.onDrop &&
    prev.onDragEnd === next.onDragEnd
  );
}

// v33.1：代理延迟小徽标（协议/网页徽标右侧、时间左侧）——绿 <300ms / 橙 300-799ms / 红 ≥800ms 或超时，直连淡灰，未测出 --。
// 只读 store 里后端去重缓存的轻量数字，无高频轮询、不挤占账号名（white-space: nowrap + flex-shrink: 0）。
const LatencyBadge = React.memo(function LatencyBadge({ latency }: { latency: AccountProxyLatency }) {
  let level = "pending";
  let text = "--";
  let title = t("正在测速…");
  if (latency.status === "direct") {
    level = "direct";
    text = t("直连");
    title = t("该账号未配置代理（直连，无延迟数据）");
  } else if (latency.status === "pending") {
    level = "pending";
    text = "--";
    title = t("正在测速…");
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
    <span className={`sb-lat ${level}`} title={title}>
      {text}
    </span>
  );
});

// ---------- Group row ----------
interface GroupRowProps {
  /** v38（H7）：不再传整份 snapshot，只传算好的群头像单元格数据（按内容比较）。 */
  avatarCells: GroupAvatarCell[];
  group: GroupChatRecord;
  active: boolean;
  preview: string;
  timeText: string;
  pinned: boolean;
  unread: number;
  onClick: (id: string) => void;
  onTogglePin: (id: string) => void;
}

function groupRowPropsEqual(prev: GroupRowProps, next: GroupRowProps): boolean {
  return (
    prev.active === next.active &&
    prev.preview === next.preview &&
    prev.timeText === next.timeText &&
    prev.pinned === next.pinned &&
    prev.unread === next.unread &&
    prev.onClick === next.onClick &&
    prev.onTogglePin === next.onTogglePin &&
    prev.group.id === next.group.id &&
    prev.group.name === next.group.name &&
    prev.group.members.length === next.group.members.length &&
    sameGroupAvatarCells(prev.avatarCells, next.avatarCells)
  );
}

const GroupRow = React.memo(function GroupRow({ avatarCells, group, active, preview, timeText, pinned, unread, onClick, onTogglePin }: GroupRowProps) {
  const id = `group:${group.id}`;
  return (
    <div className={`sb-row sb-group-row ${active ? "open active" : ""} ${pinned ? "pinned" : ""}`} onClick={() => onClick(group.id)} role="button" tabIndex={0}>
      <GroupAvatarCells cells={avatarCells} />
      <div className="sb-row-main">
        <div className="sb-row-top">
          <span className="sb-name">{group.name}</span>
          <span className="sb-row-meta">
            {timeText ? <span className="sb-time">{timeText}</span> : null}
          </span>
        </div>
        <div className="sb-preview">
          <span className="sb-preview-text">{preview}</span>
          {unread > 0 ? <span className="sb-unread">{unread > 99 ? "99+" : unread}</span> : null}
        </div>
        <div className="sb-group-meta">{t("{0} 个成员", group.members.length)}</div>
      </div>
      <span className="sb-row-ops" onClick={(ev) => ev.stopPropagation()}>
        <button type="button" className={`sb-op ${pinned ? "active" : ""}`} title={pinned ? t("取消置顶") : t("置顶会话")} onClick={() => onTogglePin(id)}>
          <Icon name="pin" size={13} />
        </button>
      </span>
    </div>
  );
}, groupRowPropsEqual);

// v32.3 路线B：这些纯协议服务的账号没有可打开的网页窗口（其余 Windows 账号都可一键打开/置顶独立浏览器窗口）。
function providerHasWebWindow(providerId: string): boolean {
  return providerId !== "cue" && providerId !== "dot" && providerId !== "gemini" && providerId !== "pickle";
}

// v33.0：侧栏悬停「协议聊天」图标 — 支持协议模式的服务（Muse / Hark / 小豆，以及原生协议的 Cue / Dot / Gemini）。
function accountSupportsProtocol(acc: AccountRecord, platform?: string): boolean {
  return usesNativeDirectStage(acc, platform) || supportsLightweightMode(acc, platform);
}

// ---------- Context menu ----------
interface CtxMenuState {
  x: number;
  y: number;
  acc: AccountRecord;
}

function AccountContextMenu({
  ctx,
  snapshot,
  onOpenWindow,
  onClose,
}: {
  ctx: CtxMenuState;
  snapshot: ManagerSnapshot;
  onOpenWindow: (acc: AccountRecord) => void;
  onClose: () => void;
}) {
  const acc = ctx.acc;
  const provider = snapshot.providers.find((p) => p.id === acc.providerId);
  const native = usesNativeDirectStage(acc, snapshot.platform);
  const canSwitchMode = supportsLightweightMode(acc, snapshot.platform);
  const isWindows = snapshot.platform === "windows";

  useEffect(() => {
    const close = () => onClose();
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
    };
  }, [onClose]);

  const run = (fn: () => unknown) => {
    onClose();
    void Promise.resolve(fn()).catch((err) => notifyInlineError(err));
  };

  return (
    <div
      className="ctx-menu"
      style={{ left: ctx.x, top: ctx.y }}
      onMouseDown={(ev) => ev.stopPropagation()}
      role="menu"
    >
      {isWindows && providerHasWebWindow(acc.providerId) ? (
        <button type="button" className="ctx-item" onClick={() => {
          onClose();
          onOpenWindow(acc);
        }}>
          <Icon name="globe" size={13} /> {t("打开 / 置顶浏览器窗口")}
        </button>
      ) : null}
      <button type="button" className="ctx-item" onClick={() => run(() => switchToAccount(acc.providerId, acc.uuid))}>
        {t("切换到该账号")}
      </button>
      {/* v38（需求 10）：Pickle 账号右键菜单补「重新登录」入口（打开 Pickle 登录弹窗：短信登录 / 邀请码 / 画像设置）。 */}
      {acc.providerId === "pickle" ? (
        <button
          type="button"
          className="ctx-item"
          onClick={() => {
            onClose();
            void setModal({ kind: "auth", providerId: acc.providerId, uuid: acc.uuid });
          }}
        >
          <Icon name="refresh" size={13} /> {t("重新登录")}
        </button>
      ) : null}
      <div className="ctx-sep" />
      <button type="button" className="ctx-item" onClick={() => run(async () => acceptSnapshot(await api.reloadAccount(acc.providerId, acc.uuid)))}>
        {t("刷新网页")}
      </button>
      {canSwitchMode ? (
        <button
          type="button"
          className="ctx-item"
          onClick={() => run(async () => acceptSnapshot(await api.setAccountLightweightChat(acc.providerId, acc.uuid, !native)))}
        >
          {native ? t("切回网页模式") : t("切到协议模式")}
        </button>
      ) : null}
      {isWindows && !native ? (
        <>
          <button
            type="button"
            className="ctx-item"
            onClick={() =>
              run(async () => {
                const seed = await api.rotateFpSeed(acc.providerId, acc.uuid);
                notifyInlineError(`FP #${seed}`);
              })
            }
          >
            {t("换新指纹")}
          </button>
          <button
            type="button"
            className="ctx-item"
            onClick={() => run(async () => {
              await api.sleepFpAccount(acc.uuid);
            })}
          >
            {t("休眠释放")}
          </button>
        </>
      ) : null}
      <button
        type="button"
        className="ctx-item"
        onClick={() =>
          run(async () => {
            await api.copyAccountCookie(acc.providerId, acc.uuid);
          })
        }
      >
        {t("复制 Cookie")}
      </button>
      <button
        type="button"
        className="ctx-item"
        onClick={() => {
          onClose();
          void setModal({ kind: "account", mode: "rename", providerId: acc.providerId, account: acc });
        }}
      >
        {t("编辑账号")}
      </button>
      <div className="ctx-sep" />
      <button
        type="button"
        className="ctx-item danger"
        onClick={() => {
          onClose();
          confirmAction(
            t("移除账号"),
            t("确定移除「{0}」吗？只会从 Alan 移除该账号，不会删除远端平台账号。", localizeAccountAlias(acc.alias)),
            t("移除"),
            true,
            () => {
              void api.removeAccount(acc.providerId, acc.uuid).then(acceptSnapshot).catch(notifyInlineError);
            }
          );
        }}
      >
        {t("移除该账号")}
      </button>
      {provider ? <div className="ctx-brand">{provider.shortName}</div> : null}
    </div>
  );
}

// ---------- Quick add menu ----------
function QuickAddMenu({
  snapshot,
  hiddenProviders,
  onClose,
}: {
  snapshot: ManagerSnapshot;
  hiddenProviders: Record<string, true>;
  onClose: () => void;
}) {
  useEffect(() => {
    const close = () => onClose();
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
    };
  }, [onClose]);
  // v35.1：被「管理账号与平台」隐藏的平台不在 + 号新增菜单出现。
  const providers = snapshot.providers.filter((p) => p.enabled && !hiddenProviders[p.id]);
  return (
    <div className="quick-add-menu" onMouseDown={(ev) => ev.stopPropagation()} role="menu">
      <button
        type="button"
        className="ctx-item"
        onClick={() => {
          onClose();
          void setModal({ kind: "group" });
        }}
      >
        <Icon name="group" size={14} /> {t("发起多 AI 群聊")}
      </button>
      <div className="ctx-sep" />
      {providers.map((p) => (
        <button
          key={p.id}
          type="button"
          className="ctx-item"
          onClick={() => {
            onClose();
            void setModal({ kind: "account", mode: "add", providerId: p.id });
          }}
        >
          <ProviderLogo provider={p} size={15} /> {t("新增 {0} 账号", p.shortName)}
        </button>
      ))}
      <div className="ctx-sep" />
      {/* v35.2：补回「新增自定义平台」入口（复用统一表单弹窗 CustomProviderModal） */}
      <button
        type="button"
        className="ctx-item quick-add-custom-provider"
        onClick={() => {
          onClose();
          void setModal({ kind: "customProvider" });
        }}
      >
        <Icon name="plus" size={14} /> {t("新增自定义平台")}
      </button>
      {/* v35.1：管理账号与平台 —— 批量删除账号 / 编辑删除自定义平台 / 隐藏恢复内置平台 */}
      <button
        type="button"
        className="ctx-item quick-add-manage"
        onClick={() => {
          onClose();
          void setModal({ kind: "manage" });
        }}
      >
        <Icon name="settings" size={14} /> {t("管理账号与平台")}
      </button>
    </div>
  );
}

// ---------- Sidebar ----------
// v39.7.1：侧栏快照轻量签名——只取侧栏真正渲染 / 判断用到的字段（平台、账号、平台列表、群聊与直聊的最后一条消息及最新时间戳）；
// 后台无关账号流式吐字、其它快照字段变化时签名不变，Sidebar 直接跳过整栏重绘。
function sidebarMsgBrief(m?: GroupChatMessage): unknown {
  if (!m) return null;
  return [m.id, m.role, m.senderName, m.content, m.createdAtMs, m.media?.length ?? 0];
}

function sidebarChatsBrief(messages?: GroupChatMessage[]): unknown {
  const list = messages ?? [];
  let maxTs = 0;
  for (const m of list) {
    if (m.createdAtMs && m.createdAtMs > maxTs) maxTs = m.createdAtMs;
  }
  return [list.length, maxTs, sidebarMsgBrief(list[list.length - 1])];
}

function computeSidebarSnapshotSignature(snap: ManagerSnapshot): string {
  return JSON.stringify([
    snap.platform,
    snap.activeAccount ? `${snap.activeAccount.providerId}:${snap.activeAccount.uuid}` : "",
    snap.activeGroupId ?? "",
    snap.accountErrors ?? [],
    snap.customProviders ?? [],
    snap.providers,
    snap.accounts,
    snap.groupChats.map((g) => [g.id, g.name, g.createdAtMs, g.members, sidebarChatsBrief(g.messages)]),
    (snap.cueDirectChats ?? []).map((c) => [
      c.providerId ?? "cue",
      c.accountUuid,
      c.activeTopicId ?? "",
      c.activeTopicTitle ?? "",
      sidebarChatsBrief(c.messages),
    ]),
  ]);
}

const sidebarSnapshotSigCache = new WeakMap<ManagerSnapshot, string>();

function sidebarSnapshotSignature(snap: ManagerSnapshot | null): string {
  if (!snap) return "null";
  const hit = sidebarSnapshotSigCache.get(snap);
  if (hit !== undefined) return hit;
  const next = computeSidebarSnapshotSignature(snap);
  sidebarSnapshotSigCache.set(snap, next);
  return next;
}

export function Sidebar() {
  const snapshot = useStore(
    (s) => s.snapshot,
    (a, b) => a === b || sidebarSnapshotSignature(a) === sidebarSnapshotSignature(b)
  );
  const platformFilter = useStore((s) => s.platformFilter);
  const splitMode = useStore((s) => s.splitMode);
  const splitSlots = useStore((s) => s.splitSlots);
  const switchingKey = useStore((s) => s.switchingKey);
  const unread = useStore((s) => s.unread);
  const stageCleared = useStore((s) => s.stageCleared);
  const proxyLatency = useStore((s) => s.proxyLatency);
  const latencyTesting = useStore((s) => s.proxyLatencyTesting);
  const fpRunningUuids = useStore((s) => s.fpRunningUuids);
  const hiddenProviders = useStore((s) => s.hiddenProviders);
  const sideMode = useStore((s) => s.sideMode);
  // v39.7：Cue 账号头像选择器（点击侧栏 Cue 账号头像打开）。
  const [cueAvatarAcc, setCueAvatarAcc] = useState<AccountRecord | null>(null);
  const pickCueAvatar = useCallback((acc: AccountRecord) => setCueAvatarAcc(acc), []);
  // v39.7（第 12 项）：桌面「消息」视图——移出消息列表的隐藏会话（本地持久化）。
  const [hiddenConvs, setHiddenConvs] = useState<Record<string, number>>(() => loadDesktopHiddenConvs());
  const [convMenu, setConvMenu] = useState<ConvMenuState | null>(null);
  const convOpsDownRef = useRef(false);
  // v33.1：侧栏账号行代理延迟徽标 —— 低频（v33.2 起 5 分钟）+ 后端探测完成事件刷新，只拉轻量缓存快照。
  useProxyLatencyWatcher();
  // v33.2：运行中独立网页窗口（侧栏蓝条）—— 后端事件 + 3 秒低频兜底同步。
  useFpRunningWatcher();
  const [query, setQuery] = useState("");
  const [pins, setPins] = useState<Set<string>>(() => new Set(loadStringArray(PINNED_KEY)));
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set(loadStringArray(COLLAPSED_KEY)));
  const [batchMode, setBatchMode] = useState(false);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [batchBusy, setBatchBusy] = useState(false);
  const [ctxMenu, setCtxMenu] = useState<CtxMenuState | null>(null);
  const [quickAdd, setQuickAdd] = useState<{ x: number; y: number } | null>(null);
  const [quotaHover, setQuotaHover] = useState<QuotaHoverState | null>(null);
  const hoverTimer = useRef<number | undefined>(undefined);
  // v39.6.5：悬停显示额度卡的延迟定时器（260ms）——鼠标只是划过账号行时不立即弹卡/不卡顿。
  const hoverShowTimer = useRef<number | undefined>(undefined);
  const sidebarRef = useRef<HTMLElement | null>(null);
  // v36.2：iOS 移动端列表下拉 / 顶部按钮手动刷新（状态 + 代理延迟）。
  const listRef = useRef<HTMLDivElement | null>(null);
  const [iosRefreshing, setIosRefreshing] = useState(false);
  const [iosPull, setIosPull] = useState(0);
  const iosPullStartRef = useRef<number | null>(null);
  const iosPullDistRef = useRef(0);
  const isIosPlatform = snapshot?.platform === "ios";
  const refreshIosList = useCallback(async () => {
    if (iosRefreshing) return;
    setIosRefreshing(true);
    try {
      acceptSnapshot(await api.getManagerState());
      await retestProxyLatencies();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      window.setTimeout(() => setIosRefreshing(false), 260);
    }
  }, [iosRefreshing]);
  const onIosListTouchStart = useCallback((ev: React.TouchEvent<HTMLDivElement>) => {
    if (!isIosPlatform || ev.touches.length !== 1) return;
    const el = listRef.current;
    if (el && el.scrollTop > 0) return;
    iosPullStartRef.current = ev.touches[0].clientY;
    iosPullDistRef.current = 0;
  }, [isIosPlatform]);
  const onIosListTouchMove = useCallback((ev: React.TouchEvent<HTMLDivElement>) => {
    if (!isIosPlatform || iosPullStartRef.current === null || ev.touches.length !== 1) return;
    const el = listRef.current;
    if (el && el.scrollTop > 0) {
      iosPullStartRef.current = null;
      iosPullDistRef.current = 0;
      setIosPull(0);
      return;
    }
    const dy = ev.touches[0].clientY - iosPullStartRef.current;
    if (dy <= 0) {
      iosPullDistRef.current = 0;
      setIosPull(0);
      return;
    }
    // 阻尼：拉 2px 只走约 1px，最高 84px。
    const dist = Math.min(84, Math.round(dy * 0.5));
    iosPullDistRef.current = dist;
    setIosPull(dist);
  }, [isIosPlatform]);
  const onIosListTouchEnd = useCallback(() => {
    if (!isIosPlatform) return;
    const dist = iosPullDistRef.current;
    iosPullStartRef.current = null;
    iosPullDistRef.current = 0;
    setIosPull(0);
    if (dist >= 52) void refreshIosList();
  }, [isIosPlatform, refreshIosList]);
  // v35.2：卸载时清理额度悬停定时器，避免组件已卸载后回调 setState / 泄漏。
  useEffect(() => {
    return () => {
      if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
      hoverTimer.current = undefined;
      if (hoverShowTimer.current) window.clearTimeout(hoverShowTimer.current);
      hoverShowTimer.current = undefined;
    };
  }, []);
  // v32.3: drag account row → another row (same group = swap order via backend reorder_accounts)
  // or → split slot (SplitLayout accepts the drop).
  const [draggingKey, setDraggingKey] = useState("");
  const [dragOverKey, setDragOverKey] = useState("");

  // v32.3: 1-click globe button / context menu — open or focus the account's standalone native browser window
  // WITHOUT switching the right-side stage (so a current protocol chat stays where it is).
  const handleOpenWindow = useCallback((acc: AccountRecord) => {
    void api.ensureFpAccountRunning(acc.providerId, acc.uuid, true).catch((err) => notifyInlineError(err));
  }, []);

  // v33.0：悬停「协议聊天」图标 — 不管之前是不是网页模式，一键切成协议模式并在右侧舞台立即打开它的协议聊天。
  const handleOpenProtocol = useCallback((acc: AccountRecord) => {
    void (async () => {
      try {
        const platform = getState().snapshot?.platform;
        if (!usesNativeDirectStage(acc, platform)) {
          const snap = await api.setAccountLightweightChat(acc.providerId, acc.uuid, true);
          acceptSnapshot(snap);
        }
        await switchToAccount(acc.providerId, acc.uuid);
      } catch (err) {
        notifyInlineError(err);
      }
    })();
  }, []);

  const handleRowDragStart = useCallback((acc: AccountRecord, ev: React.DragEvent) => {
    const payload = { providerId: acc.providerId, uuid: acc.uuid };
    setActiveAccountDrag(payload);
    try {
      ev.dataTransfer.effectAllowed = "copyMove";
      ev.dataTransfer.setData(HELM_ACCOUNT_MIME, JSON.stringify(payload));
      ev.dataTransfer.setData("text/plain", `${acc.providerId}:${acc.uuid}`);
    } catch {
      // ignore
    }
    setDraggingKey(`${acc.providerId}:${acc.uuid}`);
    setDragOverKey("");
    setQuotaHover(null);
  }, []);

  const handleRowDragOver = useCallback(
    (acc: AccountRecord, ev: React.DragEvent) => {
      if (!accountDragActive(ev)) return;
      const drag = getActiveAccountDrag();
      const key = `${acc.providerId}:${acc.uuid}`;
      if (drag && (drag.uuid === acc.uuid || drag.providerId !== acc.providerId)) return;
      ev.preventDefault();
      ev.dataTransfer.dropEffect = "move";
      if (dragOverKey !== key) setDragOverKey(key);
    },
    [dragOverKey]
  );

  const handleRowDragLeave = useCallback((acc: AccountRecord) => {
    const key = `${acc.providerId}:${acc.uuid}`;
    setDragOverKey((cur) => (cur === key ? "" : cur));
  }, []);

  const handleRowDrop = useCallback(
    (target: AccountRecord, ev: React.DragEvent) => {
      const payload = readAccountDragPayload(ev);
      setDragOverKey("");
      if (!payload) return;
      ev.preventDefault();
      ev.stopPropagation();
      if (payload.providerId !== target.providerId || payload.uuid === target.uuid) return;
      // v38（H7）：从最新 store 读账号列表（不再依赖 snapshot 闭包），保持回调引用稳定，
      // 让 AccountRow 的自定义比较器在快照重建时仍能跳过重绘。
      const list = (getState().snapshot?.accounts ?? [])
        .filter((a) => a.providerId === target.providerId)
        .map((a) => a.uuid);
      const i = list.indexOf(payload.uuid);
      const j = list.indexOf(target.uuid);
      if (i < 0 || j < 0) return;
      const next = [...list];
      [next[i], next[j]] = [next[j], next[i]];
      void api.reorderAccounts(target.providerId, next).then(acceptSnapshot).catch(notifyInlineError);
    },
    []
  );

  const handleRowDragEnd = useCallback(() => {
    setActiveAccountDrag(null);
    setDraggingKey("");
    setDragOverKey("");
  }, []);

  const togglePin = useCallback((id: string) => {
    setPins((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      saveStringArray(PINNED_KEY, next);
      return next;
    });
  }, []);

  // v39.7（第 12 项）：桌面「消息」视图 —— 移出消息列表（隐藏会话，记录隐藏时时间戳）与取消隐藏。
  const hideConversation = useCallback((key: string, ts: number) => {
    setHiddenConvs((prev) => {
      const next = { ...prev, [key]: ts || Date.now() };
      saveDesktopHiddenConvs(next);
      return next;
    });
  }, []);
  const unhideConversation = useCallback((key: string) => {
    setHiddenConvs((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      saveDesktopHiddenConvs(next);
      return next;
    });
  }, []);
  // 隐藏后有新消息到达 → 自动重新出现（清除隐藏记录）。
  useEffect(() => {
    if (!snapshot) return;
    setHiddenConvs((prev) => {
      const keys = Object.keys(prev);
      if (keys.length === 0) return prev;
      let changed = false;
      const next = { ...prev };
      for (const k of keys) {
        const ts = convTsOf(snapshot, k);
        if (ts > prev[k]) {
          delete next[k];
          changed = true;
        }
      }
      if (!changed) return prev;
      saveDesktopHiddenConvs(next);
      return next;
    });
  }, [snapshot]);
  // 切换「消息 / 通讯录」：清搜索词、收右键菜单、退出批量。
  useEffect(() => {
    setQuery("");
    setConvMenu(null);
    setBatchMode(false);
    setChecked(new Set());
  }, [sideMode]);

  const toggleCollapsed = useCallback((key: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      saveStringArray(COLLAPSED_KEY, next);
      return next;
    });
  }, []);

  const toggleChecked = useCallback((id: string) => {
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  const exitBatch = useCallback(() => {
    setBatchMode(false);
    setChecked(new Set());
  }, []);

  const handleHoverQuota = useCallback(
    (acc: AccountRecord, el: HTMLElement | null) => {
      // v39.6.5：先清掉旧的显示 / 隐藏定时器（移出时两个都清，保持原有 120ms 平滑隐藏）。
      if (hoverShowTimer.current) {
        window.clearTimeout(hoverShowTimer.current);
        hoverShowTimer.current = undefined;
      }
      if (hoverTimer.current) {
        window.clearTimeout(hoverTimer.current);
        hoverTimer.current = undefined;
      }
      if (!el) {
        hoverTimer.current = window.setTimeout(() => {
          hoverTimer.current = undefined;
          setQuotaHover(null);
        }, 120);
        return;
      }
      // v39.6.5：悬停 260ms 后才测量行位置并弹出额度卡——鼠标只是划过每个账号行时不卡顿。
      hoverShowTimer.current = window.setTimeout(() => {
        hoverShowTimer.current = undefined;
        if (!el.isConnected) return;
        const sb = sidebarRef.current?.getBoundingClientRect();
        const r = el.getBoundingClientRect();
        const vw = window.innerWidth;
        const vh = window.innerHeight;
        const estH = 190;
        // v32.2：优先把额度卡贴在侧栏右侧（left = sidebar.right + 8），绝不直接盖住账号行；
        // 只有窗口太窄放不下，或右侧舞台正被 Windows 原生指纹窗口（贴靠的 chrome.exe）占据时
        // 才退回侧栏内、放在悬停行下方/上方（卡片本身 pointer-events:none，不拦鼠标点击）。
        const rightLeft = sb ? Math.round(sb.right + 8) : Math.round(r.right + 8);
        const rightWidth = 280;
        const minWidth = 220;
        const fitsRight = rightLeft + minWidth <= vw - 8;
        let nativeCoversRight = false;
        if (snapshot?.platform === "windows" && fitsRight) {
          const holes = document.querySelectorAll<HTMLElement>(".fp-single-hole, [data-fp-slot-hole]");
          holes.forEach((h) => {
            const hr = h.getBoundingClientRect();
            if (hr.width > 1 && hr.height > 1 && rightLeft < hr.right && rightLeft + rightWidth > hr.left) {
              nativeCoversRight = true;
            }
          });
        }
        if (fitsRight && !nativeCoversRight) {
          const width = Math.min(rightWidth, Math.max(minWidth, vw - rightLeft - 8));
          const top = Math.max(44, Math.min(vh - estH - 8, Math.round(r.top - 10)));
          setQuotaHover({ providerId: acc.providerId, uuid: acc.uuid, top, left: rightLeft, width });
          return;
        }
        const left = sb ? Math.round(sb.left + 8) : Math.max(8, Math.round(r.left));
        const width = sb ? Math.max(200, Math.round(sb.width - 16)) : 262;
        const row = el.closest<HTMLElement>(".sb-row");
        const rowRect = row ? row.getBoundingClientRect() : r;
        const below = Math.round(rowRect.bottom + 6);
        const above = Math.round(rowRect.top - estH - 6);
        const top =
          below + estH <= vh - 8 ? below : Math.max(44, Math.min(vh - estH - 8, above >= 44 ? above : below));
        setQuotaHover({ providerId: acc.providerId, uuid: acc.uuid, top, left, width });
      }, 260);
    },
    [snapshot?.platform]
  );

  const groupsView = Boolean(snapshot?.activeGroupId);
  // v33.2：右侧舞台当前显示的账号（单屏活跃账号 / 2、4 分屏格里的账号）。
  const stageKeys = useMemo(() => {
    const keys = new Set<string>();
    if (!snapshot || stageCleared) return keys;
    if (snapshot.platform === "windows" && splitMode > 1 && !groupsView) {
      for (const s of splitSlots) {
        const p = parseSplitSlotKey(s);
        if (p) keys.add(splitKeyOf(p));
      }
    } else if (snapshot.activeAccount && !groupsView) {
      keys.add(splitKeyOf(snapshot.activeAccount));
    }
    return keys;
  }, [snapshot, splitMode, splitSlots, groupsView, stageCleared]);

  const activeKey = snapshot?.activeAccount && !groupsView && !stageCleared ? splitKeyOf(snapshot.activeAccount) : "";

  const handleAccountClick = useCallback(
    (acc: AccountRecord) => {
      if (batchMode) {
        toggleChecked(`acc:${acc.providerId}:${acc.uuid}`);
        return;
      }
      // v35：iOS 抽屉式账号栏——点选账号后自动收起抽屉，全屏看对话。
      if (getState().snapshot?.platform === "ios") setSidebarCollapsed(true);
      void switchToAccount(acc.providerId, acc.uuid);
    },
    [batchMode, toggleChecked]
  );

  const handleGroupClick = useCallback((gid: string) => {
    clearUnread("group", "", gid);
    if (getState().snapshot?.platform === "ios") setSidebarCollapsed(true);
    selectGroup(gid);
  }, []);

  const handleRemove = useCallback((acc: AccountRecord) => {
    confirmAction(
      t("移除账号"),
      t("确定移除「{0}」吗？只会从 Alan 移除该账号，不会删除远端平台账号。", localizeAccountAlias(acc.alias)),
      t("移除"),
      true,
      () => {
        void api.removeAccount(acc.providerId, acc.uuid).then(acceptSnapshot).catch(notifyInlineError);
      }
    );
  }, []);

  const handleContextMenu = useCallback((ev: React.MouseEvent, acc: AccountRecord) => {
    ev.preventDefault();
    const sb = sidebarRef.current?.getBoundingClientRect();
    const minX = sb ? sb.left + 6 : 6;
    const maxX = sb ? Math.max(minX, sb.right - 206) : window.innerWidth - 206;
    const x = Math.max(minX, Math.min(ev.clientX, maxX));
    const y = Math.max(44, Math.min(ev.clientY, window.innerHeight - 340));
    setCtxMenu({ x, y, acc });
  }, []);

  const q = query.trim().toLowerCase();
  // v35.1：被「管理账号与平台」隐藏的平台在左栏列表不显示（账号与数据保留，可随时恢复显示）。
  const enabledProviders = useMemo(
    () => (snapshot?.providers ?? []).filter((p) => p.enabled && !hiddenProviders[p.id]),
    [snapshot, hiddenProviders]
  );
  const providerMap = useMemo(() => new Map((snapshot?.providers ?? []).map((p) => [p.id, p])), [snapshot]);

  // v38（H7）：一次性算好「账号 → 直聊记录」与「ownerKey → 最新消息时间戳」映射，
  // renderAccountRow 里不再对每个账号重复 find 直聊 / 遍历全部消息（原 O(账号×对话×消息)）。
  const directChatByKey = useMemo(() => {
    const map = new Map<string, CueDirectChatRecord>();
    for (const c of snapshot?.cueDirectChats ?? []) {
      const key = `${c.providerId ?? "cue"}:${c.accountUuid}`;
      if (!map.has(key)) map.set(key, c);
    }
    return map;
  }, [snapshot?.cueDirectChats]);

  const latestTsByOwner = useMemo(() => {
    const map = new Map<string, number>();
    for (const [key, c] of directChatByKey) {
      map.set(key, latestMessageTimestamp(c.messages) || 0);
    }
    for (const g of snapshot?.groupChats ?? []) {
      map.set(`group:${g.id}`, latestMessageTimestamp(g.messages) || 0);
    }
    return map;
  }, [directChatByKey, snapshot?.groupChats]);

  // Build visible account sections
  const sections = useMemo(() => {
    if (!snapshot) return [] as Array<{ provider: ProviderInfo; accounts: AccountRecord[] }>;
    const out: Array<{ provider: ProviderInfo; accounts: AccountRecord[] }> = [];
    for (const p of enabledProviders) {
      if (platformFilter !== "all" && platformFilter !== "group" && platformFilter !== p.id) continue;
      if (platformFilter === "group") continue;
      let accs = snapshot.accounts.filter((a) => a.providerId === p.id);
      if (q) {
        accs = accs.filter(
          (a) =>
            a.alias.toLowerCase().includes(q) ||
            p.name.toLowerCase().includes(q) ||
            p.shortName.toLowerCase().includes(q) ||
            (a.proxyUrl ?? "").toLowerCase().includes(q)
        );
      }
      if (accs.length === 0) continue;
      out.push({ provider: p, accounts: accs });
    }
    return out;
  }, [snapshot, enabledProviders, platformFilter, q]);

  const visibleGroups = useMemo(() => {
    if (!snapshot) return [] as GroupChatRecord[];
    let gs = snapshot.groupChats;
    if (platformFilter !== "all" && platformFilter !== "group") return [];
    if (q) gs = gs.filter((g) => g.name.toLowerCase().includes(q));
    return gs
      .slice()
      .sort(
        (a, b) =>
          (latestTsByOwner.get(`group:${b.id}`) ?? 0) - (latestTsByOwner.get(`group:${a.id}`) ?? 0)
      );
  }, [snapshot, platformFilter, q, latestTsByOwner]);

  const visibleAccounts = useMemo(() => sections.flatMap((s) => s.accounts), [sections]);
  const checkedAccountKeys = useMemo(() => Array.from(checked).filter((k) => k.startsWith("acc:")).map((k) => k.slice(4)), [checked]);

  // v39.7（第 12 项）：桌面「消息」视图的最近会话（cueDirectChats + groupChats，按最新消息倒序、置顶优先，微灰底）。
  const sideConversations = useMemo<SideConversation[]>(() => {
    if (!snapshot) return [];
    const out: SideConversation[] = [];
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
        preview: convPreviewText(msgs, false),
        acc,
        provider: providerMap.get(acc.providerId),
      });
    }
    for (const g of snapshot.groupChats) {
      const msgs = g.messages ?? [];
      if (msgs.length === 0) continue;
      const ts = latestMessageTimestamp(msgs) || g.createdAtMs || 0;
      out.push({ key: `group:${g.id}`, kind: "group", ts, preview: convPreviewText(msgs, true), group: g });
    }
    return out;
  }, [snapshot, providerMap]);

  const visibleConversations = useMemo<SideConversation[]>(() => {
    const list = sideConversations.filter((c) => {
      const hiddenAt = hiddenConvs[c.key];
      return hiddenAt === undefined || c.ts > hiddenAt;
    });
    const filtered = q
      ? list.filter((c) => {
          const name = c.kind === "group" && c.group ? c.group.name : c.acc ? localizeAccountAlias(c.acc.alias) : "";
          const raw = c.acc ? c.acc.alias : "";
          const prov = c.provider ? `${c.provider.name} ${c.provider.shortName}` : "";
          return `${name} ${raw} ${prov} ${c.preview}`.toLowerCase().includes(q);
        })
      : list;
    return filtered.sort((a, b) => {
      const pa = pins.has(a.key) ? 1 : 0;
      const pb = pins.has(b.key) ? 1 : 0;
      if (pa !== pb) return pb - pa;
      return b.ts - a.ts;
    });
  }, [sideConversations, hiddenConvs, q, pins]);

  if (!snapshot) return <aside className="sidebar" ref={sidebarRef} />;

  const renderAccountRow = (acc: AccountRecord, provider: ProviderInfo) => {
    const id = `acc:${acc.providerId}:${acc.uuid}`;
    const dc = directChatByKey.get(`${acc.providerId}:${acc.uuid}`);
    const lastDirect = dc?.messages[dc.messages.length - 1];
    const presence = resolveAccountPresence(snapshot, acc);
    const quotaState = resolveQuotaState(acc);
    const quota = buildSidebarQuotaSummary(acc, presence, quotaState);
    const pageErr = (snapshot.accountErrors ?? []).find((e) => e.providerId === acc.providerId && e.uuid === acc.uuid)?.message;
    let preview = "";
    let previewWarn = false;
    if (presence.state === "offline") {
      preview = pageErr ? tBackend(pageErr) : t("登录态失效，请重登");
      previewWarn = true;
    } else if (lastDirect) {
      preview = lastDirect.content.trim().replace(/\s+/g, " ").slice(0, 80) || (lastDirect.media?.length ? t("[附件]") : "");
      if (lastDirect.role === "user") preview = `${t("我")}: ${preview}`;
    }
    const latestTs = latestTsByOwner.get(`${acc.providerId}:${acc.uuid}`) ?? 0;
    const key = splitKeyOf(acc);
    const switching = Boolean(switchingKey && switchingKey.providerId === acc.providerId && switchingKey.uuid === acc.uuid);
    const canOpenWindow = snapshot.platform === "windows" && providerHasWebWindow(acc.providerId);
    const canOpenProtocol = accountSupportsProtocol(acc, snapshot.platform);
    const modeKind: "proto" | "web" = usesNativeDirectStage(acc, snapshot.platform) ? "proto" : "web";
    const stageSelected = stageKeys.has(key);
    const webRunning = Boolean(fpRunningUuids[acc.uuid]);
    // v33.2 左侧竖条：协议账号在右侧舞台/分屏打开 → 绿条；网页账号只有独立 Moltskin 浏览器窗口正在运行 → 蓝条；
    // 网页窗口未开/已休眠时哪怕舞台正停在它的状态卡上也不亮条，只给浅灰选中底色。
    const litKind: "proto" | "web" | "" = modeKind === "proto" ? (stageSelected ? "proto" : "") : webRunning ? "web" : "";
    return (
      <AccountRow
        key={`${acc.providerId}:${acc.uuid}`}
        acc={acc}
        provider={provider}
        active={activeKey === key}
        litKind={litKind}
        stageSelected={stageSelected}
        presence={presence}
        quota={quota}
        preview={preview}
        previewWarn={previewWarn}
        timeText={latestTs ? formatShortTime(latestTs) : ""}
        pinned={pins.has(id)}
        unread={unread[`acc:${acc.providerId}:${acc.uuid}`] ?? 0}
        batchMode={batchMode}
        checked={checked.has(id)}
        switching={switching}
        dragging={draggingKey === key}
        dragOver={dragOverKey === key}
        canOpenWindow={canOpenWindow}
        canOpenProtocol={canOpenProtocol}
        modeKind={modeKind}
        latency={proxyLatency[`${acc.providerId}:${acc.uuid}`]}
        onClick={handleAccountClick}
        onContextMenu={handleContextMenu}
        onToggleCheck={toggleChecked}
        onTogglePin={togglePin}
        onRemove={handleRemove}
        onPickAvatar={pickCueAvatar}
        onHoverQuota={handleHoverQuota}
        onOpenWindow={handleOpenWindow}
        onOpenProtocol={handleOpenProtocol}
        onDragStart={handleRowDragStart}
        onDragOver={handleRowDragOver}
        onDragLeave={handleRowDragLeave}
        onDrop={handleRowDrop}
        onDragEnd={handleRowDragEnd}
      />
    );
  };

  const renderGroupRow = (g: GroupChatRecord) => {
    const last = g.messages[g.messages.length - 1];
    const preview = last
      ? last.content.trim()
        ? `${last.senderName || (last.role === "user" ? t("我") : "AI")}: ${last.content.trim().replace(/\s+/g, " ").slice(0, 70)}`
        : last.media && last.media.length > 0
          ? t("{0}: [附件 {1}]", last.senderName || "AI", last.media.length)
          : t("{0} 位成员协同", g.members.length)
      : t("{0} 个 AI 成员 · 点击进入协同", g.members.length);
    const ts = (latestTsByOwner.get(`group:${g.id}`) ?? 0) || g.createdAtMs;
    return (
      <GroupRow
        key={g.id}
        avatarCells={groupAvatarCells(snapshot, g)}
        group={g}
        active={snapshot.activeGroupId === g.id}
        preview={preview}
        timeText={ts ? formatShortTime(ts) : ""}
        pinned={pins.has(`group:${g.id}`)}
        unread={unread[`group:${g.id}`] ?? 0}
        onClick={handleGroupClick}
        onTogglePin={togglePin}
      />
    );
  };

  // v39.7（第 12 项）：桌面「消息」视图的单行会话（单聊 / 群聊混排，最新在上、置顶优先；可拖拽单聊到分屏槽位）。
  const renderConversationRow = (c: SideConversation) => {
    const pinned = pins.has(c.key);
    const unreadCount = unread[c.key] ?? 0;
    const isGroup = c.kind === "group" && Boolean(c.group);
    const active = isGroup && c.group ? snapshot.activeGroupId === c.group.id : c.acc ? activeKey === splitKeyOf(c.acc) : false;
    const displayName = isGroup && c.group ? c.group.name : c.acc ? localizeAccountAlias(c.acc.alias) : "";
    const dragKey = c.acc ? `${c.acc.providerId}:${c.acc.uuid}` : "";
    const dragging = Boolean(dragKey) && draggingKey === dragKey;
    const dragOver = Boolean(dragKey) && dragOverKey === dragKey;
    const accTarget = c.acc;
    const openConv = () => {
      unhideConversation(c.key);
      if (isGroup && c.group) handleGroupClick(c.group.id);
      else if (accTarget) void switchToAccount(accTarget.providerId, accTarget.uuid);
    };
    return (
      <div
        key={c.key}
        className={`sb-row sb-conv-row ${pinned ? "pinned" : ""} ${active ? "active open" : ""} ${dragging ? "dragging" : ""} ${dragOver ? "drag-over" : ""}`.trim()}
        data-conv-key={c.key}
        data-conv-kind={c.kind}
        role="button"
        tabIndex={0}
        draggable={Boolean(accTarget)}
        onMouseDown={(ev) => {
          convOpsDownRef.current = Boolean((ev.target as HTMLElement).closest(".sb-row-ops"));
        }}
        onDragStart={(ev) => {
          if (!accTarget) return;
          if (convOpsDownRef.current) {
            ev.preventDefault();
            return;
          }
          handleRowDragStart(accTarget, ev);
        }}
        onDragOver={(ev) => {
          if (accTarget) handleRowDragOver(accTarget, ev);
        }}
        onDragLeave={() => {
          if (accTarget) handleRowDragLeave(accTarget);
        }}
        onDrop={(ev) => {
          if (accTarget) handleRowDrop(accTarget, ev);
        }}
        onDragEnd={() => {
          if (accTarget) handleRowDragEnd();
        }}
        onClick={openConv}
        onContextMenu={(ev) => {
          ev.preventDefault();
          const sb = sidebarRef.current?.getBoundingClientRect();
          const minX = sb ? sb.left + 6 : 6;
          const maxX = sb ? Math.max(minX, sb.right - 206) : window.innerWidth - 206;
          const x = Math.max(minX, Math.min(ev.clientX, maxX));
          const y = Math.max(44, Math.min(ev.clientY, window.innerHeight - 220));
          setConvMenu({ x, y, key: c.key });
        }}
        onKeyDown={(ev) => {
          if (ev.key === "Enter") openConv();
        }}
      >
        {isGroup && c.group ? (
          <GroupAvatarCells cells={groupAvatarCells(snapshot, c.group)} />
        ) : accTarget ? (
          <AccountAvatar
            acc={accTarget}
            provider={c.provider}
            size={38}
            onAvatarClick={accTarget.providerId === "cue" ? () => pickCueAvatar(accTarget) : undefined}
          />
        ) : null}
        <div className="sb-row-main">
          <div className="sb-row-top">
            <span className="sb-name">{displayName}</span>
            <span className="sb-row-meta">
              <span className="sb-time">{formatConvListTime(c.ts)}</span>
            </span>
          </div>
          <div className="sb-preview">
            <span className="sb-preview-text">{c.preview}</span>
            {unreadCount > 0 ? <span className="sb-unread">{unreadCount > 99 ? "99+" : unreadCount}</span> : null}
          </div>
        </div>
        <span className="sb-row-ops" onClick={(ev) => ev.stopPropagation()}>
          <button
            type="button"
            className={`sb-op ${pinned ? "active" : ""}`}
            title={pinned ? t("取消置顶") : t("置顶")}
            onClick={() => togglePin(c.key)}
          >
            <Icon name="pin" size={13} />
          </button>
          <button
            type="button"
            className="sb-op danger"
            title={t("移出消息列表")}
            aria-label={t("移出消息列表")}
            onClick={() => hideConversation(c.key, c.ts)}
          >
            <Icon name="close" size={12} strokeWidth={2.4} />
          </button>
        </span>
      </div>
    );
  };

  const pinnedAccounts = visibleAccounts.filter((a) => pins.has(`acc:${a.providerId}:${a.uuid}`));
  const pinnedGroups = visibleGroups.filter((g) => pins.has(`group:${g.id}`));
  const hasPinned = platformFilter === "all" && !q && (pinnedAccounts.length > 0 || pinnedGroups.length > 0);
  const groupsCollapsed = collapsed.has("groups:all");

  const runBatch = async (label: string, fn: (accs: AccountRecord[]) => Promise<void>) => {
    if (batchBusy) return;
    const accs = visibleAccounts.filter((a) => checked.has(`acc:${a.providerId}:${a.uuid}`));
    if (accs.length === 0) return;
    setBatchBusy(true);
    try {
      await fn(accs);
      exitBatch();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBatchBusy(false);
    }
    void label;
  };

  const hoverAcc = quotaHover ? snapshot.accounts.find((a) => a.providerId === quotaHover.providerId && a.uuid === quotaHover.uuid) : undefined;
  const hoverProv = hoverAcc ? providerMap.get(hoverAcc.providerId) : undefined;

  return (
    <aside className="sidebar" ref={sidebarRef}>
      <div className="sb-header">
        <div className="sb-search">
          <Icon name="search" size={14} />
          <input
            type="text"
            value={query}
            placeholder={t("搜索会话、AI 或群聊…")}
            onChange={(ev) => setQuery(ev.target.value)}
            autoComplete="off"
          />
          {query ? (
            <button type="button" className="sb-search-clear" onClick={() => setQuery("")} title={t("清除搜索")}>
              <Icon name="close" size={11} strokeWidth={2.4} />
            </button>
          ) : null}
        </div>
        <button
          type="button"
          className={`sb-tool-btn sb-batch-btn ${batchMode ? "active" : ""}`}
          title={batchMode ? t("退出批量") : t("批量管理")}
          style={sideMode === "contacts" ? undefined : { display: "none" }}
          onClick={() => (batchMode ? exitBatch() : setBatchMode(true))}
        >
          <Icon name="check" size={15} strokeWidth={2.2} />
        </button>
        <button
          type="button"
          className={`sb-tool-btn sb-speed-btn ${latencyTesting ? "testing active" : ""}`}
          title={t("立即检测全部账号代理延迟")}
          aria-label={t("立即检测全部账号代理延迟")}
          aria-busy={latencyTesting}
          style={sideMode === "contacts" ? undefined : { display: "none" }}
          onClick={() => void retestProxyLatencies()}
        >
          <Icon name="refresh" size={15} strokeWidth={2.1} />
        </button>
        {isIosPlatform ? (
          <button
            type="button"
            className={`sb-tool-btn sb-ios-refresh-btn ${iosRefreshing ? "testing active" : ""}`}
            title={t("刷新状态与代理延迟")}
            aria-label={t("刷新状态与代理延迟")}
            aria-busy={iosRefreshing}
            onClick={() => void refreshIosList()}
          >
            <Icon name="refresh" size={15} strokeWidth={2.1} />
          </button>
        ) : null}
        <button
          type="button"
          className={`sb-tool-btn ${quickAdd ? "active" : ""}`}
          title={t("快速新建")}
          onClick={(ev) => {
            const r = (ev.currentTarget as HTMLElement).getBoundingClientRect();
            const sb = sidebarRef.current?.getBoundingClientRect();
            const x = sb ? Math.max(sb.left + 6, sb.right - 206) : r.right - 206;
            setQuickAdd({ x, y: r.bottom + 6 });
          }}
        >
          <Icon name="plus" size={17} strokeWidth={2.1} />
        </button>
      </div>

      <div
        className="sb-list"
        ref={listRef}
        onTouchStart={onIosListTouchStart}
        onTouchMove={onIosListTouchMove}
        onTouchEnd={onIosListTouchEnd}
        onTouchCancel={onIosListTouchEnd}
      >
        {sideMode === "messages" ? (
          <>
            {sideConversations.length === 0 || visibleConversations.length === 0 ? (
              q && sideConversations.length > 0 ? (
                <div className="sb-empty">
                  <div>{t("未找到匹配的会话")}</div>
                </div>
              ) : (
                <div className="sb-empty sb-conv-empty">
                  <div>{t("暂无聊天会话")}</div>
                  <div className="sb-conv-empty-sub">{t("还没有任何聊天记录，去「通讯录」看看账号或群聊。")}</div>
                  <button type="button" className="btn primary sb-go-contacts" onClick={() => setSideMode("contacts")}>
                    {t("前往通讯录")}
                  </button>
                </div>
              )
            ) : (
              <div className="sb-conv-list">{visibleConversations.map(renderConversationRow)}</div>
            )}
          </>
        ) : (
          <>
        {isIosPlatform && (iosPull > 0 || iosRefreshing) ? (
          <div
            className="ios-pull-indicator"
            style={{ height: iosRefreshing ? 34 : iosPull }}
            aria-live="polite"
          >
            {iosRefreshing
              ? t("刷新中…")
              : iosPull >= 52
                ? t("松开刷新")
                : t("下拉刷新")}
          </div>
        ) : null}
        {hasPinned ? (
          <div className="sb-section">
            <button type="button" className="sb-section-head" onClick={() => toggleCollapsed("__pinned__")}>
              <Icon name={collapsed.has("__pinned__") ? "chevron-right" : "chevron-down"} size={11} strokeWidth={2.4} />
              <span className="sb-section-title">{t("置顶")}</span>
              <span className="sb-section-count">{pinnedAccounts.length + pinnedGroups.length}</span>
            </button>
            {!collapsed.has("__pinned__") ? (
              <div className="sb-section-rows">
                {pinnedGroups.map(renderGroupRow)}
                {pinnedAccounts.map((a) => {
                  const p = providerMap.get(a.providerId);
                  return p ? renderAccountRow(a, p) : null;
                })}
              </div>
            ) : null}
          </div>
        ) : null}

        {visibleGroups.length > 0 ? (
          <div className="sb-section">
            {platformFilter === "all" && !q ? (
              <button type="button" className="sb-section-head" onClick={() => toggleCollapsed("groups:all")}>
                <Icon name={groupsCollapsed ? "chevron-right" : "chevron-down"} size={11} strokeWidth={2.4} />
                <span className="sb-section-title">{t("群聊")}</span>
                <span className="sb-section-count">{visibleGroups.length}</span>
              </button>
            ) : null}
            {!groupsCollapsed || q || platformFilter !== "all" ? (
              <div className="sb-section-rows">{visibleGroups.map(renderGroupRow)}</div>
            ) : null}
          </div>
        ) : null}

        {sections.map(({ provider, accounts }) => {
          const ckey = `provider:${provider.id}`;
          const isCollapsed = !q && collapsed.has(ckey);
          return (
            <div className="sb-section" key={provider.id}>
              <button type="button" className="sb-section-head" onClick={() => toggleCollapsed(ckey)}>
                <Icon name={isCollapsed ? "chevron-right" : "chevron-down"} size={11} strokeWidth={2.4} />
                <span className="sb-section-title">{provider.shortName}</span>
                <span className="sb-section-count">{accounts.length}</span>
              </button>
              {!isCollapsed ? <div className="sb-section-rows">{accounts.map((a) => renderAccountRow(a, provider))}</div> : null}
            </div>
          );
        })}

        {sections.length === 0 && visibleGroups.length === 0 ? (
          <div className="sb-empty">
            <div>{q ? t("未找到匹配的会话") : t("暂无账号或群聊")}</div>
            {!q && platformFilter !== "all" && platformFilter !== "group" ? (
              <button
                type="button"
                className="btn primary"
                onClick={() => void setModal({ kind: "account", mode: "add", providerId: platformFilter })}
              >
                {t("新增账号")}
              </button>
            ) : null}
          </div>
        ) : null}
          </>
        )}
      </div>

      {batchMode && sideMode === "contacts" ? (
        <div className="sb-batch-bar">
          <div className="sb-batch-top">
            <span className="sb-batch-count">{t("已选 {0} 个", checkedAccountKeys.length)}</span>
            <div className="sb-batch-links">
              <button
                type="button"
                className="link-btn"
                onClick={() => setChecked(new Set(visibleAccounts.map((a) => `acc:${a.providerId}:${a.uuid}`)))}
              >
                {t("全选")}
              </button>
              {/* v35.2：点「取消」要同时清空勾选并退出 batchMode 收起底栏（原只 setChecked 清空，底栏关不掉） */}
              <button type="button" className="link-btn" onClick={() => exitBatch()}>
                {t("取消")}
              </button>
            </div>
          </div>
          <div className="sb-batch-actions">
            <button
              type="button"
              className="btn sm"
              disabled={batchBusy || checkedAccountKeys.length === 0}
              onClick={() =>
                void runBatch("proto", async (accs) => {
                  for (const a of accs) {
                    if (supportsLightweightMode(a, snapshot.platform) && !usesNativeDirectStage(a, snapshot.platform)) {
                      const snap = await api.setAccountLightweightChat(a.providerId, a.uuid, true);
                      acceptSnapshot(snap);
                    }
                  }
                })
              }
            >
              {t("批量转协议")}
            </button>
            <button
              type="button"
              className="btn sm"
              disabled={batchBusy || checkedAccountKeys.length === 0}
              onClick={() =>
                void runBatch("sleep", async (accs) => {
                  for (const a of accs) {
                    if (!usesNativeDirectStage(a, snapshot.platform)) {
                      await api.sleepFpAccount(a.uuid).catch(() => {});
                    }
                  }
                })
              }
            >
              {t("批量休眠")}
            </button>
            <button
              type="button"
              className="btn sm danger"
              disabled={batchBusy || checkedAccountKeys.length === 0}
              onClick={() => {
                const accs = visibleAccounts.filter((a) => checked.has(`acc:${a.providerId}:${a.uuid}`));
                if (accs.length === 0) return;
                confirmAction(
                  t("批量移除账号"),
                  t("确定移除选中的 {0} 个账号吗？只会从 Alan 移除，不会删除远端平台账号，且无法撤销。", accs.length),
                  t("移除 {0} 个账号", accs.length),
                  true,
                  () => {
                    void (async () => {
                      setBatchBusy(true);
                      try {
                        for (const a of accs) {
                          const snap = await api.removeAccount(a.providerId, a.uuid);
                          acceptSnapshot(snap);
                        }
                        exitBatch();
                      } catch (err) {
                        notifyInlineError(err);
                      } finally {
                        setBatchBusy(false);
                      }
                    })();
                  }
                );
              }}
            >
              {t("批量删除")}
            </button>
          </div>
        </div>
      ) : null}

      {ctxMenu ? <AccountContextMenu ctx={ctxMenu} snapshot={snapshot} onOpenWindow={handleOpenWindow} onClose={() => setCtxMenu(null)} /> : null}
      {cueAvatarAcc ? <CueAgentAvatarModal acc={cueAvatarAcc} onClose={() => setCueAvatarAcc(null)} /> : null}
      {convMenu ? (
        <ConvContextMenu
          ctx={convMenu}
          pinned={pins.has(convMenu.key)}
          onTogglePin={togglePin}
          onHide={() => {
            const target = sideConversations.find((c) => c.key === convMenu.key);
            if (target) hideConversation(target.key, target.ts);
            else hideConversation(convMenu.key, Date.now());
          }}
          onClose={() => setConvMenu(null)}
        />
      ) : null}
      {quickAdd ? <QuickAddMenu snapshot={snapshot} hiddenProviders={hiddenProviders} onClose={() => setQuickAdd(null)} /> : null}
      {hoverAcc ? (
        <div
          className="quota-hover-card"
          style={{ top: quotaHover!.top, left: quotaHover!.left, width: quotaHover!.width }}
          onMouseEnter={() => {
            if (hoverShowTimer.current) window.clearTimeout(hoverShowTimer.current);
            if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
          }}
          onMouseLeave={() => {
            hoverTimer.current = window.setTimeout(() => {
              hoverTimer.current = undefined;
              setQuotaHover(null);
            }, 120);
          }}
        >
          <div className="quota-hover-head">
            <span className="quota-hover-name">{localizeAccountAlias(hoverAcc.alias)}</span>
            <span className="quota-hover-sub">{hoverProv?.shortName ?? hoverAcc.providerId}</span>
            <PresenceDot state={resolveAccountPresence(snapshot, hoverAcc).state} />
          </div>
          {hoverAcc.quotaDetail ? (
            <QuotaCard
              detail={hoverAcc.quotaDetail}
              status={resolveQuotaState(hoverAcc).status}
              extraDepleted={resolveQuotaState(hoverAcc).extraDepleted}
            />
          ) : (
            <div className="quota-hover-fallback">{tBackend(hoverAcc.quotaText ?? "")}</div>
          )}
        </div>
      ) : null}
    </aside>
  );
}
