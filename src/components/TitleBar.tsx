import * as api from "../lib/ipc";
import { setSidebarCollapsed, setSplitMode, useStore } from "../lib/store";
import { applyTheme } from "../lib/theme";
import { Segmented } from "./common";
import { Icon } from "./Icons";
import { t } from "../i18n";

export function TitleBar() {
  const snapshot = useStore((s) => s.snapshot);
  const theme = useStore((s) => s.theme);
  const splitMode = useStore((s) => s.splitMode);
  const splitSelectedSlots = useStore((s) => s.splitSelectedSlots);
  const splitSlots = useStore((s) => s.splitSlots);
  const sidebarCollapsed = useStore((s) => s.sidebarCollapsed);
  const platform = snapshot?.platform ?? "";
  const isWindows = platform === "windows";
  const isMac = platform === "macos";
  // v35：iOS 端抽屉式账号栏开关（☰ / 收起）。
  const isIos = platform === "ios";
  const canOpenSplit = Boolean(isWindows && snapshot && !snapshot.activeGroupId);
  // v33.0：「4 选 2 → 2 分屏」与「2 选 1 → 进入单屏」确认按钮（只统计选中且真实的格）。
  // v36.1：4 分屏下勾选 1 格 → 顶栏直接出现「转入单屏」；勾选 2 格 →「转入 2 分屏」（原有操作保留）。
  const selectedCount = splitSelectedSlots.filter((i) => Boolean(splitSlots[i])).length;
  const showTo1From4 = canOpenSplit && splitMode === 4 && selectedCount === 1;
  const showTo2 = canOpenSplit && splitMode === 4 && selectedCount === 2;
  const showPickHint = canOpenSplit && splitMode === 4 && selectedCount > 2;
  const showTo1 = canOpenSplit && splitMode === 2 && selectedCount === 1;

  return (
    <header className={`titlebar wx-drag-region ${isMac ? "is-mac" : ""}`}>
      <div className="titlebar-left wx-drag-region">
        {isIos ? (
          <button
            type="button"
            className="tb-icon-btn ios-drawer-btn"
            title={sidebarCollapsed ? t("展开账号栏") : t("收起账号栏")}
            aria-label={sidebarCollapsed ? t("展开账号栏") : t("收起账号栏")}
            onClick={() => setSidebarCollapsed(!sidebarCollapsed)}
          >
            <Icon name={sidebarCollapsed ? "panel-left" : "close"} size={18} />
          </button>
        ) : null}
        <img src="/logos/app-logo.png" alt="" className="titlebar-logo" decoding="async" draggable={false} />
        <span className="titlebar-title">Alan</span>
      </div>
      <div className="titlebar-drag-space wx-drag-region" aria-hidden="true" />
      <div className="titlebar-right">
        {isWindows && snapshot && !snapshot.activeGroupId ? (
          <span className="titlebar-split-seg">
            <Segmented
              ariaLabel={t("多开分屏布局")}
              value={splitMode}
              onChange={(v) => setSplitMode(v as 1 | 2 | 4)}
              options={[
                { value: 1, label: t("单屏"), title: t("单屏") },
                { value: 2, label: t("2分屏"), title: t("2分屏") },
                { value: 4, label: t("4分屏"), title: t("4分屏") },
              ]}
            />
          </span>
        ) : null}
        {showTo1From4 ? (
          <button
            type="button"
            className="split-confirm-btn"
            onClick={() => setSplitMode(1)}
            title={t("直接进入单屏并显示勾选的这个账号")}
          >
            {t("转入单屏")}
          </button>
        ) : null}
        {showTo2 ? (
          <button
            type="button"
            className="split-confirm-btn"
            onClick={() => setSplitMode(2)}
            title={t("把选中的 2 个格子带入 2 分屏")}
          >
            {t("转入 2 分屏")}
          </button>
        ) : null}
        {showPickHint ? (
          <button
            type="button"
            className="split-confirm-btn"
            disabled
            title={t("只选 1 格可转入单屏，只选 2 格可转入 2 分屏")}
          >
            {t("请只选 1 格或 2 格 · {0}", selectedCount)}
          </button>
        ) : null}
        {showTo1 ? (
          <button
            type="button"
            className="split-confirm-btn"
            onClick={() => setSplitMode(1)}
            title={t("进入单屏并显示选中的那个账号")}
          >
            {t("进入单屏")}
          </button>
        ) : null}
        <button
          type="button"
          className="tb-icon-btn"
          title={theme === "dark" ? t("切到浅色") : t("切到深色")}
          onClick={() => {
            const next = theme === "dark" ? "light" : "dark";
            applyTheme(next, true);
            // store holds theme for re-render
            import("../lib/store").then((m) => m.setState({ theme: next }));
          }}
        >
          <Icon name={theme === "dark" ? "sun" : "moon"} size={15} />
        </button>
        {isWindows ? (
          <div className="win-controls">
            <button type="button" className="win-btn" title={t("最小化")} onClick={() => void api.windowControl("minimize").catch(() => {})}>
              <Icon name="minimize" size={13} />
            </button>
            <button type="button" className="win-btn" title={t("最大化 / 还原")} onClick={() => void api.windowControl("toggle_maximize").catch(() => {})}>
              <Icon name="maximize" size={12} />
            </button>
            <button type="button" className="win-btn close" title={t("关闭")} onClick={() => void api.windowControl("close").catch(() => {})}>
              <Icon name="close" size={13} />
            </button>
          </div>
        ) : null}
      </div>
    </header>
  );
}
