import {
  setDesktopLeftPaneWidth,
  setFpAuthView,
  setFpSplitLayout,
  windowControl,
} from "./ipc";
import { getState, type AppState } from "./store";
import { usesNativeDirectStage } from "./quota";
import type { AccountRecord, ManagerSnapshot } from "../types";

/** v32.1: which kind of stage the right side is currently showing (drives native pane attach). */
export type FpStageKind = "web" | "proto" | "auth" | "group" | "split" | "empty";

export interface FpSyncContext {
  platform: string;
  modalActive: boolean;
  view: string;
  splitMode: number;
  splitSlots: string[];
  groupsView: boolean;
  activeAccount: { providerId: string; uuid: string } | null;
  /** v32.1: web / proto / auth / group / split / empty — switching 协议 ↔ 网页 on the same account changes this. */
  stageKind: FpStageKind;
  /** v32.1: which provider's auth wait is showing (cue / hark / dot / gemini), null otherwise. */
  waitingKind: string | null;
  /** v32.1: detail drawer width changes .fp-single-hole geometry without resizing .workspace. */
  detailDrawerOpen: boolean;
  /** v32.1: active group chat id (null when viewing an account). */
  activeGroupId: string | null;
  pickerSlot: number;
  showDock: boolean;
  /** v33.0：单屏顶栏 × 已把右侧舞台清空（空白画布）——不再把当前账号当作在屏活跃。 */
  stageCleared: boolean;
  /** v33.2：左侧账号栏宽度（px，折叠时为 0）——宽度/折叠变化要重推左侧原生窗几何与分屏。 */
  sidebarWidth: number;
  sidebarCollapsed: boolean;
}

function fpWaitingKindOf(snap: ManagerSnapshot, acc: AccountRecord): string | null {
  if (snap.platform !== "windows") return null;
  if (acc.providerId === "cue" && snap.cueBrowserWaitingUuid === acc.uuid) return "cue";
  if (acc.providerId === "hark" && snap.harkBrowserWaitingUuid === acc.uuid) return "hark";
  if (acc.providerId === "dot" && snap.dotBrowserWaitingUuid === acc.uuid) return "dot";
  if (acc.providerId === "gemini" && snap.geminiBrowserWaitingUuid === acc.uuid) return "gemini";
  if (acc.providerId === "pickle" && snap.pickleBrowserWaitingUuid === acc.uuid) return "pickle";
  return null;
}

export function fpStageKindOf(snap: ManagerSnapshot | null, splitMode: number): FpStageKind {
  if (!snap) return "empty";
  if (snap.platform === "windows" && splitMode > 1 && !snap.activeGroupId) return "split";
  if (snap.activeGroupId) return "group";
  const active = snap.activeAccount;
  const acc = active ? snap.accounts.find((a) => a.providerId === active.providerId && a.uuid === active.uuid) : undefined;
  if (!acc) return "empty";
  if (fpWaitingKindOf(snap, acc)) return "auth";
  if (usesNativeDirectStage(acc, snap.platform)) return "proto";
  return "web";
}

export function buildFpSyncContext(s: AppState): FpSyncContext {
  const snap = s.snapshot;
  const active = snap?.activeAccount ?? null;
  const acc = snap && active ? snap.accounts.find((a) => a.providerId === active.providerId && a.uuid === active.uuid) : undefined;
  const stageKind = fpStageKindOf(snap, s.splitMode);
  return {
    platform: snap?.platform ?? "",
    modalActive: s.modal.kind !== "none",
    view: "chats",
    splitMode: s.splitMode,
    splitSlots: s.splitSlots,
    groupsView: Boolean(snap?.activeGroupId),
    activeAccount: active ? { providerId: active.providerId, uuid: active.uuid } : null,
    stageKind,
    waitingKind: snap && acc && stageKind === "auth" ? fpWaitingKindOf(snap, acc) : null,
    detailDrawerOpen: s.detailDrawerOpen,
    activeGroupId: snap?.activeGroupId ?? null,
    pickerSlot: s.splitPickerSlot,
    showDock: s.showDock,
    stageCleared: s.stageCleared,
    sidebarWidth: s.sidebarCollapsed ? 0 : s.sidebarWidth,
    sidebarCollapsed: s.sidebarCollapsed,
  };
}

export function fpCtxEqual(a: FpSyncContext, b: FpSyncContext): boolean {
  return (
    a.platform === b.platform &&
    a.modalActive === b.modalActive &&
    a.view === b.view &&
    a.splitMode === b.splitMode &&
    a.groupsView === b.groupsView &&
    a.pickerSlot === b.pickerSlot &&
    a.showDock === b.showDock &&
    a.stageKind === b.stageKind &&
    a.waitingKind === b.waitingKind &&
    a.detailDrawerOpen === b.detailDrawerOpen &&
    a.activeGroupId === b.activeGroupId &&
    a.stageCleared === b.stageCleared &&
    a.sidebarWidth === b.sidebarWidth &&
    a.sidebarCollapsed === b.sidebarCollapsed &&
    a.splitSlots.join("|") === b.splitSlots.join("|") &&
    a.activeAccount?.providerId === b.activeAccount?.providerId &&
    a.activeAccount?.uuid === b.activeAccount?.uuid
  );
}

/** v32.1: build a context from the latest store state (for components that mounted/resized). */
export function currentFpSyncContext(): FpSyncContext {
  return buildFpSyncContext(getState());
}

/** v32.1: rAF-throttled resync using the latest store state. */
export function resyncCurrentFp(): void {
  syncFpLayoutNow(currentFpSyncContext());
}

/** v32.1: clear dedupe keys and re-measure / re-push every hole rect immediately. */
export function forceResyncCurrentFp(): void {
  forceFpLayoutResync(currentFpSyncContext());
}

let lastSplitKey = "";
let lastPaneKey = "";
let lastAuthKeys = new Map<string, string>();
let splitRaf: number | null = null;
let paneRaf: number | null = null;
let pendingCtx: FpSyncContext | null = null;
let lastCtx: FpSyncContext | null = null;
const r = (v: number) => Math.round(v);

function parseSlotKey(key: string): { providerId: string; uuid: string } | null {
  const idx = key.indexOf(":");
  if (idx <= 0) return null;
  const providerId = key.slice(0, idx).trim();
  const uuid = key.slice(idx + 1).trim();
  if (!providerId || !uuid) return null;
  return { providerId, uuid };
}
export { parseSlotKey as parseFpSlotKey };

/**
 * v32.3 路线B：所有指纹网页账号都跑在独立原生 Moltskin 159 浏览器窗口里（AdsPower / BitBrowser 风格）。
 * 前端不再上报任何贴靠裁剪洞（.fp-single-hole / [data-fp-slot-hole]）几何：Chrome 窗口永远不被隐藏、
 * 裁剪、或被塞到 Helm 底下。这里只同步布局模式（用于底板 WebView2 的显隐）与舞台上活跃账号名单
 * （供「优化后台」跳过）。
 */
function pushSplit(ctx: FpSyncContext): void {
  splitRaf = null;
  if (ctx.platform !== "windows") return;
  const vw = Number.isFinite(window.innerWidth) ? window.innerWidth : 0;
  const vh = Number.isFinite(window.innerHeight) ? window.innerHeight : 0;
  const pinnedUuids: string[] = [];
  if (!ctx.stageCleared) {
    if (ctx.splitMode > 1 && !ctx.groupsView) {
      for (let i = 0; i < ctx.splitMode; i += 1) {
        const parsed = parseSlotKey(ctx.splitSlots[i] || "");
        if (parsed) pinnedUuids.push(parsed.uuid);
      }
    } else if (!ctx.groupsView && ctx.activeAccount) {
      pinnedUuids.push(ctx.activeAccount.uuid);
    }
  }
  const key = `${ctx.splitMode}|${ctx.stageKind}|${ctx.stageCleared ? "cleared" : "shown"}|${ctx.detailDrawerOpen ? "drawer" : "nodrawer"}|${ctx.activeGroupId ?? ""}|${ctx.groupsView ? "g" : "a"}|${ctx.showDock ? "dock" : "nodock"}|${r(vw)}|${r(vh)}|${pinnedUuids.join(",")}`;
  if (lastSplitKey === key) return;
  lastSplitKey = key;
  void setFpSplitLayout({
    mode: ctx.splitMode,
    viewW: vw,
    viewH: vh,
    slots: [],
    pinnedUuids,
    singleUuid: null,
    singleX: null,
    singleY: null,
    singleWidth: null,
    singleHeight: null,
  }).catch(() => {});
}

function pushPane(ctx: FpSyncContext): void {
  paneRaf = null;
  if (ctx.platform !== "windows" && ctx.platform !== "macos" && ctx.platform !== "linux") return;
  const vw = Number.isFinite(window.innerWidth) ? window.innerWidth : 0;
  const vh = Number.isFinite(window.innerHeight) ? window.innerHeight : 0;
  // v39.7.5：路线 B 后舞台没有 .fp-single-hole 洞口时直接跳过——绝不再发无意义的贴靠几何 IPC。
  const holeEl = document.querySelector<HTMLElement>(".fp-single-hole");
  if (!holeEl) return;
  const holeRect = holeEl.getBoundingClientRect();
  if (!(holeRect.width > 1 && holeRect.height > 1 && vw > 0 && vh > 0)) return;
  const clamp01 = (v: number, max: number) => Math.max(0, Math.min(Math.max(0, max), v));
  // v32.2：左/上取 ceil、右/下内缩取 ceil，保证原生面板始终严格落在 hole 内（绝不向顶栏/边框外溢）。
  const width = clamp01(Math.ceil(holeRect.left), vw);
  const topOffset = clamp01(Math.ceil(holeRect.top), vh);
  const rightInset = clamp01(Math.ceil(vw - holeRect.right), vw);
  const bottomInset = clamp01(Math.ceil(vh - holeRect.bottom), vh);
  const key = `${ctx.stageKind}|${ctx.detailDrawerOpen ? "drawer" : "nodrawer"}|hole|${width}|${topOffset}|${rightInset}|${bottomInset}|${r(vw)}|${r(vh)}`;
  if (lastPaneKey === key) return;
  lastPaneKey = key;
  void setDesktopLeftPaneWidth({
    width,
    topOffset,
    rightInset,
    bottomInset,
    viewportWidth: vw > 0 ? vw : undefined,
    viewportHeight: vh > 0 ? vh : undefined,
    measuredViewport: true,
  }).catch(() => {});
}

function pushAuth(ctx: FpSyncContext): void {
  if (ctx.platform !== "windows") return;
  const vw = Number.isFinite(window.innerWidth) ? window.innerWidth : 0;
  const vh = Number.isFinite(window.innerHeight) ? window.innerHeight : 0;
  const blocked = ctx.modalActive || ctx.view !== "chats";
  const seen = new Set<string>();
  const holes = blocked ? [] : Array.from(document.querySelectorAll<HTMLElement>(".fp-auth-hole[data-fp-auth-uuid]"));
  for (const hole of holes) {
    const uuid = hole.dataset.fpAuthUuid || "";
    if (!uuid || seen.has(uuid)) continue;
    const r2 = hole.getBoundingClientRect();
    seen.add(uuid);
    if (r2.width <= 1 || r2.height <= 1 || vw <= 1 || vh <= 1) continue;
    const key = `${ctx.stageKind}|${ctx.waitingKind ?? ""}|${r(r2.left)},${r(r2.top)},${r(r2.width)},${r(r2.height)}|${r(vw)}x${r(vh)}`;
    if (lastAuthKeys.get(uuid) === key) continue;
    lastAuthKeys.set(uuid, key);
    void setFpAuthView({
      uuid,
      visible: true,
      x: r(r2.left),
      y: r(r2.top),
      width: r(r2.width),
      height: r(r2.height),
      viewW: r(vw),
      viewH: r(vh),
    }).catch(() => {});
  }
  for (const uuid of Array.from(lastAuthKeys.keys())) {
    if (!seen.has(uuid)) {
      lastAuthKeys.delete(uuid);
      void setFpAuthView({ uuid, visible: false }).catch(() => {});
    }
  }
}

export function syncFpLayoutNow(ctx: FpSyncContext): void {
  pendingCtx = ctx;
  lastCtx = ctx;
  if (ctx.platform !== "windows" && ctx.platform !== "macos" && ctx.platform !== "linux") return;
  // v39.7.5：路线 B 舞台不再有内嵌网页洞口（.fp-single-hole / .fp-auth-hole）——没洞就不用贴靠任何原生窗，
  // 直接清零去重 key（保证下次真出现洞口时立即重推），不发 IPC、不排 rAF，彻底消除无效 IPC 风暴。
  if (!hasFpDockHole()) {
    lastSplitKey = "";
    lastPaneKey = "";
    if (lastAuthKeys.size > 0) lastAuthKeys = new Map();
    return;
  }
  if (splitRaf !== null) cancelAnimationFrame(splitRaf);
  if (paneRaf !== null) cancelAnimationFrame(paneRaf);
  splitRaf = requestAnimationFrame(() => {
    if (pendingCtx) {
      pushSplit(pendingCtx);
      pushAuth(pendingCtx);
    }
  });
  paneRaf = requestAnimationFrame(() => {
    if (pendingCtx) pushPane(pendingCtx);
  });
}

/** v39.7.5：当前页面是否存在可见的内嵌网页洞口（.fp-single-hole / .fp-auth-hole）。 */
export function hasFpDockHole(): boolean {
  if (typeof document === "undefined") return false;
  return Boolean(document.querySelector(".fp-single-hole, .fp-auth-hole"));
}

/** Synchronously hide all docked native panes before a modal/overlay paints over them (prevents flashing). */
export function hideFpForOverlayNow(ctx?: FpSyncContext | null): void {
  const base = ctx ?? lastCtx;
  if (!base) return;
  const blocked: FpSyncContext = { ...base, modalActive: true };
  lastCtx = blocked;
  pendingCtx = blocked;
  if (splitRaf !== null) {
    cancelAnimationFrame(splitRaf);
    splitRaf = null;
  }
  pushSplit(blocked);
  pushAuth(blocked);
}

export function currentFpCtx(): FpSyncContext | null {
  return pendingCtx ?? lastCtx;
}

export function forceFpLayoutResync(ctx: FpSyncContext): void {
  lastSplitKey = "";
  lastPaneKey = "";
  lastAuthKeys = new Map();
  syncFpLayoutNow(ctx);
}

// ---------- window edge resize + drag region (frameless Windows window) ----------
let windowRuntimeInstalled = false;

/** v32.1: live platform (store snapshot first — same source as v31.17 — with dataset fallback). */
function currentRuntimePlatform(): string {
  return getState().snapshot?.platform || document.documentElement.dataset.platform || "";
}

/** v32.1: any interactive / text area — never start a window drag from these. */
const NO_DRAG_SELECTOR = [
  "button",
  "a",
  "input",
  "textarea",
  "select",
  "option",
  "label",
  "[role='button']",
  "[role='menu']",
  "[role='group']",
  "[role='tab']",
  "[role='tablist']",
  "[role='switch']",
  "[role='dialog']",
  "[contenteditable='true']",
  ".mac-seg",
  ".dock-item",
  ".dock-more-menu",
  ".app-toast",
  ".sb-row",
  ".account-row",
  ".msg-bubble",
  ".composer",
  ".topics-popover",
  ".split-picker",
  // v33.0：分屏格头拖动 = 格与格互换账号/位置（SplitLayout 自己的指针手势），绝不再被窗口拖动抢走。
  ".split-cell-bar",
  ".chat-scroll",
  ".drawer-body",
  // v39.1：顶栏右侧（分屏切换 / 主题 / 窗口按钮）不触发窗口拖动，只留顶栏空白区可拖。
  ".titlebar-right",
  ".titlebar-split-seg",
  ".win-controls",
].join(", ");

/**
 * v39.1：只允许顶栏（TitleBar）空白区域拖动窗口。
 * 之前 .workspace / .pane-header / .stage-empty 等整片区域都在拖拽区里，导致右屏聊天正文、
 * 侧栏、设置页里一按左键就被 start_dragging 抢走，无法划选复制文字。
 * 现在窗口拖动只认 .titlebar（且避开交互元素与 .titlebar-right）。
 *
 * v39.2：双击最大化/还原同样只允许在顶栏空白区域（留白条 / 左侧 Logo 与 Helm 标题）触发，
 * 右屏聊天正文、弹窗、侧栏正文、设置页、分屏格头等任何其它区域双击（选单词）绝不触发窗口缩放/最大化。
 */
const DRAG_REGION_SELECTOR = ".titlebar";
/** v39.2：顶栏内真正属于「空白区域」的节点（不含右侧窗口按钮 / 分段控件 / 任何按钮、输入框）。 */
const TITLEBAR_BLANK_SELECTOR = ".titlebar-drag-space, .titlebar-left";

/** v39.2：只有顶栏空白区域才算窗口拖动/双击最大化的合法目标（其余一切区域一律拒绝）。 */
export function isTitlebarBlankTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const bar = target.closest(DRAG_REGION_SELECTOR);
  if (!bar) return false;
  if (target.closest(NO_DRAG_SELECTOR)) return false;
  // 仅认顶栏空白：留白条 / 左侧 Logo+标题区，或顶栏自身的间隙；.titlebar-right 等控件区一律不算。
  if (target === bar) return true;
  const blank = target.closest(TITLEBAR_BLANK_SELECTOR);
  return Boolean(blank && bar.contains(blank));
}

export function installWindowRuntime(): void {
  if (windowRuntimeInstalled) return;
  windowRuntimeInstalled = true;
  const EDGE = 8;
  const hit = (x: number, y: number): string => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    if (vw < 50 || vh < 50) return "";
    const left = x <= EDGE;
    const right = x >= vw - EDGE;
    const top = y <= EDGE;
    const bottom = y >= vh - EDGE;
    if (top && left) return "nw";
    if (top && right) return "ne";
    if (bottom && left) return "sw";
    if (bottom && right) return "se";
    if (top) return "n";
    if (bottom) return "s";
    if (left) return "w";
    if (right) return "e";
    return "";
  };
  const cursorFor = (dir: string): string => {
    switch (dir) {
      case "n":
      case "s":
        return "ns-resize";
      case "e":
      case "w":
        return "ew-resize";
      case "ne":
      case "sw":
        return "nesw-resize";
      case "nw":
      case "se":
        return "nwse-resize";
      default:
        return "";
    }
  };
  const overlayOpen = (): boolean => getState().modal.kind !== "none" || Boolean(document.querySelector(".modal-scrim"));
  const resizeFail = (err: unknown) => console.warn("[helm] window resize failed:", err);
  const dragFail = (err: unknown) => console.warn("[helm] window drag failed:", err);

  // v32.3: custom 4-edge/corner resize loop (the frameless window has no WS_THICKFRAME, so Windows ignores
  // WM_NCLBUTTONDOWN(HT*) sizing requests). mousedown on an edge -> resize_begin (Rust snapshots window rect
  // + cursor); every mousemove -> resize_step (Rust SetWindowPos from cursor delta); mouseup/blur -> resize_end.
  let resizingDir: string | null = null;
  const endResize = () => {
    if (!resizingDir) return;
    resizingDir = null;
    document.body.style.cursor = "";
    void windowControl("resize_end", null).catch(resizeFail);
  };

  window.addEventListener(
    "mousedown",
    (ev) => {
      if (currentRuntimePlatform() !== "windows") return;
      if (ev.button !== 0) return;
      if (overlayOpen()) return;
      const dir = hit(ev.clientX, ev.clientY);
      if (!dir) return;
      ev.preventDefault();
      ev.stopPropagation();
      ev.stopImmediatePropagation();
      resizingDir = dir;
      document.body.style.cursor = cursorFor(dir);
      void windowControl("resize_begin", dir).catch((err) => {
        resizingDir = null;
        resizeFail(err);
      });
    },
    true
  );
  window.addEventListener(
    "mousemove",
    (ev) => {
      if (currentRuntimePlatform() !== "windows") return;
      if (resizingDir) {
        ev.preventDefault();
        void windowControl("resize_step", null).catch(resizeFail);
        return;
      }
      if (overlayOpen()) return;
      const c = cursorFor(hit(ev.clientX, ev.clientY));
      if (document.body.style.cursor !== c) document.body.style.cursor = c;
    },
    true
  );
  window.addEventListener("mouseup", () => endResize(), true);
  window.addEventListener("pointercancel", () => endResize(), true);
  // v32.2: never leave a stuck resize cursor after leaving the window / losing focus.
  const clearEdgeCursor = () => {
    if (document.body.style.cursor && document.body.style.cursor.endsWith("-resize")) {
      document.body.style.cursor = "";
    }
  };
  window.addEventListener("blur", () => {
    endResize();
    clearEdgeCursor();
  });
  document.addEventListener("mouseleave", clearEdgeCursor);

  // Drag ANY empty chrome area: titlebar, pane headers, split bars, cue bar, sidebar header,
  // blank stage canvas, dock gaps / bottom strip. Interactive controls & text areas are excluded.
  document.addEventListener("mousedown", (ev) => {
    const platform = currentRuntimePlatform();
    if (platform !== "windows" && platform !== "macos" && platform !== "linux") return;
    if (ev.button !== 0) return;
    if (overlayOpen()) return;
    const target = ev.target as Element | null;
    if (!target) return;
    if (target.closest(NO_DRAG_SELECTOR)) return;
    const region = target.closest(DRAG_REGION_SELECTOR);
    if (!region) return;
    // v39.2：只有顶栏空白区域才允许拖动 / 双击最大化（按钮、标签页、输入框、右侧控件区一律不触发）
    if (!isTitlebarBlankTarget(target)) return;
    // Top 6px is the resize strip (natively handled by tao WM_NCHITTEST on Windows).
    if (ev.clientY <= 6) return;
    ev.preventDefault();
    if (ev.detail === 2) {
      void windowControl("toggle_maximize", null).catch(dragFail);
    } else {
      // v32.2: tell in-page drag gesture handlers (e.g. split-cell header slot swap) to cancel —
      // the OS move loop takes over from here and no reliable pointerup will arrive.
      window.dispatchEvent(new CustomEvent("commandroom:window-drag-start"));
      void windowControl("start_dragging", null).catch(dragFail);
    }
  });
}
