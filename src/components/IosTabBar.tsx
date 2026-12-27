import { setPlatformFilter, setSidebarCollapsed, openSettings, useStore } from "../lib/store";
import { Icon, type IconName } from "./Icons";
import { t } from "../i18n";

/**
 * v36.2：iOS 苹果极简风底部快捷切换栏（单聊 / 群聊 / 同步 / 设置）。
 * 纯实底 + 细分隔线（不用重度 backdrop-filter），适配 safe-area-inset-bottom；
 * 在「单聊 / 群聊」Tab 上显示未读计数角标（与列表里的未读红点一致）。
 */
export function IosTabBar() {
  const snapshot = useStore((s) => s.snapshot);
  const unread = useStore((s) => s.unread);
  const platformFilter = useStore((s) => s.platformFilter);
  const modal = useStore((s) => s.modal);
  if (!snapshot) return null;

  const settingsSection = modal.kind === "settings" ? modal.section : "";
  let directUnread = 0;
  let groupUnread = 0;
  for (const [k, v] of Object.entries(unread)) {
    if (v <= 0) continue;
    if (k.startsWith("acc:")) directUnread += v;
    else if (k.startsWith("group:")) groupUnread += v;
  }

  const inSettings = Boolean(settingsSection);
  const isDirect = !inSettings && platformFilter !== "group";
  const isGroup = !inSettings && platformFilter === "group";
  const isSync = settingsSection === "sync";
  const isSettings = inSettings && settingsSection !== "sync";

  const openList = (filter: "all" | "group") => {
    setPlatformFilter(filter);
    setSidebarCollapsed(false);
  };

  const items: Array<{
    key: string;
    label: string;
    icon: IconName;
    active: boolean;
    unread: number;
    onClick: () => void;
  }> = [
    {
      key: "direct",
      label: t("单聊"),
      icon: "chat",
      active: isDirect,
      unread: directUnread,
      onClick: () => openList("all"),
    },
    {
      key: "group",
      label: t("群聊"),
      icon: "group",
      active: isGroup,
      unread: groupUnread,
      onClick: () => openList("group"),
    },
    {
      key: "sync",
      label: t("同步"),
      icon: "sync",
      active: isSync,
      unread: 0,
      onClick: () => openSettings("sync"),
    },
    {
      key: "settings",
      label: t("设置"),
      icon: "settings",
      active: isSettings,
      unread: 0,
      onClick: () => openSettings("general"),
    },
  ];

  return (
    <nav className="ios-tabbar" aria-label={t("底部快捷栏")}>
      {items.map((item) => (
        <button
          key={item.key}
          type="button"
          className={`ios-tab ${item.active ? "active" : ""}`}
          onClick={item.onClick}
        >
          <span className="ios-tab-icon">
            <Icon name={item.icon} size={22} />
            {item.unread > 0 ? (
              <span className="ios-tab-badge">{item.unread > 99 ? "99+" : item.unread}</span>
            ) : null}
          </span>
          <span className="ios-tab-label">{item.label}</span>
        </button>
      ))}
    </nav>
  );
}
