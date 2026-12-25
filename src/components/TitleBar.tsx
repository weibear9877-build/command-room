import * as api from "../lib/ipc";
import { setSplitMode, useStore } from "../lib/store";
import { applyTheme } from "../lib/theme";
import { Segmented } from "./common";
import { Icon } from "./Icons";
import { t } from "../i18n";

export function TitleBar() {
  const snapshot = useStore((s) => s.snapshot);
  const theme = useStore((s) => s.theme);
  const splitMode = useStore((s) => s.splitMode);
  const platform = snapshot?.platform ?? "";
  const isWindows = platform === "windows";
  const isMac = platform === "macos";

  return (
    <header className={`titlebar wx-drag-region ${isMac ? "is-mac" : ""}`}>
      <div className="titlebar-left wx-drag-region">
        <img src="/logos/app-logo.png" alt="" className="titlebar-logo" draggable={false} />
        <span className="titlebar-title">Helm</span>
      </div>
      <div className="titlebar-drag-space wx-drag-region" aria-hidden="true" />
      <div className="titlebar-right">
        {isWindows && snapshot && !snapshot.activeGroupId ? (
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
