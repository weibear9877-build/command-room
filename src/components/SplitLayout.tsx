import React, { useEffect, useRef, useState } from "react";
import type { AccountRecord, ManagerSnapshot } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  accountDragActive,
  activateFpSplitAccount,
  clearSplitSlot,
  getState,
  notifyInlineError,
  openAuthModal,
  parseSplitSlotKey,
  placeFpSplitAccount,
  readAccountDragPayload,
  setModal,
  setState,
  swapFpSplitSlots,
  toggleDetailDrawer,
  toggleSplitSelect,
  useStore,
} from "../lib/store";
import {
  fpAccountRouteLabel,
  localizeAccountAlias,
  resolveAccountPoolSummary,
  resolveAccountPresence,
  supportsLightweightMode,
  usesNativeDirectStage,
} from "../lib/quota";
import { shortRoutePillLabel } from "../lib/format";
import { forceResyncCurrentFp } from "../lib/fp";
import { DirectChatPane, useFpAccountState } from "./DirectChatPane";
import { DetailDrawer } from "./DetailDrawer";
import { AccountAvatar, IconButton, PresenceDot, ProviderLogo, Segmented, Spinner } from "./common";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";

function slotAccount(snapshot: ManagerSnapshot, slotKey: string): { acc?: AccountRecord; providerId: string; uuid: string } | null {
  const parsed = parseSplitSlotKey(slotKey);
  if (!parsed) return null;
  const acc = snapshot.accounts.find((a) => a.providerId === parsed.providerId && a.uuid === parsed.uuid);
  return { acc, providerId: parsed.providerId, uuid: parsed.uuid };
}

function SplitPane({ idx, snapshot }: { idx: number; snapshot: ManagerSnapshot }) {
  const slotKey = useStore((s) => s.splitSlots[idx] || "");
  const activeSlot = useStore((s) => s.splitActiveSlot);
  const selectedSlots = useStore((s) => s.splitSelectedSlots);
  const pickerSlot = useStore((s) => s.splitPickerSlot);
  const detailSlot = useStore((s) => s.splitDetailSlot);
  const info = slotAccount(snapshot, slotKey);
  const acc = info?.acc;
  const provider = acc ? snapshot.providers.find((p) => p.id === acc.providerId) : undefined;
  const native = Boolean(acc && usesNativeDirectStage(acc, snapshot.platform));
  const fp = useFpAccountState(acc?.uuid ?? "", false);
  const presence = acc ? resolveAccountPresence(snapshot, acc) : null;
  const isActive = idx === activeSlot;
  const isSelected = selectedSlots.includes(idx);
  const selectedOrder = isSelected ? selectedSlots.indexOf(idx) + 1 : 0;
  const pickerOpen = pickerSlot === idx;
  const routeText = acc ? fpAccountRouteLabel(snapshot, acc) : "";
  const poolSummary = acc ? resolveAccountPoolSummary(snapshot, acc) : null;
  const routeShort = acc ? shortRoutePillLabel(routeText, poolSummary?.pinnedNodeIndex ?? null) : "";
  const [busy, setBusy] = useState<"" | "open" | "sleep">("");
  const [launching, setLaunching] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [grabActive, setGrabActive] = useState(false);
  const swapHover = useStore((s) => s.splitSwapHover);
  const dragDepthRef = useRef(0);
  const dragRef = useRef<{ startX: number; startY: number; dragging: boolean; srcIdx: number } | null>(null);
  const suppressClickRef = useRef(0);

  // Web accounts in a split slot: keep the live running status fresh while visible.
  useEffect(() => {
    if (!acc || native || snapshot.platform !== "windows") return;
    const timer = window.setInterval(() => fp.reload(), 2000);
    return () => window.clearInterval(timer);
  }, [acc, native, snapshot.platform, fp.reload]);

  useEffect(() => {
    if (!launching) return;
    if (fp.state?.running) {
      setLaunching(false);
      return;
    }
    const timer = window.setTimeout(() => setLaunching(false), 6000);
    return () => window.clearTimeout(timer);
  }, [launching, fp.state?.running]);

  // v32.2: a window drag started from the cell header takes over — cancel the in-page slot-swap gesture.
  useEffect(() => {
    const onWindowDrag = () => {
      dragRef.current = null;
    };
    window.addEventListener("commandroom:window-drag-start", onWindowDrag);
    return () => window.removeEventListener("commandroom:window-drag-start", onWindowDrag);
  }, []);

  const waitingKind =
    acc && snapshot.platform === "windows"
      ? acc.providerId === "cue" && snapshot.cueBrowserWaitingUuid === acc.uuid
        ? "cue"
        : acc.providerId === "hark" && snapshot.harkBrowserWaitingUuid === acc.uuid
          ? "hark"
          : acc.providerId === "dot" && snapshot.dotBrowserWaitingUuid === acc.uuid
            ? "dot"
            : acc.providerId === "gemini" && snapshot.geminiBrowserWaitingUuid === acc.uuid
              ? "gemini"
              : acc.providerId === "pickle" && snapshot.pickleBrowserWaitingUuid === acc.uuid
                ? "pickle"
                : null
      : null;

  const openOrFocus = async () => {
    if (!acc || busy) return;
    setBusy("open");
    setLaunching(true);
    try {
      if (acc.providerId === "pickle") {
        acceptSnapshot(await api.startPickleBrowserLogin(acc.uuid));
        fp.reload();
        return;
      }
      await api.ensureFpAccountRunning(acc.providerId, acc.uuid, true);
      fp.reload();
    } catch (err) {
      setLaunching(false);
      notifyInlineError(err);
    } finally {
      setBusy("");
    }
  };

  const sleepNow = async () => {
    if (!acc || busy) return;
    setBusy("sleep");
    try {
      await api.sleepFpAccount(acc.uuid);
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy("");
    }
  };

  // v33.0 固定 #1：根因是 dragstart 的 `effectAllowed = "move"` 与 dragover 的 `dropEffect = "copy"`
  // 不匹配（WebView2 直接判定不可放置 → 红圈 🚫、drop 不触发）。现两边统一为 move/copyMove，
  // dragenter/dragover 全部 preventDefault；整格（含子元素冒泡）都可接收，空位与已占格一视同仁。
  const onCellDragEnter = (ev: React.DragEvent) => {
    if (!accountDragActive(ev)) return;
    ev.preventDefault();
    if (ev.dataTransfer) ev.dataTransfer.dropEffect = "move";
    dragDepthRef.current += 1;
    setDragOver(true);
  };
  const onCellDragOver = (ev: React.DragEvent) => {
    if (!accountDragActive(ev)) return;
    ev.preventDefault();
    if (ev.dataTransfer) ev.dataTransfer.dropEffect = "move";
    if (!dragOver) setDragOver(true);
  };
  const onCellDragLeave = (ev: React.DragEvent) => {
    if (!accountDragActive(ev)) return;
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) setDragOver(false);
  };
  const onCellDrop = (ev: React.DragEvent) => {
    if (!accountDragActive(ev)) return;
    const payload = readAccountDragPayload(ev);
    dragDepthRef.current = 0;
    setDragOver(false);
    if (!payload) return;
    ev.preventDefault();
    ev.stopPropagation();
    void placeFpSplitAccount(idx, payload.providerId, payload.uuid);
  };

  // v33.0 固定 #2：格头（`.split-cell-bar`）用指针手势拖到另一格 → 互换账号/位置（空位 → 把账号移过去）。
  // fp.ts 已把 `.split-cell-bar` 从窗口拖动区排除，手势不再被窗口拖动抢走；悬停 grab / 拖动中 grabbing。
  const slotIndexAtPoint = (x: number, y: number): number => {
    const el = document.elementFromPoint(x, y) as HTMLElement | null;
    const cell = el?.closest<HTMLElement>("[data-fp-slot-index]");
    const n = cell ? Number(cell.dataset.fpSlotIndex) : NaN;
    return Number.isFinite(n) ? n : -1;
  };
  const onHeadPointerDown = (ev: React.PointerEvent) => {
    if ((ev.target as HTMLElement).closest("button")) return;
    if (ev.button !== 0) return;
    suppressClickRef.current = 0;
    dragRef.current = { startX: ev.clientX, startY: ev.clientY, dragging: false, srcIdx: idx };
    try {
      (ev.currentTarget as HTMLElement).setPointerCapture(ev.pointerId);
    } catch {
      // ignore
    }
  };
  const onHeadPointerMove = (ev: React.PointerEvent) => {
    const d = dragRef.current;
    if (!d) return;
    if (!d.dragging && Math.hypot(ev.clientX - d.startX, ev.clientY - d.startY) > 8) {
      d.dragging = true;
      setGrabActive(true);
    }
    if (d.dragging) {
      const dst = slotIndexAtPoint(ev.clientX, ev.clientY);
      const nextHover = dst >= 0 && dst !== d.srcIdx ? dst : -1;
      if (getState().splitSwapHover !== nextHover) setState({ splitSwapHover: nextHover });
    }
  };
  const endHeadDrag = () => {
    dragRef.current = null;
    setGrabActive(false);
    if (getState().splitSwapHover !== -1) setState({ splitSwapHover: -1 });
  };
  const onHeadPointerUp = (ev: React.PointerEvent) => {
    const d = dragRef.current;
    endHeadDrag();
    if (!d) return;
    if (!d.dragging) {
      // plain click: select the pane (active + selection for 2-screen switching; empty slots never selectable)
      setState({ splitActiveSlot: idx });
      if (acc) toggleSplitSelect(idx);
      return;
    }
    suppressClickRef.current = Date.now();
    const dst = slotIndexAtPoint(ev.clientX, ev.clientY);
    if (dst >= 0 && dst !== d.srcIdx) swapFpSplitSlots(d.srcIdx, dst);
  };

  return (
    <div
      className={`split-cell ${isActive ? "active" : ""} ${isSelected ? "selected" : ""} ${acc ? "has-account" : "empty"} ${dragOver ? "drag-over" : ""} ${grabActive ? "swapping" : ""} ${swapHover === idx ? "swap-over" : ""}`}
      data-fp-slot-index={idx}
      onMouseDown={() => {
        if (!acc) return;
        if (Date.now() - suppressClickRef.current < 200) return;
      }}
      onDragEnter={onCellDragEnter}
      onDragOver={onCellDragOver}
      onDragLeave={onCellDragLeave}
      onDrop={onCellDrop}
    >
      <div
        className={`split-cell-bar wx-drag-region ${grabActive ? "grabbing" : ""}`}
        onPointerDown={onHeadPointerDown}
        onPointerMove={onHeadPointerMove}
        onPointerUp={onHeadPointerUp}
        onPointerCancel={endHeadDrag}
      >
        {/* v35.1 窄分屏顶栏优先级重排：左侧可收缩区（次要胶囊按容器宽度逐级折叠隐藏），
            右侧 .split-cell-actions 永不被挤出 —— 死保「账号名称」与最右「×」完整可见。 */}
        <div className="split-cell-main">
          {acc ? (
            <button
              type="button"
              className={`split-pick-pill ${isSelected ? "on" : ""}`}
              title={isSelected ? t("取消选择本格") : t("选择本格（用于切换 2 分屏 / 单屏）")}
              aria-pressed={isSelected}
              onClick={(ev) => {
                ev.stopPropagation();
                toggleSplitSelect(idx);
              }}
            >
              {isSelected ? selectedOrder : null}
            </button>
          ) : null}
          {presence ? <PresenceDot state={presence.state} title={presence.label} /> : null}
          <span className="split-cell-index">{idx + 1}</span>
          <span className="split-cell-name" title={acc ? localizeAccountAlias(acc.alias) : ""}>
            {acc ? localizeAccountAlias(acc.alias) : t("空位")}
          </span>
          {acc && provider ? (
            <span className="tag" title={provider.name ?? provider.shortName}>
              {provider.shortName}
            </span>
          ) : null}
          {acc && provider && supportsLightweightMode(acc, snapshot.platform) ? (
            <Segmented
              ariaLabel={t("对话模式切换")}
              value={native ? "proto" : "web"}
              onChange={(v) => {
                const target = v === "proto";
                if (target === native) return;
                // v32.3 Route B: switching mode only flips the slot UI (protocol chat ↔ web status card);
                // opening a browser window is always an explicit click on 「打开 / 置顶窗口」.
                void api
                  .setAccountLightweightChat(acc.providerId, acc.uuid, target)
                  .then((snap) => acceptSnapshot(snap))
                  .catch((err) => notifyInlineError(err));
              }}
              options={[
                { value: "proto", label: t("协议"), tone: "proto" },
                { value: "web", label: t("网页"), tone: "web" },
              ]}
            />
          ) : null}
          {acc && routeText ? (
            <span className="pill-pill route" title={routeText}>
              {routeShort}
            </span>
          ) : null}
          {acc && !native && snapshot.platform === "windows" ? (
            <span className={`pill-pill fp ${fp.state?.customSeed ? "custom" : ""}`} title={t("当前指纹种子号")}>
              FP #{fp.state ? fp.state.seed : "…"}
            </span>
          ) : null}
        </div>
        <span className="split-cell-actions">
          {acc ? (
            native ? (
              <>
                <button type="button" className="hdr-btn sm split-pick-btn" onClick={() => setState({ splitPickerSlot: idx, splitDetailSlot: -1 })}>
                  {t("选号")}
                </button>
                {waitingKind ? (
                  <button type="button" className="hdr-btn sm split-auth-btn" onClick={() => openAuthModal(acc.providerId, acc.uuid)}>
                    {t("授权选项")}
                  </button>
                ) : null}
                <IconButton name="more" className="hdr-sec2" size={14} title={t("查看该账号详情信息")} active={detailSlot === idx} onClick={() => setState({ splitDetailSlot: detailSlot === idx ? -1 : idx })} />
                <IconButton name="close" className="hdr-close" size={14} danger title={t("清空本格")} onClick={() => clearSplitSlot(idx)} />
              </>
            ) : (
              <>
                <button type="button" className="hdr-btn sm split-pick-btn" onClick={() => setState({ splitPickerSlot: idx, splitDetailSlot: -1 })}>
                  {t("选号")}
                </button>
                <IconButton name="close" className="hdr-close" size={14} danger title={t("清空本格")} onClick={() => clearSplitSlot(idx)} />
              </>
            )
          ) : (
            <button type="button" className="hdr-btn sm primary" onClick={() => setState({ splitPickerSlot: idx })}>
              {t("＋ 选号")}
            </button>
          )}
        </span>
      </div>

      <div className="split-cell-body">
        {acc ? (
          native ? (
            waitingKind ? (
              <div className="split-native-auth">
                <div className="split-auth-bar">
                  <Spinner size={12} />
                  <span>{t("正在等待 {0} 浏览器授权登录…", provider?.shortName ?? acc.providerId)}</span>
                  <button type="button" className="hdr-btn sm" onClick={() => openAuthModal(acc.providerId, acc.uuid)}>
                    {t("授权选项")}
                  </button>
                </div>
                <div className="split-native-auth-card">
                  <div className="split-web-status">
                    <i className="wsc-dot" />
                    {t("授权窗口在独立原生浏览器中打开，完成登录后自动回传凭据。")}
                  </div>
                  <div className="split-web-sub">{t("授权登录的浏览器窗口独立运行；这里不再贴靠裁剪。")}</div>
                </div>
              </div>
            ) : acc.authState !== "authenticated" ? (
              <div className="split-native-login">
                <div className="split-native-login-title">{provider?.shortName ?? acc.providerId} · {t("协议账号待登录")}</div>
                <div className="split-native-login-desc">{t("该协议账号尚未登录或登录态已失效。完成授权登录后，即可在本格直接对话（不影响其他格子）。")}</div>
                <button type="button" className="btn primary" onClick={() => openAuthModal(acc.providerId, acc.uuid)}>
                  {t("登录 / 授权")}
                </button>
              </div>
            ) : (
              <div className="split-native-chat">
                <DirectChatPane acc={acc} provider={provider} snapshot={snapshot} compact />
              </div>
            )
          ) : (
            <div className="split-web-card">
              <AccountAvatar acc={acc} provider={provider} size={46} presence={presence?.state} />
              <div className="split-web-title">{t("网页账号 · 独立原生浏览器窗口")}</div>
              <div className="split-web-status">
                <i className="wsc-dot" />
                {launching ? t("启动中") : fp.state === null ? t("查询中…") : fp.state.running ? t("浏览器窗口运行中") : t("已休眠释放")}
              </div>
              <div className="split-web-meta">
                <span className="pill-pill route" title={routeText}>{routeShort || t("代理")}</span>
                <span className="pill-pill fp">FP #{fp.state ? fp.state.seed : "…"}</span>
              </div>
              <div className="split-web-actions">
                <button type="button" className="btn primary sm" disabled={busy !== ""} onClick={() => void openOrFocus()}>
                  <Icon name="globe" size={13} />
                  {t("打开 / 置顶窗口")}
                </button>
                <button type="button" className="btn sm" disabled={busy !== "" || !fp.state?.running} onClick={() => void sleepNow()}>
                  {t("休眠")}
                </button>
              </div>
              <div className="split-web-sub">{t("点左侧账号行的地球按钮或这里，可随时打开 / 置顶它的独立浏览器窗口。")}</div>
            </div>
          )
        ) : (
          <div
            className="split-empty"
            role="button"
            tabIndex={0}
            onClick={() => setState({ splitPickerSlot: idx })}
            onKeyDown={(ev) => {
              if (ev.key === "Enter" || ev.key === " ") setState({ splitPickerSlot: idx });
            }}
          >
            <div className="split-empty-title">{isActive ? t("第 {0} 格 · 当前激活格", idx + 1) : t("第 {0} 格 · 空位", idx + 1)}</div>
            <div className="split-empty-desc">{dragOver ? t("松开鼠标：把该账号放入本格") : t("点「＋ 选号」或把左侧账号拖进本格")}</div>
            <span className="btn sm primary">{t("＋ 选号")}</span>
          </div>
        )}
      </div>

      {pickerOpen ? <SplitPicker idx={idx} snapshot={snapshot} /> : null}
    </div>
  );
}

function SplitPicker({ idx, snapshot }: { idx: number; snapshot: ManagerSnapshot }) {
  const slots = useStore((s) => s.splitSlots);
  const candidates = snapshot.accounts.filter((a) => {
    const prov = snapshot.providers.find((p) => p.id === a.providerId);
    return !prov || prov.enabled !== false;
  });
  return (
    <div className="split-picker" onMouseDown={(ev) => ev.stopPropagation()}>
      <div className="split-picker-head">
        <span>{t("选择要放入第 {0} 格的账号", idx + 1)}</span>
        <button type="button" className="split-picker-close" onClick={() => setState({ splitPickerSlot: -1 })} title={t("关闭")}>
          <Icon name="close" size={12} />
        </button>
      </div>
      <div className="split-picker-sub">{t("协议账号（Muse / Hark / Cue 等）在格内直接对话；网页账号在格内显示状态卡，点「打开 / 置顶窗口」打开独立浏览器窗口")}</div>
      <div className="split-picker-list">
        {candidates.length === 0 ? <div className="split-picker-empty">{t("没有可放入分屏的账号")}</div> : null}
        {candidates.map((acc) => {
          const prov = snapshot.providers.find((p) => p.id === acc.providerId);
          const key = `${acc.providerId}:${acc.uuid}`;
          const occupiedIdx = slots.indexOf(key);
          return (
            <button
              key={key}
              type="button"
              className={`split-pick-item ${occupiedIdx === idx ? "selected" : ""}`}
              onClick={() => void placeFpSplitAccount(idx, acc.providerId, acc.uuid)}
            >
              <span className="split-pick-name">{localizeAccountAlias(acc.alias)}</span>
              {prov ? (
                <span className="tag" title={prov.name}>
                  {prov.shortName}
                </span>
              ) : null}
              <span className="split-pick-route">{fpAccountRouteLabel(snapshot, acc)}</span>
              {occupiedIdx >= 0 && occupiedIdx !== idx ? <span className="split-pick-tag">{t("已在第 {0} 格", occupiedIdx + 1)}</span> : null}
              {occupiedIdx === idx ? <span className="split-pick-tag current">{t("当前格")}</span> : null}
            </button>
          );
        })}
      </div>
    </div>
  );
}

export function SplitLayout() {
  const snapshot = useStore((s) => s.snapshot);
  const mode = useStore((s) => s.splitMode);
  const slots = useStore((s) => s.splitSlots);
  const detailSlot = useStore((s) => s.splitDetailSlot);
  const detailDrawerOpen = useStore((s) => s.detailDrawerOpen);
  const drawerOpen = detailDrawerOpen;

  // v32.3 Route B: entering/changing split layout never launches or docks web browser windows.
  useEffect(() => {
    if (!snapshot || snapshot.platform !== "windows") return;
    forceResyncCurrentFp();
  }, [snapshot, slots]);

  if (!snapshot) return null;
  const count = mode > 1 ? mode : 2;
  const detailInfo = drawerOpen && detailSlot >= 0 ? slotAccount(snapshot, slots[detailSlot] || "") : null;
  const detailAcc = detailInfo?.acc;

  return (
    <div className={`split-wrap ${detailAcc ? "with-drawer" : ""}`}>
      <div className={`split-grid mode-${count}`}>
        {Array.from({ length: count }, (_, i) => (
          <SplitPane key={i} idx={i} snapshot={snapshot} />
        ))}
      </div>
      {detailAcc ? <DetailDrawer snapshot={snapshot} account={detailAcc} /> : null}
    </div>
  );
}

export { setModal, tBackend, ProviderLogo, toggleDetailDrawer, activateFpSplitAccount };
