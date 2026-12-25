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
}

function fpWaitingKindOf(snap: ManagerSnapshot, acc: AccountRecord): string | null {
  if (snap.platform !== "windows") return null;
  if (acc.providerId === "cue" && snap.cueBrowserWaitingUuid === acc.uuid) return "cue";
  if (acc.providerId === "hark" && snap.harkBrowserWaitingUuid === acc.uuid) return "hark";
  if (acc.providerId === "dot" && snap.dotBrowserWaitingUuid === acc.uuid) return "dot";
  if (acc.providerId === "gemini" && snap.geminiBrowserWaitingUuid === acc.uuid) return "gemini";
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

/** v32.2: clamp a DOM rect into the current viewport (CSS px, integer) — never report negative/overflowing rects. */
function clampRectToViewport(rect: DOMRect, vw: number, vh: number): { x: number; y: number; width: number; height: number } | null {
  if (!(vw > 1) || !(vh > 1) || !Number.isFinite(rect.left) || !Number.isFinite(rect.top)) return null;
  const x0 = Math.max(0, Math.min(vw, r(rect.left)));
  const y0 = Math.max(0, Math.min(vh, r(rect.top)));
  const x1 = Math.max(0, Math.min(vw, r(rect.right)));
  const y1 = Math.max(0, Math.min(vh, r(rect.bottom)));
  const width = x1 - x0;
  const height = y1 - y0;
  if (width <= 1 || height <= 1) return null;
  return { x: x0, y: y0, width, height };
}

function parseSlotKey(key: string): { providerId: string; uuid: string } | null {
  const idx = key.indexOf(":");
  if (idx <= 0) return null;
  const providerId = key.slice(0, idx).trim();
  const uuid = key.slice(idx + 1).trim();
  if (!providerId || !uuid) return null;
  return { providerId, uuid };
}
export { parseSlotKey as parseFpSlotKey };

function pushSplit(ctx: FpSyncContext): void {
  splitRaf = null;
  if (ctx.platform !== "windows") return;
  const vw = Number.isFinite(window.innerWidth) ? window.innerWidth : 0;
  const vh = Number.isFinite(window.innerHeight) ? window.innerHeight : 0;
  const blocked = ctx.modalActive || ctx.view !== "chats";
  const pickerSlot = ctx.splitMode > 1 && ctx.pickerSlot >= 0 ? ctx.pickerSlot : -1;
  let singleSlot: { uuid: string; x: number; y: number; width: number; height: number } | null = null;
  const slots: Array<{ uuid: string; x: number; y: number; width: number; height: number }> = [];
  const rectParts: string[] = [];
  const pinnedUuids: string[] = [];
  if (ctx.splitMode > 1 && !ctx.groupsView) {
    for (let i = 0; i < ctx.splitMode; i += 1) {
      const parsed = parseSlotKey(ctx.splitSlots[i] || "");
      if (parsed) pinnedUuids.push(parsed.uuid);
    }
  } else if (!ctx.groupsView && ctx.activeAccount) {
    pinnedUuids.push(ctx.activeAccount.uuid);
  }
  if (!blocked && !ctx.groupsView) {
    if (ctx.splitMode > 1) {
      const holes = document.querySelectorAll<HTMLElement>("[data-fp-slot-hole]");
      holes.forEach((el) => {
        const idx = Number(el.dataset.fpSlotHole);
        if (idx === pickerSlot) return;
        const parsed = parseSlotKey(ctx.splitSlots[idx] || "");
        if (!parsed) return;
        const r2 = el.getBoundingClientRect();
        // v32.2：把上报矩形夹进当前视口，绝不把越界坐标/尺寸交给后端贴靠。
        const rr = clampRectToViewport(r2, vw, vh);
        if (rr) {
          // v32.2 防御：分屏格网页区必须严格位于本格 .split-cell-bar 之下（绝不盖住格头）。
          const bar = el.closest(".split-cell")?.querySelector<HTMLElement>(":scope > .split-cell-bar");
          const barBottom = bar ? Math.ceil(bar.getBoundingClientRect().bottom) : 0;
          if (barBottom > rr.y) {
            const bottom = rr.y + rr.height;
            if (bottom - barBottom > 1) {
              rr.y = barBottom;
              rr.height = bottom - barBottom;
            }
          }
          slots.push({ uuid: parsed.uuid, ...rr });
          rectParts.push(`${parsed.uuid}:${rr.x},${rr.y},${rr.width},${rr.height}`);
        }
      });
    } else if (ctx.activeAccount) {
      const holeEl = document.querySelector<HTMLElement>(".fp-single-hole");
      if (holeEl) {
        const r2 = holeEl.getBoundingClientRect();
        const rr = clampRectToViewport(r2, vw, vh);
        if (rr) {
          // v32.2 防御：单窗网页区必须严格从 .pane-header 底边以下开始（绝不盖住顶栏）。
          const hdr = holeEl.parentElement?.querySelector<HTMLElement>(":scope > .pane-header");
          const hdrBottom = hdr ? Math.ceil(hdr.getBoundingClientRect().bottom) : 0;
          if (hdrBottom > rr.y) {
            const bottom = rr.y + rr.height;
            if (bottom - hdrBottom > 1) {
              rr.y = hdrBottom;
              rr.height = bottom - hdrBottom;
            }
          }
          singleSlot = { uuid: ctx.activeAccount.uuid, ...rr };
        }
      }
    }
  }
  const singlePart = singleSlot
    ? `${singleSlot.uuid}:${singleSlot.x},${singleSlot.y},${singleSlot.width},${singleSlot.height}`
    : "none";
  const key = `${ctx.splitMode}|${ctx.stageKind}|${ctx.detailDrawerOpen ? "drawer" : "nodrawer"}|${ctx.activeGroupId ?? ""}|${blocked ? "blocked" : "open"}|${ctx.groupsView ? "g" : "a"}|${pickerSlot}|${ctx.showDock ? "dock" : "nodock"}|${r(vw)}|${r(vh)}|${singlePart}|${pinnedUuids.join(",")}|${rectParts.join(";")}`;
  if (lastSplitKey === key) return;
  lastSplitKey = key;
  void setFpSplitLayout({
    mode: ctx.splitMode,
    viewW: vw,
    viewH: vh,
    slots,
    pinnedUuids,
    singleUuid: singleSlot ? singleSlot.uuid : null,
    singleX: singleSlot ? singleSlot.x : null,
    singleY: singleSlot ? singleSlot.y : null,
    singleWidth: singleSlot ? singleSlot.width : null,
    singleHeight: singleSlot ? singleSlot.height : null,
  }).catch(() => {});
}

function pushPane(ctx: FpSyncContext): void {
  paneRaf = null;
  if (ctx.platform !== "windows" && ctx.platform !== "macos" && ctx.platform !== "linux") return;
  const vw = Number.isFinite(window.innerWidth) ? window.innerWidth : 0;
  const vh = Number.isFinite(window.innerHeight) ? window.innerHeight : 0;
  const holeEl = document.querySelector<HTMLElement>(".fp-single-hole");
  const holeRect = holeEl ? holeEl.getBoundingClientRect() : null;
  const measured = Boolean(holeRect && holeRect.width > 1 && holeRect.height > 1 && vw > 0 && vh > 0);
  const stageRect = document.querySelector<HTMLElement>(".stage")?.getBoundingClientRect() ?? null;
  const clamp01 = (v: number, max: number) => Math.max(0, Math.min(Math.max(0, max), v));
  // v32.2：左/上取 ceil、右/下内缩取 ceil，保证原生面板始终严格落在 hole 内（绝不向顶栏/边框外溢）。
  const width = measured ? clamp01(Math.ceil(holeRect!.left), vw) : stageRect ? Math.max(0, Math.min(vw, r(stageRect.left + 1))) : 0;
  const topOffset = measured ? clamp01(Math.ceil(holeRect!.top), vh) : stageRect ? Math.max(0, Math.min(vh, r(stageRect.top))) : 0;
  const rightInset = measured ? clamp01(Math.ceil(vw - holeRect!.right), vw) : stageRect ? clamp01(r(vw - stageRect.right + 1), vw) : 0;
  const bottomInset = measured ? clamp01(Math.ceil(vh - holeRect!.bottom), vh) : stageRect ? clamp01(r(vh - stageRect.bottom + 1), vh) : 0;
  const key = `${ctx.stageKind}|${ctx.detailDrawerOpen ? "drawer" : "nodrawer"}|${measured ? "hole" : "stage"}|${width}|${topOffset}|${rightInset}|${bottomInset}|${r(vw)}|${r(vh)}`;
  if (lastPaneKey === key) return;
  lastPaneKey = key;
  void setDesktopLeftPaneWidth({
    width,
    topOffset,
    rightInset,
    bottomInset,
    viewportWidth: vw > 0 ? vw : undefined,
    viewportHeight: vh > 0 ? vh : undefined,
    measuredViewport: measured,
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
  ".chat-scroll",
  ".drawer-body",
].join(", ");

/** v32.1: empty chrome areas that can grab & move the whole window. */
const DRAG_REGION_SELECTOR = [
  ".wx-drag-region",
  "[data-wx-drag]",
  ".titlebar",
  ".pane-header",
  ".cue-bar",
  ".split-cell-bar",
  ".sb-header",
  ".stage-empty",
  ".dock",
  ".workspace",
].join(", ");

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

  // 4-edge + corner resize (capture phase so buttons / text underneath never swallow the edge press).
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
      void windowControl("start_resize", dir).catch(resizeFail);
    },
    true
  );
  window.addEventListener(
    "mousemove",
    (ev) => {
      if (currentRuntimePlatform() !== "windows") return;
      if (overlayOpen()) return;
      const c = cursorFor(hit(ev.clientX, ev.clientY));
      if (document.body.style.cursor !== c) document.body.style.cursor = c;
    },
    true
  );
  // v32.2: never leave a stuck resize cursor after leaving the window / losing focus.
  const clearEdgeCursor = () => {
    if (document.body.style.cursor && document.body.style.cursor.endsWith("-resize")) {
      document.body.style.cursor = "";
    }
  };
  window.addEventListener("blur", clearEdgeCursor);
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
