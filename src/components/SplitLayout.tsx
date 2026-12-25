import React, { useEffect, useRef, useState } from "react";
import type { AccountRecord, ManagerSnapshot } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  activateFpSplitAccount,
  clearSplitSlot,
  notifyInlineError,
  openAuthModal,
  parseSplitSlotKey,
  placeFpSplitAccount,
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
import { IconButton, PresenceDot, ProviderLogo, Segmented, Spinner } from "./common";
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
  const [busy, setBusy] = useState(false);
  const dragRef = useRef<{ startX: number; startY: number; dragging: boolean; srcIdx: number } | null>(null);
  const suppressClickRef = useRef(0);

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
              : null
      : null;

  const rotateSeed = async () => {
    if (!acc || busy) return;
    setBusy(true);
    try {
      await api.rotateFpSeed(acc.providerId, acc.uuid);
      await api.ensureFpAccountRunning(acc.providerId, acc.uuid).catch(() => {});
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };
  const toggleDetached = async () => {
    if (!acc || busy) return;
    setBusy(true);
    try {
      await api.setFpDetached({ uuid: acc.uuid, providerId: acc.providerId, detached: !fp.state?.detached });
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const onHeadPointerDown = (ev: React.PointerEvent) => {
    if ((ev.target as HTMLElement).closest("button")) return;
    if (ev.button !== 0) return;
    suppressClickRef.current = 0;
    dragRef.current = { startX: ev.clientX, startY: ev.clientY, dragging: false, srcIdx: idx };
    (ev.currentTarget as HTMLElement).setPointerCapture(ev.pointerId);
  };
  const onHeadPointerMove = (ev: React.PointerEvent) => {
    const d = dragRef.current;
    if (!d) return;
    if (!d.dragging && Math.hypot(ev.clientX - d.startX, ev.clientY - d.startY) > 8) d.dragging = true;
  };
  const onHeadPointerUp = (ev: React.PointerEvent) => {
    const d = dragRef.current;
    dragRef.current = null;
    if (!d) return;
    if (!d.dragging) {
      // plain click: select the pane (active + selection for 2-screen switching)
      setState({ splitActiveSlot: idx });
      toggleSplitSelect(idx);
      return;
    }
    suppressClickRef.current = Date.now();
    const el = document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null;
    const cell = el?.closest<HTMLElement>("[data-fp-slot-index]");
    const dst = cell ? Number(cell.dataset.fpSlotIndex) : NaN;
    if (Number.isFinite(dst) && dst !== d.srcIdx) swapFpSplitSlots(d.srcIdx, dst);
  };

  return (
    <div
      className={`split-cell ${isActive ? "active" : ""} ${isSelected ? "selected" : ""} ${acc ? "has-account" : "empty"}`}
      data-fp-slot-index={idx}
      onMouseDown={() => {
        if (!acc) return;
        if (Date.now() - suppressClickRef.current < 200) return;
      }}
    >
      <div
        className="split-cell-bar wx-drag-region"
        onPointerDown={onHeadPointerDown}
        onPointerMove={onHeadPointerMove}
        onPointerUp={onHeadPointerUp}
        onPointerCancel={() => {
          dragRef.current = null;
        }}
      >
        {isSelected ? <span className="split-sel-badge">✓{selectedOrder}</span> : null}
        {presence ? <PresenceDot state={presence.state} title={presence.label} /> : null}
        <span className="split-cell-index">{idx + 1}</span>
        <span className="split-cell-name" title={acc ? localizeAccountAlias(acc.alias) : ""}>
          {acc ? localizeAccountAlias(acc.alias) : t("空位")}
        </span>
        {acc && provider ? (
          <span className={`tag ${native ? "proto" : ""}`}>
            {provider.shortName}
            {native ? ` · ${t("协议")}` : ""}
          </span>
        ) : null}
        {acc && provider && supportsLightweightMode(acc, snapshot.platform) ? (
          <Segmented
            ariaLabel={t("对话模式切换")}
            value={native ? "proto" : "web"}
            onChange={(v) => {
              const target = v === "proto";
              if (target === native) return;
              // v32.1: UI switches immediately; push the new hole rect right away and run
              // ensureFpAccountRunning in the background (never block the mode switch on Chrome).
              void (async () => {
                try {
                  const snap = await api.setAccountLightweightChat(acc.providerId, acc.uuid, target);
                  acceptSnapshot(snap);
                  forceResyncCurrentFp();
                  requestAnimationFrame(() => forceResyncCurrentFp());
                  if (!target) {
                    void api
                      .ensureFpAccountRunning(acc.providerId, acc.uuid, !target)
                      .catch(() => {})
                      .finally(() => forceResyncCurrentFp());
                  }
                } catch (err) {
                  notifyInlineError(err);
                }
              })();
            }}
            options={[
              { value: "proto", label: t("协议") },
              { value: "web", label: t("网页") },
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
        <span className="split-cell-actions">
          {acc ? (
            native ? (
              <>
                <button type="button" className="hdr-btn sm" onClick={() => setState({ splitPickerSlot: idx, splitDetailSlot: -1 })}>
                  {t("选号")}
                </button>
                {waitingKind ? (
                  <button type="button" className="hdr-btn sm" onClick={() => openAuthModal(acc.providerId, acc.uuid)}>
                    {t("授权选项")}
                  </button>
                ) : null}
                <IconButton name="more" size={14} title={t("查看该账号详情信息")} active={detailSlot === idx} onClick={() => setState({ splitDetailSlot: detailSlot === idx ? -1 : idx })} />
                <IconButton name="close" size={14} danger title={t("关闭并释放后台内存（保留资料与 Cookie）")} onClick={() => clearSplitSlot(idx)} />
              </>
            ) : (
              <>
                <button type="button" className="hdr-btn sm" onClick={() => setState({ splitPickerSlot: idx, splitDetailSlot: -1 })}>
                  {t("选号")}
                </button>
                {snapshot.platform === "windows" ? (
                  <>
                    <button type="button" className="hdr-btn sm" disabled={busy} onClick={() => void rotateSeed()} title={t("换新指纹")}>
                      {t("换新指纹")}
                    </button>
                    <button type="button" className={`hdr-btn sm ${fp.state?.detached ? "active" : ""}`} disabled={busy} onClick={() => void toggleDetached()}>
                      {fp.state?.detached ? t("收回贴靠") : t("弹出大窗")}
                    </button>
                  </>
                ) : null}
                <IconButton name="refresh" size={14} title={t("刷新网页")} onClick={() => void api.reloadAccount(acc.providerId, acc.uuid).then(acceptSnapshot).catch(notifyInlineError)} />
                <IconButton name="more" size={14} title={t("查看该账号详情信息")} active={detailSlot === idx} onClick={() => setState({ splitDetailSlot: detailSlot === idx ? -1 : idx })} />
                <IconButton name="close" size={14} danger title={t("关闭并释放后台内存（保留资料与 Cookie）")} onClick={() => clearSplitSlot(idx)} />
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
                <div className="fp-auth-hole split-auth-hole" data-fp-auth-uuid={acc.uuid} />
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
            <div className="fp-hole" data-fp-slot-hole={idx}>
              {fp.state?.detached ? (
                <div className="fp-detached-ph">
                  <div className="fp-detached-title">{t("已在新窗口中打开")}</div>
                  <button type="button" className="btn primary sm" onClick={() => void toggleDetached()}>
                    {t("收回贴靠")}
                  </button>
                </div>
              ) : null}
            </div>
          )
        ) : (
          <button type="button" className="split-empty" onClick={() => setState({ splitPickerSlot: idx })}>
            <div className="split-empty-title">{isActive ? t("第 {0} 格 · 当前激活格", idx + 1) : t("第 {0} 格 · 空位", idx + 1)}</div>
            <div className="split-empty-desc">{t("点「＋ 选号」在格内选账号，或直接点左侧账号填入本格")}</div>
            <span className="btn sm primary">{t("＋ 选号")}</span>
          </button>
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
      <div className="split-picker-sub">{t("网页账号与 Cue 等协议账号都可以放入分屏格；也可以直接点左侧账号填入当前格")}</div>
      <div className="split-picker-list">
        {candidates.length === 0 ? <div className="split-picker-empty">{t("没有可放入分屏的账号")}</div> : null}
        {candidates.map((acc) => {
          const prov = snapshot.providers.find((p) => p.id === acc.providerId);
          const key = `${acc.providerId}:${acc.uuid}`;
          const occupiedIdx = slots.indexOf(key);
          const native = usesNativeDirectStage(acc, snapshot.platform);
          return (
            <button
              key={key}
              type="button"
              className={`split-pick-item ${occupiedIdx === idx ? "selected" : ""}`}
              onClick={() => void placeFpSplitAccount(idx, acc.providerId, acc.uuid)}
            >
              <span className="split-pick-name">{localizeAccountAlias(acc.alias)}</span>
              {prov ? (
                <span className={`tag ${native ? "proto" : ""}`}>
                  {prov.shortName}
                  {native ? ` · ${t("协议")}` : ` · ${t("网页")}`}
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

  // ensure all occupied web slots are running when split layout appears / changes
  useEffect(() => {
    if (!snapshot || snapshot.platform !== "windows") return;
    // v32.1: grid holes just committed — push split rects immediately.
    forceResyncCurrentFp();
    for (const key of slots) {
      const parsed = parseSplitSlotKey(key);
      if (!parsed) continue;
      const acc = snapshot.accounts.find((a) => a.providerId === parsed.providerId && a.uuid === parsed.uuid);
      if (!acc || usesNativeDirectStage(acc, snapshot.platform)) continue;
      void api
        .ensureFpAccountRunning(parsed.providerId, parsed.uuid)
        .catch(() => {})
        .finally(() => forceResyncCurrentFp());
    }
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
