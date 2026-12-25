import { useEffect, useRef } from "react";
import { initApp, setState, useStore } from "./lib/store";
import { installWindowRuntime, forceFpLayoutResync, syncFpLayoutNow, type FpSyncContext } from "./lib/fp";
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
  return (
    a.platform === b.platform &&
    a.modalActive === b.modalActive &&
    a.view === b.view &&
    a.splitMode === b.splitMode &&
    a.groupsView === b.groupsView &&
    a.pickerSlot === b.pickerSlot &&
    a.showDock === b.showDock &&
    a.splitSlots.join("|") === b.splitSlots.join("|") &&
    a.activeAccount?.providerId === b.activeAccount?.providerId &&
    a.activeAccount?.uuid === b.activeAccount?.uuid
  );
}

function makeCtx(s: ReturnType<typeof useStore<ReturnType<typeof import("./lib/store").getState>>>): FpSyncContext {
  return {
    platform: s.snapshot?.platform ?? "",
    modalActive: s.modal.kind !== "none",
    view: "chats",
    splitMode: s.splitMode,
    splitSlots: s.splitSlots,
    groupsView: Boolean(s.snapshot?.activeGroupId),
    activeAccount: s.snapshot?.activeAccount ?? null,
    pickerSlot: s.splitPickerSlot,
    showDock: s.showDock,
  };
}

export function App() {
  const snapshot = useStore((s) => s.snapshot);
  const bootError = useStore((s) => s.bootError);
  const showDock = useStore((s) => s.showDock);
  const authNotice = useStore((s) => s.authNotice);
  const ctx = useStore((s) => makeCtx(s as never), ctxEqual);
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
    let ro: ResizeObserver | null = null;
    const stageEl = document.querySelector(".workspace");
    if (typeof ResizeObserver !== "undefined" && stageEl) {
      ro = new ResizeObserver(() => syncFpLayoutNow(ctxRef.current));
      ro.observe(stageEl);
    }
    return () => {
      window.removeEventListener("commandroom:fp-resync", onResync);
      window.removeEventListener("commandroom:fp-force-resync", onForce);
      window.removeEventListener("resize", onResync);
      ro?.disconnect();
    };
  }, []);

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
