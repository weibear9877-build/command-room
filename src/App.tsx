import { lazy, Suspense, useEffect, useRef, type CSSProperties } from "react";
import { clampSidebarWidth, initApp, setSidebarCollapsed, setSidebarWidth, setState, useStore, type AppState } from "./lib/store";
import {
  installWindowRuntime,
  forceFpLayoutResync,
  syncFpLayoutNow,
  buildFpSyncContext,
  fpCtxEqual,
  type FpSyncContext,
} from "./lib/fp";
import { Icon } from "./components/Icons";
import { TitleBar } from "./components/TitleBar";
import { Sidebar } from "./components/Sidebar";
import { DesktopRail } from "./components/DesktopRail";
import { Stage } from "./components/Stage";
import { Dock } from "./components/Dock";
import { ConfirmModal } from "./components/ConfirmModal";
import { Spinner } from "./components/common";
import { t } from "./i18n";

// v39.7.5：弹窗 / iOS 外壳全部改为 React.lazy 按需加载——桌面端永远不加载 IosShell（56 KB），
// 不点设置 / 不改账号 / 不进管理页就不加载对应弹窗（SettingsModal 58 KB + KernelModal 59 KB 等），
// 首屏主包只留桌面主界面，大幅减少解析与常驻内存。
const IosShell = lazy(() => import("./components/IosShell").then((m) => ({ default: m.IosShell })));
const AccountModal = lazy(() => import("./components/AccountModal").then((m) => ({ default: m.AccountModal })));
const GroupModal = lazy(() => import("./components/GroupModal").then((m) => ({ default: m.GroupModal })));
const SettingsModal = lazy(() => import("./components/SettingsModal").then((m) => ({ default: m.SettingsModal })));
const AuthModal = lazy(() => import("./components/AuthModal").then((m) => ({ default: m.AuthModal })));
const ManageModal = lazy(() => import("./components/ManageModal").then((m) => ({ default: m.ManageModal })));
const CustomProviderModal = lazy(() => import("./components/CustomProviderModal").then((m) => ({ default: m.CustomProviderModal })));

function ctxEqual(a: FpSyncContext, b: FpSyncContext): boolean {
  return fpCtxEqual(a, b);
}

function makeCtx(s: AppState): FpSyncContext {
  return buildFpSyncContext(s);
}

// v33.2：左侧账号栏右边缘拖拽调宽分割条（col-resize 光标，悬停轻微高亮；双击恢复默认宽度）。
// 同时承担「边缘悬停浮出收起按钮」：左栏展开时在右边缘垂直居中浮出 ◀ 胶囊（tooltip「收起账号栏」）；
// 左栏折叠后在最左边缘保留一条极窄隐形感应区，悬停时浮出 ▶ 胶囊（tooltip「展开账号栏」）。
function SidebarEdge() {
  const width = useStore((s) => s.sidebarWidth);
  const collapsed = useStore((s) => s.sidebarCollapsed);
  if (collapsed) {
    return (
      <div className="sb-expand-edge">
        <button
          type="button"
          className="sb-edge-btn expand"
          title={t("展开账号栏")}
          aria-label={t("展开账号栏")}
          onClick={() => setSidebarCollapsed(false)}
        >
          <Icon name="chevron-right" size={12} strokeWidth={2.6} />
        </button>
      </div>
    );
  }
  return (
    <div
      className="sb-resize-handle"
      role="separator"
      aria-orientation="vertical"
      aria-label={t("拖动调整左侧账号栏宽度")}
      title={t("拖动调整左侧账号栏宽度（双击恢复默认）")}
      onDoubleClick={() => setSidebarWidth(278, false)}
      onPointerDown={(ev) => {
        if (ev.button !== 0) return;
        ev.preventDefault();
        const startX = ev.clientX;
        const startWidth = width;
        const target = ev.currentTarget as HTMLElement;
        try {
          target.setPointerCapture(ev.pointerId);
        } catch {
          // ignore
        }
        document.body.classList.add("sb-resizing");
        const onMove = (e: PointerEvent) => {
          setSidebarWidth(clampSidebarWidth(startWidth + (e.clientX - startX)), true);
        };
        const onUp = (e: PointerEvent) => {
          try {
            target.releasePointerCapture(e.pointerId);
          } catch {
            // ignore
          }
          document.body.classList.remove("sb-resizing");
          window.removeEventListener("pointermove", onMove);
          window.removeEventListener("pointerup", onUp);
          window.removeEventListener("pointercancel", onUp);
        };
        window.addEventListener("pointermove", onMove);
        window.addEventListener("pointerup", onUp);
        window.addEventListener("pointercancel", onUp);
      }}
    >
      <button
        type="button"
        className="sb-edge-btn collapse"
        title={t("收起账号栏")}
        aria-label={t("收起账号栏")}
        onPointerDown={(ev) => ev.stopPropagation()}
        onClick={(ev) => {
          ev.stopPropagation();
          setSidebarCollapsed(true);
        }}
      >
        <Icon name="chevron-left" size={12} strokeWidth={2.6} />
      </button>
    </div>
  );
}

export function App() {
  // v39.7.1：不再整对象订阅 s.snapshot（流式吐字 / 后台账号更新都会重建 snapshot 引用，导致整棵根组件陪跑重绘）；
  // App 自身只用到 platform / uiZoomPercent / 是否已有快照这三个标量，逐个订阅用 Object.is 比较，值不变就不重绘。
  const platform = useStore((s) => s.snapshot?.platform ?? "");
  const hasSnapshot = useStore((s) => s.snapshot !== null);
  const uiZoomRaw = useStore((s) => Number(s.snapshot?.settings?.uiZoomPercent ?? 100));
  const bootError = useStore((s) => s.bootError);
  const showDock = useStore((s) => s.showDock);
  // v39.7.5：语言切换后自增 → App 重渲染整棵界面（lazy 英文词典生效）。
  const langEpoch = useStore((s) => s.langEpoch);
  const authNotice = useStore((s) => s.authNotice);
  const sidebarWidth = useStore((s) => s.sidebarWidth);
  const sidebarCollapsed = useStore((s) => s.sidebarCollapsed);
  const sidebarWidthCustom = useStore((s) => s.sidebarWidthCustom);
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
    // v39.7.5：resize / ResizeObserver 用 rAF 节流并在停手后补一次——拖动窗口 / 拖侧栏时不每帧都调 IPC。
    let resyncRaf: number | null = null;
    let resyncTrail: number | null = null;
    const scheduleResync = () => {
      if (resyncRaf === null) {
        resyncRaf = requestAnimationFrame(() => {
          resyncRaf = null;
          forceFpLayoutResync(ctxRef.current);
        });
      }
      if (resyncTrail !== null) window.clearTimeout(resyncTrail);
      resyncTrail = window.setTimeout(() => {
        resyncTrail = null;
        forceFpLayoutResync(ctxRef.current);
      }, 180);
    };
    const onResync = () => scheduleResync();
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
      if (!ro) ro = new ResizeObserver(() => scheduleResync());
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
    // and kept the renderer busy).
    // v36.2 流畅度：原 800ms 无条件重新扫描 DOM 改为 4s 且仅在窗口可见时执行（切回前台立即补一次），
    // 避免后台/空闲时白吃 CPU。
    const reattachTimer = window.setInterval(() => {
      if (document.visibilityState === "visible") syncObserved();
    }, 4000);
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") syncObserved();
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    // v32.2: DPI / display scale changes (125% ↔ 150% ↔ 100%, moving between monitors).
    let dprQuery: MediaQueryList | null = null;
    const onDprChange = () => {
      bindDpr();
      scheduleResync();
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
      if (resyncRaf !== null) cancelAnimationFrame(resyncRaf);
      if (resyncTrail !== null) window.clearTimeout(resyncTrail);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      if (dprQuery) dprQuery.removeEventListener("change", onDprChange);
      ro?.disconnect();
    };
  }, []);

  // v32.2: stage changes (protocol ↔ web, split ↔ single, account switch) re-attach observers too.
  useEffect(() => {
    window.dispatchEvent(new CustomEvent("commandroom:fp-force-resync"));
  }, [ctx.stageKind, ctx.splitMode, ctx.activeAccount?.uuid]);

  const isIosPlatform = platform === "ios";
  // v39.7：iOS 界面缩放（70%–150% 任意整数百分比）——原生 WKWebView.set_zoom 会让 CSS 视口宽度不变而界面跑出屏幕外。
  // 改为在根容器 .app 按 100%/scale 反算逻辑宽高并等比 scale（origin 0 0），视觉上严丝合缝贴合屏幕宽度与可视高度，
  // 顶栏 / 列表 / 弹窗 / 底部 Tab 栏全部随容器一起缩放，绝不横向溢出；
  // v39.7.1：把 scale 写入 --ios-zoom，CSS 里被缩放的 env() 安全区（刘海 / 底部 Home 条）同步除以 scale，视觉高度还原真机。
  const iosZoom = isIosPlatform && Number.isFinite(uiZoomRaw) ? Math.min(150, Math.max(70, Math.round(uiZoomRaw))) / 100 : 1;
  const iosZoomActive = isIosPlatform && Math.abs(iosZoom - 1) > 0.001;
  const iosZoomStyle: CSSProperties | null = iosZoomActive
    ? ({
        width: `calc(100vw / ${iosZoom})`,
        height: `calc(var(--ios-vv-height, 100dvh) / ${iosZoom})`,
        transform: `translate3d(0, var(--ios-vv-top, 0px), 0) scale(${iosZoom})`,
        transformOrigin: "0 0",
        overflow: "hidden",
        "--ios-zoom": String(iosZoom),
      } as CSSProperties)
    : null;
  // v37：iOS 端改为全屏四 Tab 外壳（IosShell），不再渲染 TitleBar / Sidebar / Dock。
  const dockVisible = isIosPlatform ? false : showDock;
  const modal = useStore((s) => s.modal);
  const confirm = useStore((s) => s.confirm);
  const clearNotice = () => setState({ authNotice: null });

  return (
    <div
      className={`app platform-${platform || "unknown"} ${dockVisible ? "with-dock" : "no-dock"} ${sidebarCollapsed ? "sb-collapsed" : ""}`}
      data-sb-custom={sidebarWidthCustom ? "1" : "0"}
      data-ios-zoom={iosZoomActive ? "1" : "0"}
      data-lang-epoch={langEpoch}
      style={{ "--sb-width": `${sidebarWidth}px`, ...(iosZoomStyle ?? {}) } as CSSProperties}
    >
      {isIosPlatform ? (
        <Suspense fallback={null}>
          <IosShell />
        </Suspense>
      ) : (
        <>
          <TitleBar />
          <div className="workspace">
            <DesktopRail />
            <Sidebar />
            <SidebarEdge />
            <Stage />
          </div>
          <Dock />
        </>
      )}
      <Suspense fallback={null}>
        {modal.kind === "account" ? <AccountModal mode={modal.mode} providerId={modal.providerId} account={modal.account} /> : null}
        {modal.kind === "group" ? <GroupModal group={modal.group} /> : null}
        {modal.kind === "settings" && !isIosPlatform ? <SettingsModal /> : null}
        {modal.kind === "auth" ? <AuthModal /> : null}
        {modal.kind === "manage" ? <ManageModal /> : null}
        {modal.kind === "customProvider" ? <CustomProviderModal /> : null}
      </Suspense>
      {confirm ? <ConfirmModal /> : null}

      {!hasSnapshot && !bootError ? (
        <div className="boot-screen">
          <Spinner size={22} />
          <div>正在加载 Alan…</div>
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
