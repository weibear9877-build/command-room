import {
  setDesktopLeftPaneWidth,
  setFpAuthView,
  setFpSplitLayout,
  windowControl,
} from "./ipc";

export interface FpSyncContext {
  platform: string;
  modalActive: boolean;
  view: string;
  splitMode: number;
  splitSlots: string[];
  groupsView: boolean;
  activeAccount: { providerId: string; uuid: string } | null;
  pickerSlot: number;
  showDock: boolean;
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
        if (r2.width > 1 && r2.height > 1) {
          const rr = { x: r(r2.left), y: r(r2.top), width: r(r2.width), height: r(r2.height) };
          slots.push({ uuid: parsed.uuid, ...rr });
          rectParts.push(`${parsed.uuid}:${rr.x},${rr.y},${rr.width},${rr.height}`);
        }
      });
    } else if (ctx.activeAccount) {
      const holeEl = document.querySelector<HTMLElement>(".fp-single-hole");
      if (holeEl) {
        const r2 = holeEl.getBoundingClientRect();
        if (r2.width > 1 && r2.height > 1) {
          singleSlot = { uuid: ctx.activeAccount.uuid, x: r(r2.left), y: r(r2.top), width: r(r2.width), height: r(r2.height) };
        }
      }
    }
  }
  const singlePart = singleSlot
    ? `${singleSlot.uuid}:${singleSlot.x},${singleSlot.y},${singleSlot.width},${singleSlot.height}`
    : "none";
  const key = `${ctx.splitMode}|${blocked ? "blocked" : "open"}|${ctx.groupsView ? "g" : "a"}|${pickerSlot}|${ctx.showDock ? "dock" : "nodock"}|${r(vw)}|${r(vh)}|${singlePart}|${pinnedUuids.join(",")}|${rectParts.join(";")}`;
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
  const width = measured ? r(holeRect!.left) : stageRect ? r(stageRect.left + 1) : 0;
  const topOffset = measured ? r(holeRect!.top) : stageRect ? r(stageRect.top) : 0;
  const rightInset = measured ? r(vw - holeRect!.right) : stageRect ? r(vw - stageRect.right + 1) : 0;
  const bottomInset = measured ? r(vh - holeRect!.bottom) : stageRect ? r(vh - stageRect.bottom + 1) : 0;
  const key = `${measured ? "hole" : "stage"}|${width}|${topOffset}|${rightInset}|${bottomInset}|${r(vw)}|${r(vh)}`;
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
    const key = `${r(r2.left)},${r(r2.top)},${r(r2.width)},${r(r2.height)}|${r(vw)}x${r(vh)}`;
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

export function installWindowRuntime(): void {
  if (windowRuntimeInstalled) return;
  windowRuntimeInstalled = true;
  const EDGE = 6;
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
  window.addEventListener(
    "mousedown",
    (ev) => {
      if (document.documentElement.dataset.platform !== "windows") return;
      if (ev.button !== 0) return;
      if (document.querySelector(".modal-scrim")) return;
      const dir = hit(ev.clientX, ev.clientY);
      if (!dir) return;
      ev.preventDefault();
      ev.stopPropagation();
      ev.stopImmediatePropagation();
      void windowControl("start_resize", dir).catch(() => {});
    },
    true
  );
  window.addEventListener(
    "mousemove",
    (ev) => {
      if (document.documentElement.dataset.platform !== "windows") return;
      if (document.querySelector(".modal-scrim")) return;
      const c = cursorFor(hit(ev.clientX, ev.clientY));
      if (document.body.style.cursor !== c) document.body.style.cursor = c;
    },
    true
  );

  const INTERACTIVE =
    "button, a, input, textarea, select, option, [role='button'], [role='menu'], [role='group'], [contenteditable='true']";
  document.addEventListener("mousedown", (ev) => {
    const platform = document.documentElement.dataset.platform;
    if (platform !== "windows" && platform !== "macos" && platform !== "linux") return;
    if (ev.button !== 0) return;
    if (document.querySelector(".modal-scrim")) return;
    const target = ev.target as HTMLElement | null;
    if (!target) return;
    if (target.closest(INTERACTIVE)) return;
    const region = target.closest<HTMLElement>(".wx-drag-region");
    if (!region) return;
    if (ev.clientY <= 6) return;
    ev.preventDefault();
    if (ev.detail === 2) {
      void windowControl("toggle_maximize", null).catch(() => {});
    } else {
      void windowControl("start_dragging", null).catch(() => {});
    }
  });
}
