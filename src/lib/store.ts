import { useEffect, useRef, useSyncExternalStore } from "react";
import type {
  AccountKey,
  AccountRecord,
  AiReplyNotificationPayload,
  GroupChatMessage,
  GroupChatRecord,
  ManagerSnapshot,
  NotificationClickTarget,
  AccountProxyHealthResult,
  AccountProxyLatency,
} from "../types";
import * as api from "./ipc";
import { applyTheme, loadSavedTheme, type ThemeMode } from "./theme";
import { isCustomProviderId } from "./quota";
import { loadCueAgentAvatarPrefs } from "./cue";
import { onEvent } from "./ipc";
import { notifyLocalReply } from "./localNotify";
import { tBackend } from "../i18n";
import { useActivePoll } from "./activePoll";

export type PlatformFilter = string;

/** v39.7：iOS 微信风全屏四 Tab（消息 · 通讯录 · 同步 · 设置）。 */
export type IosTab = "messages" | "contacts" | "sync" | "settings";

/** v39.7：桌面端最左侧竖图标栅当前停留的页面（消息 / 通讯录）。 */
export type DesktopSideMode = "messages" | "contacts";

export type SettingsSection = "general" | "appearance" | "sync" | "kernel" | "mobileKernel" | "proxy" | "optimize" | "mediaCache";

export type ModalState =
  | { kind: "none" }
  | { kind: "account"; mode: "add" | "rename"; providerId: string; account?: AccountRecord }
  | { kind: "group"; group?: GroupChatRecord }
  | { kind: "settings"; section: SettingsSection }
  | { kind: "auth"; providerId: string; uuid: string }
  | { kind: "manage" }
  | { kind: "customProvider" };

/**
 * v35.5：全局确认框状态——独立于 state.modal 的高层级叠加槽位。
 * 以前 confirmAction 直接覆盖 state.modal（kind:"confirm"），在「设置」「管理账号与平台」等弹窗里
 * 触发确认会把底下的弹窗顶掉销毁；现在确认框 / 结果提示只叠加在最上层，绝不覆盖或关闭当前弹窗。
 */
export interface ConfirmState {
  title: string;
  message: string;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: () => void;
}

export interface AppState {
  snapshot: ManagerSnapshot | null;
  bootError: string | null;
  platformFilter: PlatformFilter;
  modal: ModalState;
  /** v35.5：独立于 modal 的全局确认框（叠加在设置/管理弹窗之上，不破坏底下的 modal）。 */
  confirm: ConfirmState | null;
  splitMode: 1 | 2 | 4;
  splitSlots: string[];
  splitActiveSlot: number;
  splitSelectedSlots: number[];
  splitPickerSlot: number;
  splitDetailSlot: number;
  /** v33.0: 分屏格头拖动换位时当前悬停的目标格索引（-1 = 无）。 */
  splitSwapHover: number;
  /** v33.0: 单屏顶栏 × —— 右侧舞台清空为「图标 + Helm」空白画布（不动后台账号与浏览器窗口）。 */
  stageCleared: boolean;
  detailDrawerOpen: boolean;
  sidebarSearch: string;
  /** v39.7：桌面端竖图标栅当前停留的「消息」还是「通讯录」（持久化到 localStorage）。 */
  sideMode: DesktopSideMode;
  theme: ThemeMode;
  cueAvatarPrefs: Record<string, string>;
  proxyHealth: Record<string, AccountProxyHealthResult>;
  /** v33.1: 侧栏账号行代理延迟徒章（key = `${providerId}:${uuid}`，后端按唯一节点去重低频探测）。 */
  proxyLatency: Record<string, AccountProxyLatency>;
  /** v33.2: 侧栏「立即测速」进行中（仍有节点处于 pending 探测）。 */
  proxyLatencyTesting: boolean;
  /** v33.2: 当前正在运行的独立 Moltskin 浏览器窗口账号 UUID 集合（侧栏左侧蓝条 / 网页窗口运行态）。 */
  fpRunningUuids: Record<string, true>;
  /** v33.2: 左侧账号栏宽度（px，120–420，持久化到 localStorage）与一键折叠状态。 */
  sidebarWidth: number;
  sidebarCollapsed: boolean;
  /** v33.2: 用户是否手动拖过宽度（true 时不再用窄窗口默认宽度覆盖）。 */
  sidebarWidthCustom: boolean;
  unread: Record<string, number>;
  authNotice: string | null;
  switchingKey: AccountKey | null;
  /** v35.3：刚点选 / 刚新建的右侧舞台账号（后端快照尚未确认前也保证舞台立即切到它，不留空舞台）。 */
  stageFocus: AccountKey | null;
  showDock: boolean;
  /** v35.1：「管理账号与平台」里被隐藏的内置平台（持久化到 localStorage；只影响左栏列表与 + 号新增菜单，账号数据不动）。 */
  hiddenProviders: Record<string, true>;
  /** v37：iOS 端当前主 Tab（App 打开默认「消息」）。 */
  iosTab: IosTab;
  /** v37：iOS 端是否处于全屏聊天页（false = 主 Tab 列表 / 同步 / 设置；true = 进入某个单聊或群聊）。 */
  iosChatOpen: boolean;
  /** v38（H7）：流式回复的文本覆盖（key = `${ownerKey}#${msgId}` → 累计正文）。
   *  60fps 的流式事件只更新这一独立槽位，不再重建整份 snapshot、不连累 Sidebar / TitleBar / Dock 重绘。 */
  streamText: Record<string, string>;
  /** v39.7.5：界面语言切换计数——英文词典按需加载完成后自增，触发整树刷新（t() 仍同步）。 */
  langEpoch: number;
}

const FP_SPLIT_LAYOUT_KEY = "maam_fp_split_layout_v1";
const UNREAD_STORAGE_KEY = "maam_unread_counts_v2";

function loadSplitLayout(): { mode: 1 | 2 | 4; slots: string[]; active: number } {
  try {
    const raw = localStorage.getItem(FP_SPLIT_LAYOUT_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as { mode?: number; slots?: unknown; active?: number };
      const mode: 1 | 2 | 4 = parsed.mode === 2 ? 2 : parsed.mode === 4 ? 4 : 1;
      const slotsRaw = Array.isArray(parsed.slots) ? parsed.slots.filter((x): x is string => typeof x === "string") : [];
      const slots = Array.from({ length: mode }, (_, i) => slotsRaw[i] || "");
      const active = typeof parsed.active === "number" && parsed.active >= 0 && parsed.active < mode ? parsed.active : 0;
      return { mode, slots, active };
    }
  } catch {
    // ignore
  }
  return { mode: 1, slots: [""], active: 0 };
}

function loadUnread(): Record<string, number> {
  try {
    const raw = localStorage.getItem(UNREAD_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        const out: Record<string, number> = {};
        for (const [k, v] of Object.entries(parsed)) {
          if (typeof v === "number" && v > 0) out[k] = Math.floor(v);
        }
        return out;
      }
    }
  } catch {
    // ignore
  }
  return {};
}

function saveUnread(unread: Record<string, number>): void {
  try {
    localStorage.setItem(UNREAD_STORAGE_KEY, JSON.stringify(unread));
  } catch {
    // ignore
  }
}

// ---------- v33.2: sidebar width / collapse persistence ----------
export const SIDEBAR_MIN_WIDTH = 120;
export const SIDEBAR_MAX_WIDTH = 420;
export const SIDEBAR_DEFAULT_WIDTH = 278;
const SIDEBAR_WIDTH_KEY = "commandroom.sidebarWidth.v1";
const SIDEBAR_COLLAPSED_KEY = "commandroom.sidebarCollapsed.v1";
const DESKTOP_SIDE_MODE_KEY = "maam.desktop.sideMode.v1";

function loadDesktopSideMode(): DesktopSideMode {
  try {
    return localStorage.getItem(DESKTOP_SIDE_MODE_KEY) === "contacts" ? "contacts" : "messages";
  } catch {
    return "messages";
  }
}

/** v39.7：切换桌面左侧栅「消息 / 通讯录」并记住选择。 */
export function setSideMode(mode: DesktopSideMode): void {
  try {
    localStorage.setItem(DESKTOP_SIDE_MODE_KEY, mode);
  } catch {
    // ignore
  }
  if (state.sideMode !== mode) setState({ sideMode: mode });
}

const initialSplit = loadSplitLayout();
const initialSidebar = loadSidebarWidth();

function loadShowDock(): boolean {
  try {
    return localStorage.getItem("commandroom.showDock.v1") !== "0";
  } catch {
    return true;
  }
}

// ---------- v35.1: hidden providers (管理账号与平台 → 隐藏/恢复内置平台) ----------
const HIDDEN_PROVIDERS_KEY = "commandroom.hiddenProviders.v1";

function loadHiddenProviders(): Record<string, true> {
  try {
    const raw = localStorage.getItem(HIDDEN_PROVIDERS_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    const out: Record<string, true> = {};
    if (Array.isArray(parsed)) {
      for (const v of parsed) if (typeof v === "string" && v.trim()) out[v.trim()] = true;
    }
    return out;
  } catch {
    return {};
  }
}

function saveHiddenProviders(next: Record<string, true>): void {
  try {
    localStorage.setItem(HIDDEN_PROVIDERS_KEY, JSON.stringify(Object.keys(next)));
  } catch {
    // ignore
  }
}

/** v35.1：隐藏 / 恢复某个平台（内置或自定义）。隐藏只影响左栏列表与「+」新增菜单，不删除任何账号。 */
export function setProviderHidden(providerId: string, hidden: boolean): void {
  const id = providerId.trim();
  if (!id) return;
  const next: Record<string, true> = { ...state.hiddenProviders };
  if (hidden) next[id] = true;
  else delete next[id];
  saveHiddenProviders(next);
  const patch: Partial<AppState> = { hiddenProviders: next };
  if (hidden && state.platformFilter === id) patch.platformFilter = "all";
  setState(patch);
}

/** v35.1：一键恢复显示全部被隐藏的平台。 */
export function restoreAllHiddenProviders(): void {
  if (Object.keys(state.hiddenProviders).length === 0) return;
  saveHiddenProviders({});
  setState({ hiddenProviders: {} });
}

export function clampSidebarWidth(width: number): number {
  const n = Number.isFinite(width) ? Math.round(width) : SIDEBAR_DEFAULT_WIDTH;
  return Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, n));
}

function loadSidebarWidth(): { width: number; custom: boolean } {
  try {
    const raw = localStorage.getItem(SIDEBAR_WIDTH_KEY);
    if (raw) {
      const n = Number(raw);
      if (Number.isFinite(n) && n >= SIDEBAR_MIN_WIDTH && n <= SIDEBAR_MAX_WIDTH) {
        return { width: Math.round(n), custom: true };
      }
    }
  } catch {
    // ignore
  }
  return { width: SIDEBAR_DEFAULT_WIDTH, custom: false };
}

function loadSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

// v39.6.4：侧栏拖拽调宽的 localStorage 写入防抖计时器（内存 state 仍每帧实时更新，保持跟手）。
let sidebarWidthSaveTimer: number | null = null;

/** v33.2：设置左侧账号栏宽度（拖拽分割条时高频调用；v39.6.4：180ms 防抖写 localStorage，避免每移动 1px 就同步写磁盘）。 */
export function setSidebarWidth(width: number, custom = true): void {
  const next = clampSidebarWidth(width);
  if (state.sidebarWidth === next && state.sidebarWidthCustom === custom) return;
  if (custom) {
    if (sidebarWidthSaveTimer !== null) window.clearTimeout(sidebarWidthSaveTimer);
    sidebarWidthSaveTimer = window.setTimeout(() => {
      sidebarWidthSaveTimer = null;
      try {
        localStorage.setItem(SIDEBAR_WIDTH_KEY, String(state.sidebarWidth));
      } catch {
        // ignore
      }
    }, 180);
  } else if (sidebarWidthSaveTimer !== null) {
    // 双击恢复默认等非自定义宽度：把尚未落盘的上一次拖拽宽度按原逻辑立即写入，再取消定时器。
    window.clearTimeout(sidebarWidthSaveTimer);
    sidebarWidthSaveTimer = null;
    try {
      localStorage.setItem(SIDEBAR_WIDTH_KEY, String(state.sidebarWidth));
    } catch {
      // ignore
    }
  }
  setState({ sidebarWidth: next, sidebarWidthCustom: custom });
}

export function setSidebarCollapsed(collapsed: boolean): void {
  try {
    localStorage.setItem(SIDEBAR_COLLAPSED_KEY, collapsed ? "1" : "0");
  } catch {
    // ignore
  }
  setState({ sidebarCollapsed: collapsed });
}

export function toggleSidebarCollapsed(): void {
  setSidebarCollapsed(!state.sidebarCollapsed);
}

export function setShowDock(show: boolean): void {
  try {
    localStorage.setItem("commandroom.showDock.v1", show ? "1" : "0");
  } catch {
    // ignore
  }
  setState({ showDock: show });
}

let state: AppState = {
  snapshot: null,
  bootError: null,
  platformFilter: "all",
  modal: { kind: "none" },
  confirm: null,
  splitMode: initialSplit.mode,
  splitSlots: initialSplit.slots,
  splitActiveSlot: initialSplit.active,
  splitSelectedSlots: [],
  splitPickerSlot: -1,
  splitDetailSlot: -1,
  splitSwapHover: -1,
  stageCleared: false,
  detailDrawerOpen: false,
  sidebarSearch: "",
  sideMode: loadDesktopSideMode(),
  theme: loadSavedTheme(),
  cueAvatarPrefs: loadCueAgentAvatarPrefs(),
  proxyHealth: {},
  proxyLatency: {},
  proxyLatencyTesting: false,
  fpRunningUuids: {},
  sidebarWidth: initialSidebar.width,
  sidebarCollapsed: loadSidebarCollapsed(),
  sidebarWidthCustom: initialSidebar.custom,
  unread: loadUnread(),
  authNotice: null,
  switchingKey: null,
  stageFocus: null,
  showDock: loadShowDock(),
  hiddenProviders: loadHiddenProviders(),
  iosTab: "messages",
  iosChatOpen: false,
  streamText: {},
  langEpoch: 0,
};

const listeners = new Set<() => void>();

// ---------- v33.1: sidebar proxy latency badges (deduped backend probes; low-frequency refresh) ----------
let latencyRefreshInflight = false;

/** v33.1：拉取一次账号代理延迟快照（只读后端缓存；未测过的节点由后端后台异步去重探测，不阻塞）。
 *  v33.2：force=true（「立即测速」）跳过 5 分钟缓存重测；只有内容真的变了才 setState，避免无意义的侧栏重绘。 */
export async function refreshProxyLatencies(force = false): Promise<void> {
  if (latencyRefreshInflight) {
    if (force) pendingForceLatency = true;
    return;
  }
  latencyRefreshInflight = true;
  try {
    const list = await api.getAccountProxyLatencies(force);
    const prev = state.proxyLatency;
    const next: Record<string, AccountProxyLatency> = {};
    let changed = false;
    for (const item of list) {
      const key = `${item.providerId}:${item.uuid}`;
      const old = prev[key];
      if (old && old.status === item.status && old.latencyMs === item.latencyMs) {
        next[key] = old;
      } else {
        next[key] = item;
        changed = true;
      }
    }
    if (!changed && Object.keys(prev).length !== Object.keys(next).length) changed = true;
    const anyPending = list.some((i) => i.status === "pending");
    if (changed || state.proxyLatencyTesting !== anyPending) {
      setState({ proxyLatency: next, proxyLatencyTesting: anyPending });
    }
  } catch {
    // 非致命：徒章保持上一次状态
  } finally {
    latencyRefreshInflight = false;
    if (pendingForceLatency) {
      pendingForceLatency = false;
      void refreshProxyLatencies(true);
    }
  }
}

let pendingForceLatency = false;

/** v33.2：侧栏「立即测速」——跳过 5 分钟缓存，立即对列表所有账号的代理重测一遍。 */
export async function retestProxyLatencies(): Promise<void> {
  if (state.proxyLatencyTesting) return;
  setState({ proxyLatencyTesting: true });
  await refreshProxyLatencies(true);
}

// v33.2：自动测速缓存与定时兜底刷新间隔统一改为 5 分钟。
const PROXY_LATENCY_REFRESH_MS = 300_000;

/** v33.1：订阅后端探测完成事件 `fp-proxy-latency` + 低频 5 分钟刷新；账号/代理配置变动时立即刷一次。 */
export function useProxyLatencyWatcher(): void {
  const sig = useStore((s) => {
    const accs = s.snapshot?.accounts ?? [];
    const pools = s.snapshot?.proxyPools ?? [];
    let out = "";
    for (const a of accs) {
      out += `${a.providerId}:${a.uuid}:${a.proxyPoolId ?? ""}:${a.proxyPoolNodeId ?? ""}:${a.proxyUrl ?? ""}:${a.proxyViaRelay ? 1 : 0}:${a.proxySessionNonce ?? ""};`;
    }
    out += "#";
    for (const p of pools) out += `${p.id}:${p.proxies.length}:${(p.subscriptionNodes ?? []).length};`;
    return out;
  });
  useEffect(() => {
    if (!sig || sig === "#") return;
    let disposed = false;
    void refreshProxyLatencies();
    const unlistenPromise = onEvent("fp-proxy-latency", (ev) => {
      // v35.1：sing-box 启动/就绪后后端 emit 的 force 事件 —— 跳过 5 分钟缓存补测，让 `--` 自动刷新为真实毫秒数。
      if (!disposed) void refreshProxyLatencies(Boolean(ev?.force));
    });
    const timer = window.setInterval(() => {
      if (!disposed) void refreshProxyLatencies();
    }, PROXY_LATENCY_REFRESH_MS);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      void unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, [sig]);
}

// ---------- v33.2: running web windows (sidebar blue bar) ----------
let fpRunningRefreshInflight = false;

/** v33.2：拉取一次运行中的独立网页窗口 UUID 列表（只读后端内存运行表，未变时不触发重绘）。 */
export async function refreshFpRunningUuids(): Promise<void> {
  if (fpRunningRefreshInflight) return;
  fpRunningRefreshInflight = true;
  try {
    const list = await api.listFpRunningUuids();
    const prev = state.fpRunningUuids;
    const prevKeys = Object.keys(prev);
    const same = prevKeys.length === list.length && list.every((u) => prev[u] === true);
    if (!same) {
      const next: Record<string, true> = {};
      for (const u of list) next[u] = true;
      setState({ fpRunningUuids: next });
    }
  } catch {
    // 非致命：保持上一次状态
  } finally {
    fpRunningRefreshInflight = false;
  }
}

/** v33.2：订阅后端运行窗口变化事件 `fp-running-changed` + 3 秒低频兜底同步。 */
/** v38（M4）：3 秒兜底轮询改走 useActivePoll——仅页面可见且窗口聚焦时才发 IPC，后台/最小化零开销。 */
export function useFpRunningWatcher(): void {
  useEffect(() => {
    let disposed = false;
    void refreshFpRunningUuids();
    const unlistenPromise = onEvent("fp-running-changed", () => {
      if (!disposed) void refreshFpRunningUuids();
    });
    return () => {
      disposed = true;
      void unlistenPromise.then((fn) => fn()).catch(() => {});
    };
  }, []);
  useActivePoll(() => {
    void refreshFpRunningUuids();
  }, 3000);
}

export function getState(): AppState {
  return state;
}

/** v39.7.5：语言切换完成后自增，让订阅它的 App 重新渲染整棵界面（英文词典懒加载无缝生效）。 */
export function bumpLangEpoch(): void {
  setState({ langEpoch: state.langEpoch + 1 });
}

export function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function emit(): void {
  for (const l of Array.from(listeners)) l();
}

export function setState(patch: Partial<AppState>): void {
  state = { ...state, ...patch };
  emit();
}

/** Selector hook with referential stability for computed values. */
export function useStore<T>(selector: (s: AppState) => T, isEqual: (a: T, b: T) => boolean = Object.is): T {
  const cache = useRef<{ state: AppState; value: T } | null>(null);
  const get = () => {
    const s = getState();
    if (cache.current && cache.current.state === s) return cache.current.value;
    const next = selector(s);
    if (cache.current && isEqual(cache.current.value, next)) {
      cache.current.state = s;
      return cache.current.value;
    }
    cache.current = { state: s, value: next };
    return next;
  };
  return useSyncExternalStore(subscribe, get, get);
}

// ---------- split layout persistence ----------
function saveSplitLayout(): void {
  try {
    localStorage.setItem(
      FP_SPLIT_LAYOUT_KEY,
      JSON.stringify({ mode: state.splitMode, slots: state.splitSlots, active: state.splitActiveSlot })
    );
  } catch {
    // ignore
  }
}

export function splitKeyOf(acc: { providerId: string; uuid: string }): string {
  return `${acc.providerId}:${acc.uuid}`;
}

export function parseSplitSlotKey(key: string): { providerId: string; uuid: string } | null {
  const idx = key.indexOf(":");
  if (idx <= 0) return null;
  const providerId = key.slice(0, idx).trim();
  const uuid = key.slice(idx + 1).trim();
  if (!providerId || !uuid) return null;
  return { providerId, uuid };
}

// ---------- unread tracking ----------
const lastSeenMessageTs = new Map<string, number>();
let unreadInitialized = false;

function ownerKeyForDirect(providerId: string, uuid: string): string {
  return `acc:${providerId}:${uuid}`;
}
function ownerKeyForGroup(groupId: string): string {
  return `group:${groupId}`;
}
function chatOwnerKeyForDirect(providerId: string, uuid: string): string {
  return `direct:${providerId}:${uuid}`;
}
function chatOwnerKeyForGroup(groupId: string): string {
  return `group:${groupId}`;
}

function activeChatOwner(): string | null {
  const snap = state.snapshot;
  if (!snap) return null;
  // v37：iOS 端只有在真正进入全屏聊天页时才算「正在看」，回到消息列表后新回复照常计入未读。
  if (snap.platform === "ios" && !state.iosChatOpen) return null;
  if (snap.activeGroupId) return chatOwnerKeyForGroup(snap.activeGroupId);
  if (snap.activeAccount) return chatOwnerKeyForDirect(snap.activeAccount.providerId, snap.activeAccount.uuid);
  return null;
}

function collectAssistantTs(messages: GroupChatMessage[]): number {
  let ts = 0;
  for (const m of messages) {
    if (m.role === "assistant" && m.createdAtMs > ts) ts = m.createdAtMs;
  }
  return ts;
}

function lastAssistantPreview(messages: GroupChatMessage[]): string {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const m = messages[i];
    if (m.role === "assistant") {
      const text = (m.content ?? "").trim().replace(/\s+/g, " ");
      if (text) return text.slice(0, 80);
      if (m.media?.length) return "[附件]";
    }
  }
  return "";
}

function reconcileUnreadFromSnapshot(next: ManagerSnapshot): void {
  const prevUnread = { ...state.unread };
  let changed = false;
  const active = activeChatOwner();
  const entries: Array<{
    ownerKey: string;
    unreadKey: string;
    chatOwner: string;
    messages: GroupChatMessage[];
    title: string;
  }> = [];
  for (const g of next.groupChats) {
    entries.push({
      ownerKey: ownerKeyForGroup(g.id),
      unreadKey: ownerKeyForGroup(g.id),
      chatOwner: chatOwnerKeyForGroup(g.id),
      messages: g.messages,
      title: g.name,
    });
  }
  for (const dc of next.cueDirectChats ?? []) {
    const pid = dc.providerId ?? "cue";
    const acc = next.accounts.find((a) => a.providerId === pid && a.uuid === dc.accountUuid);
    entries.push({
      ownerKey: ownerKeyForDirect(pid, dc.accountUuid),
      unreadKey: ownerKeyForDirect(pid, dc.accountUuid),
      chatOwner: chatOwnerKeyForDirect(pid, dc.accountUuid),
      messages: dc.messages,
      title: acc?.alias?.trim() || pid,
    });
  }
  // v36.2：本地消息提醒开关（设置里持久化；关闭后不弹本地通知、不震动，未读角标照常）。
  const notifyAllowed = next.settings?.localReplyNotifyEnabled !== false;
  const newReplies: Array<{ title: string; body: string }> = [];
  for (const e of entries) {
    const ts = collectAssistantTs(e.messages);
    const prevTs = lastSeenMessageTs.get(e.ownerKey);
    if (!unreadInitialized) {
      lastSeenMessageTs.set(e.ownerKey, ts);
      continue;
    }
    if (e.chatOwner === active && ts > 0) {
      lastSeenMessageTs.set(e.ownerKey, ts);
      if (prevUnread[e.unreadKey]) {
        delete prevUnread[e.unreadKey];
        changed = true;
      }
      continue;
    }
    if (ts > (prevTs ?? 0)) {
      lastSeenMessageTs.set(e.ownerKey, ts);
      if (prevTs !== undefined) {
        prevUnread[e.unreadKey] = (prevUnread[e.unreadKey] ?? 0) + 1;
        changed = true;
        newReplies.push({ title: e.title, body: lastAssistantPreview(e.messages) });
      }
    } else if (prevTs === undefined) {
      lastSeenMessageTs.set(e.ownerKey, ts);
    }
  }
  if (changed) {
    saveUnread(prevUnread);
    state = { ...state, unread: prevUnread };
  }
  unreadInitialized = true;
  if (notifyAllowed && newReplies.length > 0) {
    const first = newReplies[0];
    const title = newReplies.length > 1 ? `${first.title} +${newReplies.length - 1}` : first.title;
    // v39.6.5：开启「隐藏通知内容（类似微信）」后保留发送者/账号名标题，正文固定为「发来一条新消息」。
    const body = getReplyNotifyHideDetail() ? "发来一条新消息" : first.body || "收到新回复";
    notifyLocalReply(title, body);
  }
}

export function clearUnread(target: "group" | "acc", providerId: string, uuid: string): void {
  const key = target === "group" ? ownerKeyForGroup(uuid) : ownerKeyForDirect(providerId, uuid);
  if (!state.unread[key]) return;
  const next = { ...state.unread };
  delete next[key];
  saveUnread(next);
  setState({ unread: next });
}

// ---------- snapshot acceptance ----------
export function acceptSnapshot(next: ManagerSnapshot | null | undefined, force = false): boolean {
  if (!next) return false;
  const cur = state.snapshot;
  if (
    !force &&
    cur &&
    typeof cur.stateVersion === "number" &&
    typeof next.stateVersion === "number" &&
    next.stateVersion < cur.stateVersion
  ) {
    return false;
  }
  const prevPlatform = document.documentElement.dataset.platform;
  document.documentElement.dataset.platform = next.platform;
  state = { ...state, snapshot: next, bootError: null };
  // v35.3：快照一旦确认了刚点选的账号（或该账号已被删除），就交还给快照的 activeAccount 接管；
  // 若后端正在切到某账号（activeAccount 仍为 null、switchingAccount 有值），直接把它当作舞台焦点，避免空舞台。
  if (state.stageFocus) {
    const f = state.stageFocus;
    const exists = next.accounts.some((a) => a.providerId === f.providerId && a.uuid === f.uuid);
    const matched =
      Boolean(next.activeAccount) &&
      next.activeAccount!.providerId === f.providerId &&
      next.activeAccount!.uuid === f.uuid;
    if (!exists || matched) state = { ...state, stageFocus: null };
  }
  if (!state.stageFocus && !next.activeAccount && next.switchingAccount) {
    state = { ...state, stageFocus: next.switchingAccount };
  }
  // v37：iOS 端首次拿到快照时默认回到「消息」Tab 主列表（不自动进入某个聊天）；
  // 旧抽屉式账号栏默认收起保留（兼容旧设置，但 v37 iOS 不再渲染抽屉）。
  if (next.platform === "ios" && prevPlatform !== "ios") {
    state = { ...state, iosTab: "messages", iosChatOpen: false };
    try {
      if (localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === null) {
        state = { ...state, sidebarCollapsed: true };
      }
    } catch {
      // ignore
    }
  }
  // Clear filters that point at providers that no longer exist.
  if (state.platformFilter !== "all" && state.platformFilter !== "group") {
    const exists = next.providers.some((p) => p.id === state.platformFilter);
    if (!exists) state = { ...state, platformFilter: "all" };
  }
  reconcileUnreadFromSnapshot(next);
  // v38（H7）：清理已经定稿的流式文本覆盖（后端快照已接管该消息），避免残留覆盖 / 内存增长。
  if (Object.keys(state.streamText).length > 0) {
    let pruned: Record<string, string> | null = null;
    for (const k of Object.keys(state.streamText)) {
      const sep = k.lastIndexOf("#");
      const ownerKey = sep > 0 ? k.slice(0, sep) : "";
      const msgId = sep > 0 ? k.slice(sep + 1) : "";
      const m = ownerKey && msgId ? findStreamMessage(next, ownerKey, msgId) : undefined;
      if (!m || !STREAMING_STATUSES.includes(m.status)) {
        if (!pruned) pruned = { ...state.streamText };
        delete pruned[k];
      }
    }
    if (pruned) state = { ...state, streamText: pruned };
  }
  // v39.7.4：streamText / pendingStreams 硬上限（超过 200 条按最旧清理），
  // 配合上面的「已完结立即删 key」，完全杜绝流式文本槽只进不出。
  if (Object.keys(state.streamText).length > STREAM_TEXT_HARD_LIMIT) {
    state = { ...state, streamText: capStreamTextRecord(state.streamText) };
  }
  while (pendingStreams.size > PENDING_STREAM_HARD_LIMIT) {
    const oldest = pendingStreams.keys().next().value;
    if (oldest === undefined) break;
    pendingStreams.delete(oldest);
  }
  emit();
  return true;
}

// ---------- modal ----------
let modalActiveSynced = false;

/** v38：桌面端（windows / macos / linux）与移动端区分。 */
function isMobileShell(): boolean {
  const p = state.snapshot?.platform;
  return p === "ios" || p === "android";
}

function modalLayerActive(): boolean {
  return state.modal.kind !== "none" || state.confirm !== null;
}

/** 在 modal / confirm 任一层变化后，同步原生窗口是否因遮罩层而隐藏（保持原有行为）。 */
async function syncModalLayerActive(wasActive: boolean): Promise<void> {
  const isActive = modalLayerActive();
  if (wasActive !== isActive || modalActiveSynced !== isActive) {
    modalActiveSynced = isActive;
    try {
      // v38：桌面端返回 null，只在非空时接受快照，避免无谓的全树重绘。
      const snap = await api.setModalActive(isActive);
      if (snap) acceptSnapshot(snap);
    } catch {
      // ignore — native windows stay hidden only while modal is open
    }
    if (!isActive) {
      // Re-measure and re-attach docked panes as soon as the overlay is gone.
      window.dispatchEvent(new CustomEvent("commandroom:fp-force-resync"));
    }
  }
}

export async function setModal(next: ModalState): Promise<void> {
  const wasActive = modalLayerActive();
  const willBeActive = next.kind !== "none" || state.confirm !== null;
  // Hide docked native fingerprint panes BEFORE the modal paints so they never flash over the overlay.
  if (willBeActive && !wasActive) {
    void import("./fp").then((m) => m.hideFpForOverlayNow());
  }
  setState({ modal: next });
  await syncModalLayerActive(wasActive);
}

export function closeModal(): void {
  void setModal({ kind: "none" });
}

export function openSettings(section: SettingsSection = "general"): void {
  void setModal({ kind: "settings", section });
}

export function openAuthModal(providerId: string, uuid: string): void {
  setState({ authNotice: null });
  void setModal({ kind: "auth", providerId, uuid });
}

export function confirmAction(title: string, message: string, confirmLabel: string, danger: boolean, onConfirm: () => void): void {
  // v35.5：确认框使用独立叠加槽位 state.confirm，绝不覆盖 / 关闭底下正在打开的设置或管理弹窗。
  const wasActive = modalLayerActive();
  setState({ confirm: { title, message, confirmLabel, danger, onConfirm } });
  // v38（H1）：桌面端确认框开关不再调用 set_modal_active（不再触发一次全量快照往返 + 全树重绘）。
  if (!isMobileShell()) return;
  void syncModalLayerActive(wasActive);
}

export function closeConfirm(): void {
  if (state.confirm === null) return;
  const wasActive = modalLayerActive();
  setState({ confirm: null });
  if (!isMobileShell()) return;
  void syncModalLayerActive(wasActive);
}

// ---------- navigation ----------
export function setPlatformFilter(filter: PlatformFilter): void {
  setState({ platformFilter: filter });
}

/** v37：切换 iOS 主 Tab（消息 / 通讯录 / 同步 / 设置）。 */
export function setIosTab(tab: IosTab): void {
  if (state.iosTab === tab) return;
  setState({ iosTab: tab });
}

/** v37：进入 / 退出 iOS 全屏聊天页。 */
export function setIosChatOpen(open: boolean): void {
  if (state.iosChatOpen === open) return;
  setState({ iosChatOpen: open });
}

/** v37：iOS 聊天页「‹ 返回」回主列表。 */
export function closeIosChat(): void {
  setIosChatOpen(false);
}

export function selectGroup(groupId: string): void {
  clearUnread("group", "", groupId);
  const ios = state.snapshot?.platform === "ios";
  setState({ switchingKey: null, stageCleared: false, stageFocus: null, ...(ios ? { iosChatOpen: true } : null) });
  void (async () => {
    try {
      const snap = await api.selectGroupChat(groupId);
      acceptSnapshot(snap);
    } catch (err) {
      notifyInlineError(err);
    }
  })();
}

export async function switchToAccount(providerId: string, uuid: string): Promise<void> {
  clearUnread("acc", providerId, uuid);
  const snapNow = state.snapshot;
  // v39.7.1：切会话提速——原先 iOS 进聊天页、清空画布、switchingKey/stageFocus 会连刷 3～4 次整树；
  // 现在合并为一次 setState（下面），成功/失败路径也各自只 emit 一次。
  const isIos = snapNow?.platform === "ios";
  if (snapNow?.platform === "windows" && state.splitMode > 1) {
    if (state.stageCleared) setState({ stageCleared: false });
    await activateFpSplitAccount(providerId, uuid);
    return;
  }
  // v35.3：点选侧栏任意账号 → 右侧舞台必定切到该账号（不等后端快照确认，先立即显示它的状态卡/页面，不留空舞台）。
  // v37：iOS 端点选会话 / 通讯录账号 → 直接进入全屏聊天页。
  // v33.0：选中账号一定重新显示右侧舞台（清除「× 关闭屏幕」的空白画布）。
  const nextKey = { providerId, uuid };
  const initialPatch: Partial<AppState> = { switchingKey: nextKey, stageFocus: nextKey };
  if (isIos && !state.iosChatOpen) initialPatch.iosChatOpen = true;
  if (state.stageCleared) initialPatch.stageCleared = false;
  setState(initialPatch);
  try {
    const snap = await api.switchAccount(providerId, uuid);
    // 成功：清 switchingKey 与 acceptSnapshot 合并在同一次 emit 里（不再单独在 finally 里再刷一次整树）。
    const sk = state.switchingKey;
    if (sk && sk.providerId === providerId && sk.uuid === uuid) state = { ...state, switchingKey: null };
    acceptSnapshot(snap);
  } catch (err) {
    // v35.4（M1）：切换失败 / 被拒时清理 stageFocus，避免舞台停在新号而侧栏仍高亮旧号；
    // switchingKey 与错误提示合并为一次 setState。
    const f = state.stageFocus;
    const sameFocus = Boolean(f && f.providerId === providerId && f.uuid === uuid);
    const sk = state.switchingKey;
    const sameSwitch = Boolean(sk && sk.providerId === providerId && sk.uuid === uuid);
    const message = tBackend(String(err));
    setState({
      ...(sameFocus ? { stageFocus: null } : null),
      ...(sameSwitch ? { switchingKey: null } : null),
      authNotice: message,
    });
    window.setTimeout(() => {
      if (state.authNotice === message) setState({ authNotice: null });
    }, 6000);
  }
  // v33.0 路线B：切换到网页账号只显示右侧状态卡，绝不自动拉起独立浏览器窗口 ——
  // 只有显式点「打开 / 置顶浏览器窗口」、侧栏网页图标、右键菜单或「协议 → 网页」切换才拉起。
}

/** v33.0：单屏顶栏 × —— 只清空右侧舞台（显示图标 + Helm），不关闭/不休眠任何账号与浏览器窗口。 */
export function clearStage(): void {
  setState({ stageCleared: true, stageFocus: null, splitPickerSlot: -1, splitDetailSlot: -1, splitSwapHover: -1 });
}

export function notifyInlineError(err: unknown): void {
  const message = tBackend(String(err));
  setState({ authNotice: message });
  window.setTimeout(() => {
    if (state.authNotice === message) setState({ authNotice: null });
  }, 6000);
}

// ---------- split layout ----------
// v32.3 路线B：分屏格里的网页账号不再贴靠裁剪 Chrome 窗口（改在格内显示状态卡 + 「打开 / 置顶窗口」按钮），
// 因此切分屏 / 放账号进格 / 换格都只改 UI，不自动拉起或休眠任何独立浏览器窗口。

// ---------- v32.3 sidebar account drag & drop (row → split slot / row → row reorder) ----------
export const HELM_ACCOUNT_MIME = "application/x-helm-account";
let activeAccountDrag: AccountKey | null = null;

export function setActiveAccountDrag(payload: AccountKey | null): void {
  activeAccountDrag = payload;
}

export function getActiveAccountDrag(): AccountKey | null {
  return activeAccountDrag;
}

/** True while an account row drag is in progress (same-window drags use the module-level payload, fallback to dataTransfer types). */
export function accountDragActive(ev: { dataTransfer: DataTransfer | null }): boolean {
  if (activeAccountDrag) return true;
  const types = ev.dataTransfer?.types;
  return Boolean(types && Array.from(types).includes(HELM_ACCOUNT_MIME));
}

/** Read the dragged account payload (module-level first; dataTransfer getData as fallback). */
export function readAccountDragPayload(ev: { dataTransfer: DataTransfer | null }): AccountKey | null {
  if (activeAccountDrag) return activeAccountDrag;
  try {
    const raw = ev.dataTransfer?.getData(HELM_ACCOUNT_MIME) || "";
    if (raw) {
      const p = JSON.parse(raw) as { providerId?: unknown; uuid?: unknown };
      if (typeof p.providerId === "string" && typeof p.uuid === "string") {
        return { providerId: p.providerId, uuid: p.uuid };
      }
    }
  } catch {
    // ignore
  }
  return null;
}

export function setSplitMode(nextMode: 1 | 2 | 4): void {
  const snap = state.snapshot;
  if (state.splitMode === nextMode) return;
  const prevMode = state.splitMode;
  if (prevMode === 1 && nextMode > 1) {
    // entering split: place current account in first empty slot
    const slots = Array.from({ length: nextMode }, () => "");
    const active = snap?.activeAccount;
    if (active && !snap?.activeGroupId) {
      slots[0] = splitKeyOf(active);
    }
    setState({
      splitMode: nextMode,
      splitSlots: slots,
      splitActiveSlot: 0,
      splitSelectedSlots: [],
      splitPickerSlot: -1,
      splitDetailSlot: -1,
      splitSwapHover: -1,
      stageCleared: false,
    });
    saveSplitLayout();
    return;
  }
  if (prevMode > 1 && nextMode === 1) {
    // leaving split: carry over selected / active slot account to single view
    const order = [...state.splitSelectedSlots];
    const candidates = [
      order.length ? state.splitSlots[order[0]] || "" : "",
      state.splitSlots[state.splitActiveSlot] || "",
      ...state.splitSlots,
    ];
    let carry: { providerId: string; uuid: string } | null = null;
    for (const k of candidates) {
      const parsed = parseSplitSlotKey(k);
      if (!parsed) continue;
      if (snap?.accounts.some((a) => a.providerId === parsed.providerId && a.uuid === parsed.uuid)) {
        carry = parsed;
        break;
      }
    }
    setState({
      splitMode: 1,
      splitSlots: [""],
      splitActiveSlot: 0,
      splitSelectedSlots: [],
      splitPickerSlot: -1,
      splitDetailSlot: -1,
      splitSwapHover: -1,
      stageCleared: false,
    });
    saveSplitLayout();
    if (carry) {
      void (async () => {
        setState({ switchingKey: carry });
        try {
          const next = await api.switchAccount(carry!.providerId, carry!.uuid);
          acceptSnapshot(next);
          // v33.0 路线B：2 选 1 进单屏只切到该账号（协议聊天直接显示，网页账号显示状态卡），不自动拉起浏览器窗口。
        } catch (err) {
          notifyInlineError(err);
        } finally {
          setState({ switchingKey: null });
        }
      })();
    }
    return;
  }
  // 4 -> 2 or 2 -> 4
  // v33.0：「4 选 2 → 2 分屏」按格位顺序取选中的那 2 格（勾选顺序无关），把它们原样带进 2 分屏。
  const selectedKeys = [...state.splitSelectedSlots]
    .slice()
    .sort((a, b) => a - b)
    .map((i) => state.splitSlots[i] || "")
    .filter(Boolean);
  let nextSlots: string[];
  if (nextMode === 2 && prevMode === 4 && selectedKeys.length > 0) {
    nextSlots = [selectedKeys[0] || "", selectedKeys[1] || ""];
  } else {
    const prev = state.splitSlots.filter(Boolean);
    nextSlots = Array.from({ length: nextMode }, (_, i) => prev[i] || "");
  }
  const activeSlot = Math.min(state.splitActiveSlot, nextMode - 1);
  setState({
    splitMode: nextMode,
    splitSlots: nextSlots,
    splitActiveSlot: activeSlot,
    splitSelectedSlots: [],
    splitPickerSlot: -1,
    splitDetailSlot: -1,
    splitSwapHover: -1,
    stageCleared: false,
  });
  saveSplitLayout();
}

export async function placeFpSplitAccount(slotIdx: number, providerId: string, uuid: string): Promise<void> {
  const slots = [...state.splitSlots];
  if (slotIdx < 0 || slotIdx >= slots.length) return;
  const key = `${providerId}:${uuid}`;
  const existingIdx = slots.indexOf(key);
  if (existingIdx === slotIdx) {
    setState({ splitActiveSlot: slotIdx, splitPickerSlot: -1 });
    saveSplitLayout();
    return;
  }
  if (existingIdx >= 0) {
    const prev = slots[slotIdx] || "";
    slots[existingIdx] = prev;
  }
  slots[slotIdx] = key;
  if (state.splitDetailSlot === slotIdx || state.splitDetailSlot === existingIdx) {
    setState({ splitDetailSlot: -1 });
  }
  const nextEmpty = slots.findIndex((s, i) => !s && i !== slotIdx);
  setState({
    splitSlots: slots,
    splitActiveSlot: nextEmpty >= 0 ? nextEmpty : slotIdx,
    splitPickerSlot: -1,
  });
  saveSplitLayout();
}

export function swapFpSplitSlots(srcIdx: number, dstIdx: number): void {
  const slots = [...state.splitSlots];
  if (srcIdx === dstIdx || srcIdx < 0 || dstIdx < 0 || srcIdx >= slots.length || dstIdx >= slots.length) return;
  const tmp = slots[srcIdx] || "";
  slots[srcIdx] = slots[dstIdx] || "";
  slots[dstIdx] = tmp;
  const selected = state.splitSelectedSlots.map((s) => (s === srcIdx ? dstIdx : s === dstIdx ? srcIdx : s));
  let activeSlot = state.splitActiveSlot;
  if (activeSlot === srcIdx) activeSlot = dstIdx;
  else if (activeSlot === dstIdx) activeSlot = srcIdx;
  let detailSlot = state.splitDetailSlot;
  if (detailSlot === srcIdx) detailSlot = dstIdx;
  else if (detailSlot === dstIdx) detailSlot = srcIdx;
  setState({ splitSlots: slots, splitSelectedSlots: selected, splitActiveSlot: activeSlot, splitDetailSlot: detailSlot, splitPickerSlot: -1 });
  saveSplitLayout();
}

export function clearSplitSlot(idx: number): void {
  const slots = [...state.splitSlots];
  const key = slots[idx] || "";
  slots[idx] = "";
  setState({
    splitSlots: slots,
    splitSelectedSlots: state.splitSelectedSlots.filter((s) => s !== idx),
    splitPickerSlot: -1,
    splitDetailSlot: state.splitDetailSlot === idx ? -1 : state.splitDetailSlot,
  });
  saveSplitLayout();
  void key;
}

export async function activateFpSplitAccount(providerId: string, uuid: string): Promise<void> {
  if (state.splitMode <= 1) return;
  const key = `${providerId}:${uuid}`;
  const slots = state.splitSlots;
  const existingIdx = slots.indexOf(key);
  if (existingIdx >= 0) {
    setState({ splitActiveSlot: existingIdx, splitPickerSlot: -1 });
    saveSplitLayout();
    return;
  }
  const emptyIdx = slots.findIndex((s) => !s);
  const target = emptyIdx >= 0 ? emptyIdx : Math.max(0, Math.min(state.splitActiveSlot, slots.length - 1));
  await placeFpSplitAccount(target, providerId, uuid);
}

export function toggleSplitSelect(idx: number): void {
  if (!state.splitSlots[idx]) return; // v33.0：空位不参与 4 选 2 / 2 选 1
  const cur = state.splitSelectedSlots;
  if (cur.includes(idx)) {
    setState({ splitSelectedSlots: cur.filter((s) => s !== idx) });
    return;
  }
  if (state.splitMode === 2) {
    setState({ splitSelectedSlots: [idx] });
    return;
  }
  const next = [...cur, idx];
  while (next.length > 2) next.shift();
  setState({ splitSelectedSlots: next });
}

export function toggleDetailDrawer(): void {
  const next = !state.detailDrawerOpen;
  setState({ detailDrawerOpen: next });
  void api.setDesktopDrawerOpen(next).catch(() => {});
}

// ---------- cue avatar prefs ----------
export function setCueAvatarPref(uid: string | null, name: string | null, value: string): void {
  const prefs = { ...state.cueAvatarPrefs };
  const u = (uid ?? "").trim();
  const n = (name ?? "").trim();
  if (u) prefs[u] = value;
  if (n) prefs[`name:${n}`] = value;
  setState({ cueAvatarPrefs: prefs });
  void import("./cue").then((m) => m.persistCueAgentAvatarPrefs(prefs));
}

// ---------- streaming text (throttled to animation frames) ----------
// v38（H7）：流式文本不再重建整份 snapshot（原实现每帧 groupChats.map / cueDirectChats.map + 新 snapshot 引用，
// 会让 Sidebar / TitleBar / Dock 等所有订阅 snapshot 的组件跟着 60fps 重绘）。
// 现在只更新独立槽位 state.streamText；只有聊天窗（DirectChatPane / GroupChatPane）订阅它并套用到对应消息上。
const STREAMING_STATUSES = ["streaming", "queued", "sending"];
const pendingStreams = new Map<string, { key: string; id: string; content: string }>();
let streamRaf: number | null = null;
// v39.7.4：流式文本槽硬上限——防止只进不出把 WebView JS 堆撑到 700MB。
// streamText 最多 200 条（超过按最旧清理）；pendingStreams 最多 500 条。
const STREAM_TEXT_HARD_LIMIT = 200;
const PENDING_STREAM_HARD_LIMIT = 500;

function capStreamTextRecord(map: Record<string, string>): Record<string, string> {
  const keys = Object.keys(map);
  if (keys.length <= STREAM_TEXT_HARD_LIMIT) return map;
  const next: Record<string, string> = {};
  for (const k of keys.slice(keys.length - STREAM_TEXT_HARD_LIMIT)) next[k] = map[k];
  return next;
}

function findStreamMessage(snap: ManagerSnapshot, key: string, id: string): GroupChatMessage | undefined {
  if (key.startsWith("group:")) {
    const gid = key.slice("group:".length);
    return snap.groupChats.find((g) => g.id === gid)?.messages.find((m) => m.id === id);
  }
  const chat = (snap.cueDirectChats ?? []).find(
    (c) => `direct:${c.providerId ?? "cue"}:${c.accountUuid}` === key
  );
  if (!chat) return undefined;
  const hit = chat.messages.find((m) => m.id === id);
  if (hit) return hit;
  for (const topic of chat.archivedTopics ?? []) {
    const inTopic = topic.messages.find((m) => m.id === id);
    if (inTopic) return inTopic;
  }
  return undefined;
}

/** v38（H7）：把流式文本覆盖套用到消息列表上（仅对仍在 streaming/queued/sending 的消息生效；定稿后由后端快照接管）。 */
export function applyStreamOverrides(
  key: string,
  messages: GroupChatMessage[],
  streamText: Record<string, string>
): GroupChatMessage[] {
  let changed = false;
  const prefix = `${key}#`;
  const out = messages.map((m) => {
    if (!STREAMING_STATUSES.includes(m.status)) return m;
    const content = streamText[`${prefix}${m.id}`];
    if (content === undefined || content === m.content) return m;
    changed = true;
    return { ...m, status: "streaming" as const, content };
  });
  return changed ? out : messages;
}

function flushStreams(): void {
  streamRaf = null;
  const snap = state.snapshot;
  if (pendingStreams.size === 0) return;
  if (!snap) {
    // v39.7.4：没有快照时也不能把待刷新文本留在 Map 里只进不出。
    pendingStreams.clear();
    return;
  }
  const updates = Array.from(pendingStreams.values());
  pendingStreams.clear();
  const cur = state.streamText;
  let nextStream: Record<string, string> | null = null;
  for (const upd of updates) {
    const msg = findStreamMessage(snap, upd.key, upd.id);
    if (!msg || !STREAMING_STATUSES.includes(msg.status)) continue;
    if (!nextStream) nextStream = { ...cur };
    nextStream[`${upd.key}#${upd.id}`] = upd.content;
  }
  if (nextStream) {
    state = { ...state, streamText: capStreamTextRecord(nextStream) };
    emit();
  }
}

function handleStreamText(key: string, id: string, content: string): void {
  const mapKey = `${key}#${id}`;
  pendingStreams.delete(mapKey);
  pendingStreams.set(mapKey, { key, id, content });
  while (pendingStreams.size > PENDING_STREAM_HARD_LIMIT) {
    const oldest = pendingStreams.keys().next().value;
    if (oldest === undefined) break;
    pendingStreams.delete(oldest);
  }
  if (streamRaf === null) streamRaf = requestAnimationFrame(flushStreams);
}

// ---------- notifications (reply sounds / open target) ----------
// v39.6.4：回复提示音 10 种音色（全部 Web Audio 实时合成，零外部音频文件；localStorage 记忆当前音色）。
// v39.6.5：新增 silent「静音（不播放声音）」选项。
export type ReplySoundPresetId =
  | "classic"
  | "dingdong"
  | "marimba"
  | "bubble"
  | "droplet"
  | "piano"
  | "blip"
  | "chime"
  | "thump"
  | "chirp"
  | "silent";

export interface ReplySoundPreset {
  id: ReplySoundPresetId;
  label: string;
}

export const REPLY_SOUND_PRESETS: ReadonlyArray<ReplySoundPreset> = [
  { id: "classic", label: "经典嘀" },
  { id: "dingdong", label: "清脆叮咚" },
  { id: "marimba", label: "柔和木琴" },
  { id: "bubble", label: "轻气泡啵" },
  { id: "droplet", label: "清澈水滴" },
  { id: "piano", label: "钢琴轻敲" },
  { id: "blip", label: "电子哔哔" },
  { id: "chime", label: "风铃三音" },
  { id: "thump", label: "低沉咚声" },
  { id: "chirp", label: "雀跃上扬" },
  { id: "silent", label: "静音（不播放声音）" },
];

const REPLY_SOUND_STORAGE_KEY = "commandroom.replySoundPreset.v1";
const REPLY_NOTIFY_HIDE_DETAIL_KEY = "commandroom.replyNotifyHideDetail.v1";
const DEFAULT_REPLY_SOUND_PRESET: ReplySoundPresetId = "classic";

/** v39.6.5：隐藏通知内容（类似微信）——开启后保留发送者/账号名标题，只把通知正文固定为「发来一条新消息」。默认关闭。 */
export function getReplyNotifyHideDetail(): boolean {
  try {
    return localStorage.getItem(REPLY_NOTIFY_HIDE_DETAIL_KEY) === "1";
  } catch {
    return false;
  }
}

/** v39.6.5：设置隐藏通知内容（立即持久化到 localStorage；返回规范化后的开关值）。 */
export function setReplyNotifyHideDetail(hide: boolean): boolean {
  const next = Boolean(hide);
  try {
    localStorage.setItem(REPLY_NOTIFY_HIDE_DETAIL_KEY, next ? "1" : "0");
  } catch {
    // ignore
  }
  return next;
}

function isReplySoundPresetId(value: unknown): value is ReplySoundPresetId {
  return typeof value === "string" && REPLY_SOUND_PRESETS.some((p) => p.id === value);
}

/** v39.6.4：读取当前选择的回复提示音音色（默认 classic，即原版 880Hz 单音，兼容旧行为）。 */
export function getReplySoundPreset(): ReplySoundPresetId {
  try {
    const raw = localStorage.getItem(REPLY_SOUND_STORAGE_KEY);
    if (isReplySoundPresetId(raw)) return raw;
  } catch {
    // ignore
  }
  return DEFAULT_REPLY_SOUND_PRESET;
}

/** v39.6.4：保存当前选择的回复提示音音色（立即持久化并实时生效；返回规范化后的 id）。 */
export function setReplySoundPreset(id: string): ReplySoundPresetId {
  const next: ReplySoundPresetId = isReplySoundPresetId(id) ? id : DEFAULT_REPLY_SOUND_PRESET;
  try {
    localStorage.setItem(REPLY_SOUND_STORAGE_KEY, next);
  } catch {
    // ignore
  }
  return next;
}

interface ReplyToneOptions {
  freq: number;
  endFreq?: number;
  type?: OscillatorType;
  at?: number;
  attack?: number;
  decay?: number;
  peak?: number;
}

/** 调度一个合成音符（支持起音 / 指数衰减 / 滑音），返回该音符结束的时间偏移（秒）。 */
function scheduleReplyTone(ctx: AudioContext, dest: AudioNode, opts: ReplyToneOptions): number {
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  const at = Math.max(0, opts.at ?? 0);
  const attack = Math.max(0.004, opts.attack ?? 0.012);
  const decay = Math.max(0.03, opts.decay ?? 0.24);
  const peak = Math.max(0.0002, opts.peak ?? 0.08);
  const t0 = ctx.currentTime + at;
  osc.type = opts.type ?? "sine";
  osc.frequency.setValueAtTime(Math.max(20, opts.freq), t0);
  if (opts.endFreq && opts.endFreq > 0) {
    osc.frequency.exponentialRampToValueAtTime(Math.max(20, opts.endFreq), t0 + attack + decay);
  }
  gain.gain.setValueAtTime(0.0001, t0);
  gain.gain.exponentialRampToValueAtTime(peak, t0 + attack);
  gain.gain.exponentialRampToValueAtTime(0.0001, t0 + attack + decay);
  osc.connect(gain);
  gain.connect(dest);
  osc.start(t0);
  osc.stop(t0 + attack + decay + 0.02);
  return at + attack + decay + 0.04;
}

/**
 * v39.6.4：播放 AI 回复提示音。不传参时使用当前选择的音色；传入 presetOverride 可立即试听指定音色。
 */
export function playReplyChime(presetOverride?: ReplySoundPresetId | string): void {
  try {
    const AudioCtx = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;
    const preset: ReplySoundPresetId = isReplySoundPresetId(presetOverride) ? presetOverride : getReplySoundPreset();
    // v39.6.5：选中「静音」时直接返回，不创建 AudioContext——试听与真实回复均完全不出声。
    if (preset === "silent") return;
    const ctx = new AudioCtx();
    if (ctx.state === "suspended") void ctx.resume().catch(() => {});
    const master = ctx.createGain();
    master.gain.value = 1;
    master.connect(ctx.destination);
    let tail = 0.6;
    switch (preset) {
      case "dingdong": // 清脆叮咚：C6 → E6 双音
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 1046.5, type: "sine", at: 0, attack: 0.008, decay: 0.26, peak: 0.075 }),
          scheduleReplyTone(ctx, master, { freq: 1318.51, type: "sine", at: 0.14, attack: 0.008, decay: 0.3, peak: 0.07 })
        );
        break;
      case "marimba": // 柔和木琴：温暖三角波短音 + 轻泛音
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 587.33, type: "triangle", at: 0, attack: 0.006, decay: 0.24, peak: 0.085 }),
          scheduleReplyTone(ctx, master, { freq: 1174.66, type: "triangle", at: 0.004, attack: 0.006, decay: 0.1, peak: 0.022 })
        );
        break;
      case "bubble": // 轻气泡啵：上滑泡泡音
        tail = scheduleReplyTone(ctx, master, { freq: 300, endFreq: 980, type: "sine", at: 0, attack: 0.02, decay: 0.15, peak: 0.095 });
        break;
      case "droplet": // 清澈水滴：高频快滑水滴（两滴）
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 1250, endFreq: 2400, type: "sine", at: 0, attack: 0.006, decay: 0.075, peak: 0.06 }),
          scheduleReplyTone(ctx, master, { freq: 1600, endFreq: 2900, type: "sine", at: 0.11, attack: 0.006, decay: 0.07, peak: 0.042 })
        );
        break;
      case "piano": // 钢琴轻敲：基音 + 泛音柔和短奏
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 523.25, type: "sine", at: 0, attack: 0.006, decay: 0.46, peak: 0.08 }),
          scheduleReplyTone(ctx, master, { freq: 1046.5, type: "sine", at: 0, attack: 0.006, decay: 0.24, peak: 0.034 }),
          scheduleReplyTone(ctx, master, { freq: 1567.98, type: "sine", at: 0, attack: 0.004, decay: 0.13, peak: 0.018 })
        );
        break;
      case "blip": // 电子哔哔：双短促科技音
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 1320, type: "square", at: 0, attack: 0.004, decay: 0.06, peak: 0.035 }),
          scheduleReplyTone(ctx, master, { freq: 1760, type: "triangle", at: 0.1, attack: 0.004, decay: 0.08, peak: 0.06 })
        );
        break;
      case "chime": // 风铃三音：G5 → B5 → D6
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 783.99, type: "sine", at: 0, attack: 0.01, decay: 0.42, peak: 0.06 }),
          scheduleReplyTone(ctx, master, { freq: 987.77, type: "sine", at: 0.12, attack: 0.01, decay: 0.42, peak: 0.058 }),
          scheduleReplyTone(ctx, master, { freq: 1174.66, type: "sine", at: 0.24, attack: 0.01, decay: 0.48, peak: 0.056 })
        );
        break;
      case "thump": // 低沉咚声：温和低频下滑
        tail = scheduleReplyTone(ctx, master, { freq: 150, endFreq: 82, type: "sine", at: 0, attack: 0.014, decay: 0.3, peak: 0.11 });
        break;
      case "chirp": // 雀跃上扬：三连短音上扬
        tail = Math.max(
          scheduleReplyTone(ctx, master, { freq: 880, type: "sine", at: 0, attack: 0.006, decay: 0.08, peak: 0.065 }),
          scheduleReplyTone(ctx, master, { freq: 1108.73, type: "sine", at: 0.07, attack: 0.006, decay: 0.08, peak: 0.068 }),
          scheduleReplyTone(ctx, master, { freq: 1318.51, type: "sine", at: 0.14, attack: 0.006, decay: 0.14, peak: 0.07 })
        );
        break;
      case "classic":
      default: // 经典嘀：原版 880Hz 正弦单音
        tail = scheduleReplyTone(ctx, master, { freq: 880, type: "sine", at: 0, attack: 0.02, decay: 0.48, peak: 0.08 });
        break;
    }
    window.setTimeout(() => void ctx.close().catch(() => {}), Math.max(800, Math.ceil(tail * 1000) + 300));
  } catch {
    // ignore
  }
}

function handleNotificationOpenTarget(target: NotificationClickTarget): void {
  if (!target) return;
  if (state.modal.kind !== "none") void setModal({ kind: "none" });
  if (target.kind === "group" && target.groupId) {
    selectGroup(target.groupId);
    return;
  }
  if ((target.kind === "direct" || target.kind === "alert") && target.providerId && target.accountUuid) {
    void switchToAccount(target.providerId, target.accountUuid);
  }
}

// ---------- init ----------
let initialized = false;
let initPromise: Promise<void> | null = null;

export function initApp(): Promise<void> {
  if (initPromise) return initPromise;
  initPromise = (async () => {
    if (initialized) return;
    initialized = true;
    applyTheme(state.theme, true);
    installPrimedListeners();
    try {
      const snap = await api.getManagerState();
      acceptSnapshot(snap, true);
    } catch (err) {
      setState({ bootError: String(err) });
    }
  })();
  return initPromise;
}

let listenersPrimed = false;
// v32.2 memory/perf: `manager-state-changed` carries the FULL snapshot (all chat histories). During
// streaming / quota sync / cookie sync the backend can emit several per second; instead of parsing
// and re-rendering for each one, coalesce them into a ~100ms window (always keeping the NEWEST
// stateVersion — nothing newer is ever dropped, and explicit flushes accept immediately).
let pendingEventSnap: ManagerSnapshot | null = null;
let eventSnapTimer: number | null = null;
const SNAPSHOT_COALESCE_MS = 100;

function flushPendingEventSnapshot(): void {
  eventSnapTimer = null;
  const pending = pendingEventSnap;
  pendingEventSnap = null;
  if (pending) acceptSnapshot(pending);
}

function queueEventSnapshot(snap: ManagerSnapshot | null | undefined): void {
  if (!snap) return;
  if (
    pendingEventSnap &&
    typeof pendingEventSnap.stateVersion === "number" &&
    typeof snap.stateVersion === "number" &&
    snap.stateVersion < pendingEventSnap.stateVersion
  ) {
    return; // older than what is already queued — never let it overwrite newer state
  }
  pendingEventSnap = snap;
  if (eventSnapTimer === null) {
    eventSnapTimer = window.setTimeout(flushPendingEventSnapshot, SNAPSHOT_COALESCE_MS);
  }
}

function installPrimedListeners(): void {
  if (listenersPrimed) return;
  listenersPrimed = true;
  void onEvent("manager-state-changed", (snap) => {
    queueEventSnapshot(snap);
  }).catch(() => {});
  void onEvent("manager-stream-text", ([key, id, content]) => {
    handleStreamText(key, id, content);
  }).catch(() => {});
  void onEvent("fp-layout-resync", () => {
    window.dispatchEvent(new CustomEvent("commandroom:fp-resync"));
  }).catch(() => {});
  void onEvent("notification-open-target", (t) => handleNotificationOpenTarget(t)).catch(() => {});
  void onEvent("ai-reply-notify", (payload: AiReplyNotificationPayload) => {
    const snap = state.snapshot;
    // v36.2：「本地消息提醒」开关关闭时不再触发任何前端提醒/声音/震动。
    if (snap?.settings.localReplyNotifyEnabled === false) return;
    if (!snap?.settings.replyNotificationEnabled) return;
    if (payload.playSound !== false && snap.settings.replySoundEnabled) playReplyChime();
  }).catch(() => {});
}

export function isSameAccountKey(a: AccountKey | null | undefined, providerId: string, uuid: string): boolean {
  return Boolean(a && a.providerId === providerId && a.uuid === uuid);
}

export function providerSupportsAccountProxy(providerId: string, state?: ManagerSnapshot | null): boolean {
  return !isCustomProviderId(providerId, state);
}
