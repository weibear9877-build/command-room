import { useStore, setSideMode, openSettings } from "../lib/store";
import { IosTabIcon } from "./Icons";
import { t } from "../i18n";

/**
 * v39.7（第 12 项）：桌面端最左侧 52px 竖图标栏（仿 PC 微信 / Pickle 竖栏）。
 * - 上半区：消息（带总未读红点角标）/ 通讯录 —— 切换侧栏显示「最近会话」或「通讯录」；
 * - 底部：同步（独立按钮，带已连接绿点 / 未连接灰点，直达设置→同步）/ 设置（打开 SettingsModal）；
 * - 图标直接复用 iOS 底栏的 IosTabIcon（细线 / 选中填充同一套），双端视觉统一。
 * 仅桌面端（非 platform-ios）渲染，iOS 仍用 IosShell 的底部 Tab 栏。
 */
export function DesktopRail() {
  const sideMode = useStore((s) => s.sideMode);
  const unread = useStore((s) => s.unread);
  const snapshot = useStore((s) => s.snapshot);
  const modal = useStore((s) => s.modal);

  let totalUnread = 0;
  for (const [k, v] of Object.entries(unread)) {
    if (v > 0 && (k.startsWith("acc:") || k.startsWith("group:"))) totalUnread += v;
  }

  const cf = snapshot?.cfSyncStatus;
  const webdav = snapshot?.settings?.webdav;
  const syncConnected = Boolean(
    cf?.connected ||
      snapshot?.settings?.cfSync?.enabled ||
      (webdav?.gdriveRefreshToken?.trim() && webdav?.gdriveClientId?.trim())
  );
  const settingsOpen = modal.kind === "settings";
  const syncActive = settingsOpen && modal.section === "sync";
  const settingsActive = settingsOpen && modal.section !== "sync";

  return (
    <nav className="desktop-rail" aria-label={t("主导航")}>
      <div className="rail-group rail-top">
        <button
          type="button"
          className={`rail-btn ${sideMode === "messages" ? "active" : ""}`}
          title={t("消息")}
          aria-label={t("消息")}
          aria-pressed={sideMode === "messages"}
          data-rail="messages"
          onClick={() => setSideMode("messages")}
        >
          <IosTabIcon name="messages" size={22} active={sideMode === "messages"} />
          {totalUnread > 0 ? <span className="rail-badge">{totalUnread > 99 ? "99+" : totalUnread}</span> : null}
        </button>
        <button
          type="button"
          className={`rail-btn ${sideMode === "contacts" ? "active" : ""}`}
          title={t("通讯录")}
          aria-label={t("通讯录")}
          aria-pressed={sideMode === "contacts"}
          data-rail="contacts"
          onClick={() => setSideMode("contacts")}
        >
          <IosTabIcon name="contacts" size={22} active={sideMode === "contacts"} />
        </button>
      </div>
      <div className="rail-group rail-bottom">
        <button
          type="button"
          className={`rail-btn ${syncActive ? "active" : ""}`}
          title={syncConnected ? t("同步（已连接）") : t("同步（未连接）")}
          aria-label={t("同步")}
          data-rail="sync"
          onClick={() => openSettings("sync")}
        >
          <IosTabIcon name="sync" size={22} active={syncActive} />
          <span
            className={`rail-dot ${syncConnected ? "on" : ""}`}
            title={syncConnected ? t("已连接") : t("未连接")}
            aria-hidden="true"
          />
        </button>
        <button
          type="button"
          className={`rail-btn ${settingsActive ? "active" : ""}`}
          title={t("设置")}
          aria-label={t("设置")}
          data-rail="settings"
          onClick={() => openSettings("general")}
        >
          <IosTabIcon name="settings" size={22} active={settingsActive} />
        </button>
      </div>
    </nav>
  );
}
