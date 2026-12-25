import { useEffect, useRef } from "react";
import { initApp, setState, useStore, type AppState } from "./lib/store";
import {
  installWindowRuntime,
  forceFpLayoutResync,
  syncFpLayoutNow,
  buildFpSyncContext,
  fpCtxEqual,
  type FpSyncContext,
} from "./lib/fp";
import { TitleBar } from "./components/TitleBar";
import { Sidebar } from "./components/Sidebar";
import { Stage } from "./components/Stage";
import { Dock } from "./components/Dock";
import { AccountModal } from "./components/AccountModal";
import { GroupModal, ConfirmModal } from "./components/GroupModal";
import { SettingsModal } from "./components/SettingsModal";
import { AuthModal } from "./components/AuthModal";
import { Spinner } from "./components/common";
import { t } from "./i18n";

function ctxEqual(a: FpSyncContext, b: FpSyncContext): boolean {
  return fpCtxEqual(a, b);
}

function makeCtx(s: AppState): FpSyncContext {
  return buildFpSyncContext(s);
}

export function App() {
  const snapshot = useStore((s) => s.snapshot);
  const bootError = useStore((s) => s.bootError);
  const showDock = useStore((s) => s.showDock);
  const authNotice = useStore((s) => s.authNotice);
  const ctx = useStore((s) => makeCtx(s), ctxEqual);
  const ctxRef = useRef(ctx);
  ctxRef.current = ctx;

  useEffect(() => {
    installWindowRuntime();
    void initApp();
  }, []);

  // Re-sync native docked pane geometry on any layout-affecting state change (rAF-throttled & deduped inside fp.ts).
  useEffect(() => {
    syncFpLayoutNow(ctx);
  }, [ctx]);

  useEffect(() => {
    const onResync = () => forceFpLayoutResync(ctxRef.current);
    const onForce = () => forceFpLayoutResync(ctxRef.current);
    window.addEventListener("commandroom:fp-resync", onResync);
    window.addEventListener("commandroom:fp-force-resync", onForce);
    window.addEventListener("resize", onResync);
    // v32.2: observe the layout containers AND the actual holes (.fp-single-hole / .web-stage) so any
    // hole geometry change (header height, drawer, dock, DPI/zoom change) re-pushes immediately.
    const OBSERVE_SELECTORS = [".workspace", ".stage", ".stage-primary", ".split-grid", ".auth-stage-body", ".web-stage", ".fp-single-hole"];
    const observed = new Set<Element>();
    let ro: ResizeObserver | null = null;
    const syncObserved = () => {
      if (typeof ResizeObserver === "undefined") return;
      if (!ro) ro = new ResizeObserver(() => syncFpLayoutNow(ctxRef.current));
      const current = new Set<Element>();
      for (const sel of OBSERVE_SELECTORS) {
        document.querySelectorAll(sel).forEach((el) => current.add(el));
      }
      for (const el of Array.from(observed)) {
        if (!current.has(el)) {
          ro.unobserve(el);
          observed.delete(el);
        }
      }
      for (const el of Array.from(current)) {
        if (!observed.has(el)) {
          ro.observe(el);
          observed.add(el);
        }
      }
    };
    syncObserved();
    // v32.2: no document.body MutationObserver any more (it fired on every streamed message token
    // and kept the renderer busy). A lightweight 800ms re-attach check is enough when React swaps
    // stage containers; ctx changes and explicit resync events re-attach immediately too.
    const reattachTimer = window.setInterval(syncObserved, 800);
    // v32.2: DPI / display scale changes (125% ↔ 150% ↔ 100%, moving between monitors).
    let dprQuery: MediaQueryList | null = null;
    const onDprChange = () => {
      bindDpr();
      forceFpLayoutResync(ctxRef.current);
    };
    const bindDpr = () => {
      if (dprQuery) dprQuery.removeEventListener("change", onDprChange);
      dprQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      dprQuery.addEventListener("change", onDprChange);
    };
    bindDpr();
    return () => {
      window.removeEventListener("commandroom:fp-resync", onResync);
      window.removeEventListener("commandroom:fp-force-resync", onForce);
      window.removeEventListener("resize", onResync);
      window.clearInterval(reattachTimer);
      if (dprQuery) dprQuery.removeEventListener("change", onDprChange);
      ro?.disconnect();
    };
  }, []);

  // v32.2: stage changes (protocol ↔ web, split ↔ single, account switch) re-attach observers too.
  useEffect(() => {
    window.dispatchEvent(new CustomEvent("commandroom:fp-force-resync"));
  }, [ctx.stageKind, ctx.splitMode, ctx.activeAccount?.uuid]);

  const platform = snapshot?.platform ?? "";
  const modal = useStore((s) => s.modal);
  const clearNotice = () => setState({ authNotice: null });

  return (
    <div className={`app platform-${platform || "unknown"} ${showDock ? "with-dock" : "no-dock"}`}>
      <TitleBar />
      <div className="workspace">
        <Sidebar />
        <Stage />
      </div>
      <Dock />
      {modal.kind === "account" ? <AccountModal mode={modal.mode} providerId={modal.providerId} account={modal.account} /> : null}
      {modal.kind === "group" ? <GroupModal group={modal.group} /> : null}
      {modal.kind === "settings" ? <SettingsModal /> : null}
      {modal.kind === "auth" ? <AuthModal /> : null}
      {modal.kind === "confirm" ? <ConfirmModal /> : null}

      {!snapshot && !bootError ? (
        <div className="boot-screen">
          <Spinner size={22} />
          <div>正在加载 Helm…</div>
        </div>
      ) : null}
      {bootError ? (
        <div className="boot-screen">
          <div className="boot-error">
            <div className="boot-error-title">{t("启动失败")}</div>
            <div className="boot-error-msg">{bootError}</div>
            <button type="button" className="btn primary" onClick={() => window.location.reload()}>
              {t("重新加载")}
            </button>
          </div>
        </div>
      ) : null}
      {authNotice ? (
        <div className="app-toast" role="alert" onClick={clearNotice}>
          <span>{authNotice}</span>
          <button type="button" className="app-toast-x" onClick={clearNotice} aria-label={t("关闭")}>
            ×
          </button>
        </div>
      ) : null}
    </div>
  );
}
