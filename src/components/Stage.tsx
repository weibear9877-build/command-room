import { useEffect, useState } from "react";
import type { AccountRecord, ManagerSnapshot, ProviderInfo } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  notifyInlineError,
  setModal,
  switchToAccount,
  toggleDetailDrawer,
  useStore,
} from "../lib/store";
import { forceResyncCurrentFp } from "../lib/fp";
import {
  findBestAvailableAccount,
  fpAccountRouteLabel,
  localizeAccountAlias,
  quotaRemainingLabel,
  quotaRemainingPercent,
  quotaValueNumbers,
  resolveAccountPoolSummary,
  resolveAccountPresence,
  resolveQuotaState,
  splitQuotaValue,
  supportsLightweightMode,
  usesNativeDirectStage,
} from "../lib/quota";
import { shortRoutePillLabel as shortRouteLabel } from "../lib/format";
import { DirectChatPane, useFpAccountState } from "./DirectChatPane";
import { GroupChatPane } from "./GroupChatPane";
import { SplitLayout } from "./SplitLayout";
import { DetailDrawer } from "./DetailDrawer";
import { EmptyState, IconButton, PresenceDot, Segmented, Spinner } from "./common";
import { t, tBackend } from "../i18n";

function quotaPillText(acc: AccountRecord): string {
  const d = acc.quotaDetail;
  if (d) {
    const planRem = quotaRemainingLabel(d.planUsedPercent, d.planLabel, d.planSubtext, {
      fallbackText: splitQuotaValue(d.planValue).main,
    });
    const planPart =
      quotaRemainingPercent(d.planUsedPercent) !== null && quotaValueNumbers(d.planValue)
        ? `${planRem}${quotaValueNumbers(d.planValue)}`
        : planRem;
    const parts = [planPart];
    if (d.extraLabel || d.extraUsedPercent !== null || d.extraValue) {
      parts.push(quotaRemainingLabel(d.extraUsedPercent, d.extraLabel, d.extraSubtext, { extra: true, fallbackText: d.extraValue ?? "" }));
    }
    return parts.filter(Boolean).join(" · ");
  }
  if (acc.quotaText && acc.quotaText !== "协议已连接") return tBackend(acc.quotaText.replace(/^余\s*/, "剩余 "));
  return "";
}

function singleRouteShort(snapshot: ManagerSnapshot, acc: AccountRecord): { label: string; short: string } {
  const label = fpAccountRouteLabel(snapshot, acc);
  const summary = resolveAccountPoolSummary(snapshot, acc);
  return { label, short: shortRouteLabel(label, summary?.pinnedNodeIndex ?? null) };
}

// ---------- web (fingerprint browser) stage ----------
function WebStage({ acc, provider, snapshot }: { acc: AccountRecord; provider?: ProviderInfo; snapshot: ManagerSnapshot }) {
  const fp = useFpAccountState(acc.uuid);
  const platform = snapshot.platform;
  const isWindows = platform === "windows";
  const presence = resolveAccountPresence(snapshot, acc);
  const quotaState = resolveQuotaState(acc);
  const route = singleRouteShort(snapshot, acc);
  const pill = quotaPillText(acc);
  const supportsMode = supportsLightweightMode(acc, platform);
  const detached = Boolean(fp.state?.detached);
  const [busy, setBusy] = useState(false);

  // Ensure the native fingerprint browser is attached when this account is the active single view.
  // v32.1: push `.fp-single-hole` coordinates IMMEDIATELY on mount (e.g. 协议 → 网页 switch on the
  // same account) instead of waiting for an unrelated ctx change, and again once ensure resolves.
  useEffect(() => {
    forceResyncCurrentFp();
  }, [acc.providerId, acc.uuid]);

  useEffect(() => {
    if (!isWindows) return;
    if (fp.state && fp.state.running === false && !fp.state.detached) {
      let cancelled = false;
      void api
        .ensureFpAccountRunning(acc.providerId, acc.uuid, true)
        .catch(() => {})
        .finally(() => {
          if (!cancelled) forceResyncCurrentFp();
        });
      return () => {
        cancelled = true;
      };
    }
  }, [isWindows, fp.state, acc.providerId, acc.uuid]);

  const rotateSeed = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.rotateFpSeed(acc.providerId, acc.uuid);
      await api.ensureFpAccountRunning(acc.providerId, acc.uuid, true).catch(() => {});
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const toggleDetached = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.setFpDetached({ uuid: acc.uuid, providerId: acc.providerId, detached: !detached });
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const relogin = () => {
    if (acc.providerId === "cue" || acc.providerId === "dot" || acc.providerId === "gemini" || acc.providerId === "hark" || acc.providerId === "xiaodou") {
      setModal({ kind: "auth", providerId: acc.providerId, uuid: acc.uuid });
      return;
    }
    void api
      .reloadAccount(acc.providerId, acc.uuid)
      .then(acceptSnapshot)
      .catch((err) => notifyInlineError(err));
  };

  return (
    <div className="web-stage">
      <header className="pane-header wx-drag-region">
        <div className="pane-head-left">
          <PresenceDot state={presence.state} title={presence.label} />
          <span className="pane-title">{localizeAccountAlias(acc.alias)}</span>
          <span className="tag">{provider?.shortName ?? acc.providerId}</span>
          {supportsMode ? (
            <Segmented
              ariaLabel={t("对话模式切换")}
              value="web"
              onChange={(v) => {
                if (v === "proto") {
                  void api
                    .setAccountLightweightChat(acc.providerId, acc.uuid, true)
                    .then((snap) => {
                      acceptSnapshot(snap);
                      forceResyncCurrentFp();
                      requestAnimationFrame(() => forceResyncCurrentFp());
                    })
                    .catch((err) => notifyInlineError(err));
                }
              }}
              options={[
                { value: "proto", label: t("协议") },
                { value: "web", label: t("网页") },
              ]}
            />
          ) : null}
          {presence.state === "limited" ? (
            <button
              type="button"
              className="pill-pill critical"
              title={t("当前账号已达限额，点击智能切到有余量的账号")}
              onClick={() => {
                const best = findBestAvailableAccount(snapshot, acc.providerId, acc.uuid);
                if (best) void switchToAccount(best.providerId, best.uuid);
              }}
            >
              {t("已限额 · 智能切号")}
            </button>
          ) : pill ? (
            <span className={`pill-pill ${quotaState.status}`} title={pill}>
              {pill}
            </span>
          ) : null}
          {route.label ? (
            <span className="pill-pill route" title={route.label}>
              {route.short}
            </span>
          ) : null}
          {isWindows ? (
            <span className={`pill-pill fp ${fp.state?.customSeed ? "custom" : ""}`} title={t("当前指纹种子号")}>
              FP #{fp.state ? fp.state.seed : "…"}
            </span>
          ) : null}
        </div>
        <div className="pane-head-actions">
          {presence.state === "offline" ? (
            <button type="button" className="hdr-btn primary" onClick={relogin}>
              {t("重新登录")}
            </button>
          ) : null}
          {isWindows ? (
            <>
              <button type="button" className="hdr-btn" disabled={busy} onClick={() => void rotateSeed()} title={t("换新指纹：关闭该号指纹浏览器、清理缓存并用随机新种子重启")}>
                {t("换新指纹")}
              </button>
              <button type="button" className={`hdr-btn ${detached ? "active" : ""}`} disabled={busy} onClick={() => void toggleDetached()} title={detached ? t("把指纹浏览器收回贴靠到右侧区域") : t("弹出为独立大窗口（恢复标准标题栏与边框）")}>
                {detached ? t("收回贴靠") : t("弹出大窗")}
              </button>
              <IconButton
                name="power"
                danger
                title={t("关闭并释放后台内存（保留资料与 Cookie）")}
                onClick={() => void api.sleepFpAccount(acc.uuid, true).catch(() => {})}
              />
            </>
          ) : null}
          <IconButton
            name="refresh"
            title={t("刷新网页")}
            onClick={() => void api.reloadAccount(acc.providerId, acc.uuid).then(acceptSnapshot).catch(notifyInlineError)}
          />
          <IconButton name="more" title={t("展开详情面板")} onClick={() => toggleDetailDrawer()} />
        </div>
      </header>
      <div className="fp-single-hole">
        {detached ? (
          <div className="fp-detached-ph">
            <div className="fp-detached-title">{t("已在新窗口中打开 · 点『收回贴靠』回到主屏")}</div>
            <button type="button" className="btn primary" disabled={busy} onClick={() => void toggleDetached()}>
              {t("收回贴靠")}
            </button>
          </div>
        ) : null}
      </div>
    </div>
  );
}

// ---------- auth-wait stage (embedded fingerprint browser waiting for login) ----------
function AuthWaitStage({ acc, provider, snapshot, kind }: { acc: AccountRecord; provider?: ProviderInfo; snapshot: ManagerSnapshot; kind: "cue" | "hark" | "dot" | "gemini" }) {
  const fp = useFpAccountState(acc.uuid, true);
  const route = singleRouteShort(snapshot, acc);
  const [busy, setBusy] = useState(false);
  const detached = Boolean(fp.state?.detached);

  // v32.1: push `.fp-auth-hole` coordinates immediately when the auth wait stage mounts
  // (waiting state arrives via snapshot updates that may not change activeAccount).
  useEffect(() => {
    forceResyncCurrentFp();
  }, [acc.providerId, acc.uuid, kind]);
  const cancelWaiting = async () => {
    try {
      if (kind === "cue") acceptSnapshot(await api.cancelCueBrowserWaiting(acc.uuid));
      else if (kind === "hark") acceptSnapshot(await api.cancelHarkBrowserWaiting(acc.uuid));
      else if (kind === "dot") acceptSnapshot(await api.cancelDotBrowserLogin(acc.uuid));
      else acceptSnapshot(await api.cancelGeminiBrowserLogin(acc.uuid));
    } catch (err) {
      notifyInlineError(err);
    }
  };
  const toggleDetached = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.setFpDetached({ uuid: acc.uuid, providerId: acc.providerId, detached: !detached, auth: true });
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };
  const rotateSeed = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.rotateFpSeed(acc.providerId, acc.uuid, true);
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="web-stage auth-stage">
      <header className="pane-header wx-drag-region">
        <div className="pane-head-left">
          <Spinner size={13} />
          <span className="pane-title">{localizeAccountAlias(acc.alias)}</span>
          <span className="tag proto">{provider?.shortName ?? acc.providerId}</span>
          <span className="pill-pill warn">{t("等待授权登录")}</span>
          {route.label ? (
            <span className="pill-pill route" title={route.label}>
              {route.short}
            </span>
          ) : null}
          {snapshot.platform === "windows" ? (
            <span className={`pill-pill fp ${fp.state?.customSeed ? "custom" : ""}`} title={t("当前指纹种子号")}>
              FP #{fp.state ? fp.state.seed : "…"}
            </span>
          ) : null}
        </div>
        <div className="pane-head-actions">
          {snapshot.platform === "windows" ? (
            <>
              <button type="button" className="hdr-btn" disabled={busy} onClick={() => void rotateSeed()}>
                {t("换新指纹")}
              </button>
              <button type="button" className={`hdr-btn ${detached ? "active" : ""}`} disabled={busy} onClick={() => void toggleDetached()}>
                {detached ? t("收回贴靠") : t("弹出大窗")}
              </button>
            </>
          ) : null}
          <button type="button" className="hdr-btn" onClick={() => void cancelWaiting()}>
            {t("取消等待")}
          </button>
        </div>
      </header>
      <div className="auth-stage-body">
        <div className="auth-stage-hint">
          {t("正在内嵌的独立指纹浏览器中等待 {0} 授权，完成后自动回传凭据。", provider?.shortName ?? acc.providerId)}
        </div>
        <div className="fp-auth-hole" data-fp-auth-uuid={acc.uuid} />
      </div>
    </div>
  );
}

function waitingKindFor(snapshot: ManagerSnapshot, acc: AccountRecord): "cue" | "hark" | "dot" | "gemini" | null {
  if (snapshot.platform !== "windows") return null;
  if (acc.providerId === "cue" && snapshot.cueBrowserWaitingUuid === acc.uuid) return "cue";
  if (acc.providerId === "hark" && snapshot.harkBrowserWaitingUuid === acc.uuid) return "hark";
  if (acc.providerId === "dot" && snapshot.dotBrowserWaitingUuid === acc.uuid) return "dot";
  if (acc.providerId === "gemini" && snapshot.geminiBrowserWaitingUuid === acc.uuid) return "gemini";
  return null;
}

// ---------- main stage ----------
export function Stage() {
  const snapshot = useStore((s) => s.snapshot);
  const splitMode = useStore((s) => s.splitMode);
  const detailDrawerOpen = useStore((s) => s.detailDrawerOpen);

  if (!snapshot) return <main className="stage" />;

  const activeGroup = snapshot.activeGroupId ? snapshot.groupChats.find((g) => g.id === snapshot.activeGroupId) : undefined;
  const isWindows = snapshot.platform === "windows";

  if (isWindows && splitMode > 1 && !snapshot.activeGroupId) {
    return (
      <main className="stage">
        <SplitLayout />
      </main>
    );
  }

  const acc = snapshot.activeAccount
    ? snapshot.accounts.find((a) => a.providerId === snapshot.activeAccount!.providerId && a.uuid === snapshot.activeAccount!.uuid)
    : undefined;
  const provider = acc ? snapshot.providers.find((p) => p.id === acc.providerId) : undefined;

  let content: React.ReactNode;
  if (activeGroup) {
    content = <GroupChatPane group={activeGroup} snapshot={snapshot} />;
  } else if (acc) {
    const waitKind = waitingKindFor(snapshot, acc);
    if (waitKind) {
      content = <AuthWaitStage acc={acc} provider={provider} snapshot={snapshot} kind={waitKind} />;
    } else if (usesNativeDirectStage(acc, snapshot.platform)) {
      content = <DirectChatPane acc={acc} provider={provider} snapshot={snapshot} />;
    } else {
      content = <WebStage acc={acc} provider={provider} snapshot={snapshot} />;
    }
  } else {
    content = (
      <div className="stage-empty wx-drag-region">
        <EmptyState title={t("选择左侧账号开始对话")} desc={t("支持 Muse / Hark / Cue / Dot / Gemini / 小豆 等协议与指纹网页多开。")}>
          <button
            type="button"
            className="btn primary"
            onClick={() => {
              const first = snapshot.providers.find((p) => p.enabled);
              if (first) void setModal({ kind: "account", mode: "add", providerId: first.id });
            }}
          >
            {t("新增账号")}
          </button>
          <button type="button" className="btn" onClick={() => void setModal({ kind: "group" })}>
            {t("发起群聊")}
          </button>
        </EmptyState>
      </div>
    );
  }

  return (
    <main className="stage">
      <div className="stage-inner">
        <div className="stage-primary">{content}</div>
        {detailDrawerOpen ? <DetailDrawer snapshot={snapshot} account={acc} group={activeGroup} /> : null}
      </div>
    </main>
  );
}


