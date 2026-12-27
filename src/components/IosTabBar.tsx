import { setIosTab, useStore, type IosTab } from "../lib/store";
import { IosTabIcon, type IosTabIconName } from "./Icons";
import { t } from "../i18n";

/**
 * v37：iOS 微信风全屏底部四 Tab 栏（消息 · 通讯录 · 同步 · 设置）。
 * 铺满全宽（图标在上、小字在下、选中变蓝、未读红点角标、贴合 env(safe-area-inset-bottom)），
 * 取代 v36.2 的悬浮 Dock / 半边抽屉模式。
 */
export function IosTabBar() {
  const tab = useStore((s) => s.iosTab);
  const unread = useStore((s) => s.unread);
  let totalUnread = 0;
  for (const [k, v] of Object.entries(unread)) {
    if (v > 0 && (k.startsWith("acc:") || k.startsWith("group:"))) totalUnread += v;
  }
  const items: Array<{ key: IosTab; label: string; icon: IosTabIconName; badge: number }> = [
    { key: "messages", label: t("消息"), icon: "messages", badge: totalUnread },
    { key: "contacts", label: t("通讯录"), icon: "contacts", badge: 0 },
    { key: "sync", label: t("同步"), icon: "sync", badge: 0 },
    { key: "settings", label: t("设置"), icon: "settings", badge: 0 },
  ];
  return (
    <nav className="ios-tabbar" aria-label={t("底部导航")}>
      {items.map((it) => {
        const active = tab === it.key;
        return (
          <button
            key={it.key}
            type="button"
            className={`ios-tab ${active ? "active" : ""}`}
            aria-current={active ? "page" : undefined}
            onClick={() => setIosTab(it.key)}
          >
            <span className="ios-tab-icon">
              {/* v38（需求 16）：SF Symbols 极简风四 Tab 图标（未选中细描边线框，选中填充 / 加粗清晰态）。 */}
              <IosTabIcon name={it.icon} size={25} active={active} />
              {it.badge > 0 ? (
                <span className="ios-tab-badge">{it.badge > 99 ? "99+" : it.badge}</span>
              ) : null}
            </span>
            <span className="ios-tab-label">{it.label}</span>
          </button>
        );
      })}
    </nav>
  );
}
