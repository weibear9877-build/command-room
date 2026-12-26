import { useEffect, useMemo, useRef, useState } from "react";
import type { ProviderInfo } from "../types";
import { openSettings, setModal, setPlatformFilter, useStore } from "../lib/store";
import { ProviderLogo } from "./common";
import { Icon } from "./Icons";
import { t } from "../i18n";

const DAILY_PROVIDERS = ["muse", "hark", "cue"];

export function Dock() {
  const snapshot = useStore((s) => s.snapshot);
  const showDock = useStore((s) => s.showDock);
  const platformFilter = useStore((s) => s.platformFilter);
  const hiddenProviders = useStore((s) => s.hiddenProviders);
  const unread = useStore((s) => s.unread);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!moreOpen) return;
    const close = (ev: MouseEvent) => {
      if (moreRef.current && ev.target instanceof Node && moreRef.current.contains(ev.target)) return;
      setMoreOpen(false);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [moreOpen]);

  // v35.1：被「管理账号与平台」隐藏的平台不在 Dock 显示（与左栏列表 / + 号菜单一致）。
  const enabledProviders = useMemo(
    () => (snapshot?.providers ?? []).filter((p) => p.enabled && !hiddenProviders[p.id]),
    [snapshot, hiddenProviders]
  );
  const countByProvider = useMemo(() => {
    const m = new Map<string, number>();
    for (const a of snapshot?.accounts ?? []) m.set(a.providerId, (m.get(a.providerId) ?? 0) + 1);
    return m;
  }, [snapshot]);

  if (!snapshot || !showDock) return null;

  // Dock platforms: daily platforms (Muse / Hark / Cue) + any provider that actually has accounts configured.
  const dockProviders: ProviderInfo[] = [];
  const pushProv = (p: ProviderInfo | undefined) => {
    if (!p || dockProviders.some((x) => x.id === p.id)) return;
    dockProviders.push(p);
  };
  for (const id of DAILY_PROVIDERS) pushProv(enabledProviders.find((p) => p.id === id));
  for (const p of enabledProviders) {
    if ((countByProvider.get(p.id) ?? 0) > 0) pushProv(p);
  }
  const moreProviders = enabledProviders.filter((p) => !dockProviders.some((x) => x.id === p.id));

  const hasUnreadForProvider = (pid: string): boolean => {
    for (const [k, v] of Object.entries(unread)) {
      if (v > 0 && k.startsWith(`acc:${pid}:`)) return true;
    }
    return false;
  };
  const hasAnyUnread = Object.values(unread).some((v) => v > 0);

  return (
    <div className="dock-wrap" role="navigation" aria-label={t("底部 Dock")}>
      <div className="dock wx-drag-region">
        <div className="dock-group">
          <button
            type="button"
            className={`dock-item ${platformFilter === "all" ? "active" : ""}`}
            title={t("全部会话与群聊")}
            onClick={() => setPlatformFilter("all")}
          >
            <span className="dock-icon dock-icon-glyph dock-icon-all">
              <Icon name="chat" size={20} />
            </span>
            {hasAnyUnread ? <span className="dock-unread" /> : null}
            <span className="dock-dot" />
          </button>
          {dockProviders.map((p) => {
            const active = platformFilter === p.id;
            return (
              <button
                key={p.id}
                type="button"
                className={`dock-item ${active ? "active" : ""}`}
                title={`${p.shortName}${(countByProvider.get(p.id) ?? 0) > 0 ? ` (${countByProvider.get(p.id)})` : ""}`}
                onClick={() => setPlatformFilter(active ? "all" : p.id)}
              >
                <span className="dock-icon dock-icon-provider">
                  <ProviderLogo provider={p} size={32} className="dock-logo" />
                </span>
                {hasUnreadForProvider(p.id) ? <span className="dock-unread" /> : null}
                <span className="dock-dot" />
              </button>
            );
          })}
          <div className="dock-more-wrap" ref={moreRef}>
            <button type="button" className={`dock-item dock-more-btn ${moreOpen ? "active" : ""}`} title={t("更多平台与快捷操作")} onClick={() => setMoreOpen((v) => !v)}>
              <span className="dock-icon dock-icon-glyph">
                <Icon name="plus" size={20} strokeWidth={2} />
              </span>
              <span className="dock-dot" />
            </button>
            {moreOpen ? (
              <div className="dock-more-menu" onMouseDown={(ev) => ev.stopPropagation()}>
                {moreProviders.length > 0 ? (
                  <>
                    <div className="dock-menu-title">{t("更多平台")}</div>
                    {moreProviders.map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        className={`ctx-item ${platformFilter === p.id ? "active" : ""}`}
                        onClick={() => {
                          setPlatformFilter(p.id);
                          setMoreOpen(false);
                        }}
                      >
                        <ProviderLogo provider={p} size={16} />
                        <span>{p.shortName}</span>
                        <span className="ctx-item-meta">{countByProvider.get(p.id) ?? 0}</span>
                      </button>
                    ))}
                    <div className="ctx-sep" />
                  </>
                ) : null}
                <div className="dock-menu-title">{t("快捷操作")}</div>
                <button
                  type="button"
                  className="ctx-item"
                  onClick={() => {
                    setMoreOpen(false);
                    void setModal({ kind: "group" });
                  }}
                >
                  <Icon name="group" size={15} />
                  <span>{t("发起多 AI 群聊")}</span>
                </button>
                {/* v35.2：Dock 菜单同样提供「新增自定义平台」入口（复用同一个 CustomProviderModal 表单） */}
                <button
                  type="button"
                  className="ctx-item dock-add-custom-provider"
                  onClick={() => {
                    setMoreOpen(false);
                    void setModal({ kind: "customProvider" });
                  }}
                >
                  <Icon name="plus" size={15} />
                  <span>{t("新增自定义平台")}</span>
                </button>
                {[...dockProviders, ...moreProviders].map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    className="ctx-item"
                    onClick={() => {
                      setMoreOpen(false);
                      void setModal({ kind: "account", mode: "add", providerId: p.id });
                    }}
                  >
                    <ProviderLogo provider={p} size={15} />
                    <span>{t("新增 {0} 账号", p.shortName)}</span>
                  </button>
                ))}
              </div>
            ) : null}
          </div>
        </div>
        <div className="dock-sep" aria-hidden="true" />
        <div className="dock-group">
          <button type="button" className="dock-item" title={t("设置")} onClick={() => openSettings("general")}>
            <span className="dock-icon dock-icon-glyph">
              <Icon name="settings" size={20} />
            </span>
            <span className="dock-dot" />
          </button>
        </div>
      </div>
    </div>
  );
}
