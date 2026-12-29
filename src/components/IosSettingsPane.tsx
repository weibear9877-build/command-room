import { useEffect, useState } from "react";
import * as api from "../lib/ipc";
import { acceptSnapshot, getReplyNotifyHideDetail, notifyInlineError, setReplyNotifyHideDetail, setState, useStore } from "../lib/store";
import { applyTheme } from "../lib/theme";
import { requestLocalNotifyPermission } from "../lib/localNotify";
import { getLanguage, setLanguage, t } from "../i18n";
import { Segmented, Switch } from "./common";
import { Icon } from "./Icons";
import { ProtoFontCard, MediaCachePane, ReplySoundControl } from "./SettingsModal";
import { ProxyPoolModal } from "./ProxyPoolModal";

export type IosSettingsSub = null | "general" | "appearance" | "mediaCache" | "proxy" | "notify" | "about";

export function iosSettingsSubTitle(sub: IosSettingsSub): string {
  if (sub === "general") return t("常规");
  if (sub === "appearance") return t("外观");
  if (sub === "mediaCache") return t("协议缓存");
  if (sub === "proxy") return t("代理池");
  if (sub === "notify") return t("消息提醒");
  if (sub === "about") return t("关于 Alan");
  return t("设置");
}

/** v37：iOS 设置根页「云同步」状态（Cloudflare 实时同步已连上 / 已开启，或已授权 Google Drive）。 */
function cloudSyncStateText(snapshot: import("../types").ManagerSnapshot): { connected: boolean; text: string } {
  const cf = snapshot.cfSyncStatus;
  const w = snapshot.settings?.webdav;
  if (cf?.connected) return { connected: true, text: t("已连接") };
  if (snapshot.settings?.cfSync?.enabled) return { connected: true, text: t("已连接") };
  if (w?.gdriveRefreshToken?.trim() && w?.gdriveClientId?.trim()) return { connected: true, text: t("已连接") };
  return { connected: false, text: t("未连接") };
}

// v37：本地消息提醒开关（与桌面端同一套后端字段 localReplyNotifyEnabled；点一下立刻保存生效）
function IosLocalNotifyCell() {
  const snapshot = useStore((s) => s.snapshot);
  const settings = snapshot?.settings;
  const [localNotify, setLocalNotify] = useState(settings?.localReplyNotifyEnabled !== false);
  const [hint, setHint] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setLocalNotify(settings?.localReplyNotifyEnabled !== false);
  }, [settings?.localReplyNotifyEnabled]);

  const toggle = async (next: boolean) => {
    if (busy) return;
    const prev = localNotify;
    setLocalNotify(next);
    setHint("");
    setBusy(true);
    try {
      if (next) {
        const perm = await requestLocalNotifyPermission();
        if (perm === "granted") setHint(t("已授权本地通知：新回复到达时会弹本地通知并轻量震动"));
        else if (perm === "denied") setHint(t("系统通知权限被拒绝：仅保留轻量震动与未读角标（可在系统设置里重新允许通知）"));
        else if (perm === "unsupported") setHint(t("当前环境不支持系统本地通知：新回复到达时会轻量震动并显示未读角标"));
        else setHint(t("消息提醒已开启（新回复到达时轻量提示）"));
      } else {
        setHint(t("消息提醒已关闭：不再触发本地通知与震动，未读角标照常显示"));
      }
      const s = settings;
      if (s) {
        const snap = await api.updateAppSettings({
          minimizeToTray: Boolean(s.minimizeToTray),
          globalShortcut: s.globalShortcut ?? "",
          localReplyNotifyEnabled: next,
        });
        acceptSnapshot(snap);
      }
    } catch (err) {
      setLocalNotify(prev);
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="ios-cell-switch">
      <div className="ios-cell-switch-main">
        <span className="ios-cell-label">{t("消息提醒")}</span>
        {hint ? <span className="ios-cell-hint">{hint}</span> : null}
      </div>
      <Switch checked={localNotify} onChange={(v) => void toggle(v)} disabled={busy} />
    </div>
  );
}

// v39.6.5：隐藏通知内容（类似微信）——与桌面端共用同一 localStorage 开关，切换立即生效。
function IosReplyNotifyPrivacyCell() {
  const [hideDetail, setHideDetail] = useState(() => getReplyNotifyHideDetail());
  return (
    <div className="ios-cell-switch">
      <div className="ios-cell-switch-main">
        <span className="ios-cell-label">{t("隐藏通知内容（类似微信）")}</span>
        <span className="ios-cell-hint">{t("开启后通知只显示发送者/账号名，正文固定为「发来一条新消息」，不显示具体聊天内容")}</span>
      </div>
      <Switch checked={hideDetail} onChange={(v) => setHideDetail(setReplyNotifyHideDetail(v))} />
    </div>
  );
}

/**
 * v39.7：iOS 设置二级菜单「消息提醒 >」——统一归拢三项：
 * 1) 消息提醒总开关（本地通知权限 + 轻量震动）
 * 2) 回复提示音（含试听与静音）
 * 3) 隐藏通知内容（类似微信，不显示正文）
 */
function IosNotifySub() {
  return (
    <div className="settings-pane ios-settings-sub">
      <div className="card">
        <IosLocalNotifyCell />
      </div>
      <div className="card">
        <div className="ios-reply-sound-cell">
          <div className="ios-reply-sound-title">{t("回复提示音")}</div>
          <div className="ios-cell-hint">{t("选择 AI 回复到达时的提示音音色，切换后立即生效并自动记忆")}</div>
          <ReplySoundControl />
        </div>
      </div>
      <div className="card">
        <IosReplyNotifyPrivacyCell />
      </div>
    </div>
  );
}

// v37：iOS 常规子页（界面语言 / 界面缩放 / 协议聊天字体；已彻底移除电脑端专属项与指纹内核）
function IosGeneralSub() {
  const snapshot = useStore((s) => s.snapshot);
  const settings = snapshot?.settings;
  const [language, setLang] = useState(getLanguage());
  const [zoom, setZoom] = useState(Number(settings?.uiZoomPercent ?? 100));

  useEffect(() => {
    if (settings) setZoom(Number(settings.uiZoomPercent ?? 100));
  }, [settings?.uiZoomPercent]);

  return (
    <div className="settings-pane ios-settings-sub">
      <div className="card">
        <div className="kv-row">
          <span className="kv-label">{t("界面语言")}</span>
          <select
            className="input select"
            value={language}
            onChange={(ev) => {
              const next = ev.target.value === "en" ? "en" : "zh-CN";
              setLanguage(next);
              setLang(next);
              void api.setAppLanguage(next).catch(() => {});
              setState({});
            }}
          >
            <option value="zh-CN">简体中文</option>
            <option value="en">English</option>
          </select>
        </div>
        <div className="kv-row">
          <span className="kv-label">{t("界面缩放")}</span>
          <Segmented
            ariaLabel={t("界面缩放")}
            value={zoom}
            onChange={(v) => {
              setZoom(v);
              void api
                .setUiZoom(v, true)
                .then(acceptSnapshot)
                .catch((err) => notifyInlineError(err));
            }}
            options={[80, 90, 100, 110, 125].map((v) => ({ value: v, label: `${v}%` }))}
          />
        </div>
      </div>
      <ProtoFontCard collapsible />
    </div>
  );
}

function IosAppearanceSub() {
  const theme = useStore((s) => s.theme);
  return (
    <div className="settings-pane ios-settings-sub">
      <div className="card">
        <div className="kv-row">
          <span className="kv-label">{t("外观主题")}</span>
          <Segmented
            ariaLabel={t("外观主题")}
            value={theme}
            onChange={(v) => {
              applyTheme(v, true);
              setState({ theme: v });
            }}
            options={[
              { value: "light", label: t("浅色") },
              { value: "dark", label: t("深色") },
            ]}
          />
        </div>
        <div className="card-sub">{t("苹果极简界面：纯实底不透明（零毛玻璃），浅色 / 深色两套配色。")}</div>
      </div>
    </div>
  );
}

function IosAboutSub() {
  return (
    <div className="ios-settings-about">
      <img src="/logos/app-logo.png" alt="" draggable={false} />
      <div className="ios-settings-about-name">Alan</div>
      <div className="ios-settings-about-ver">v39.7</div>
      <div>{t("iOS 纯协议版 · 消息 / 通讯录 / 同步 / 设置")}</div>
    </div>
  );
}

/**
 * v37：iOS 设置页（微信风分段白卡 + › 右箭头）。
 * 主页面：云同步（绿点 已连接 / 灰点 未连接）› / 常规 › / 外观 › / 本地消息提醒 开关 / 关于 Alan v39.7 ›。
 * 彻底移除：电脑指纹内核、手机指纹内核、关闭最小化到系统托盘、全局呼出/隐藏快捷键、文件下载位置、防止电脑休眠。
 */
export function IosSettingsPane({
  sub,
  onSub,
  onOpenSync,
}: {
  sub: IosSettingsSub;
  onSub: (sub: IosSettingsSub) => void;
  onOpenSync: () => void;
}) {
  const snapshot = useStore((s) => s.snapshot);
  const theme = useStore((s) => s.theme);
  if (!snapshot) return null;
  if (sub === "general") return <IosGeneralSub />;
  if (sub === "appearance") return <IosAppearanceSub />;
  if (sub === "mediaCache") return <MediaCachePane hideDirectory />;
  // v39.6.5：iOS 设置 → 全局代理池（后端代理池命令双端通用，复用桌面 <ProxyPoolModal />）。
  if (sub === "proxy") {
    return (
      <div className="ios-proxy-page">
        <ProxyPoolModal />
      </div>
    );
  }
  if (sub === "notify") return <IosNotifySub />;
  if (sub === "about") return <IosAboutSub />;

  const sync = cloudSyncStateText(snapshot);
  return (
    <div className="ios-settings">
      <div className="ios-settings-card">
        <button type="button" className="ios-cell" onClick={onOpenSync}>
          <span className="ios-cell-label">{t("云同步")}</span>
          <span className="ios-cell-value">
            <i className={`ios-cell-dot ${sync.connected ? "on" : ""}`} />
            {sync.text}
          </span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
      </div>
      <div className="ios-settings-card">
        <button type="button" className="ios-cell" onClick={() => onSub("general")}>
          <span className="ios-cell-label">{t("常规")}</span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
        <button type="button" className="ios-cell" onClick={() => onSub("appearance")}>
          <span className="ios-cell-label">{t("外观")}</span>
          <span className="ios-cell-value">{theme === "dark" ? t("深色") : t("浅色")}</span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
        <button type="button" className="ios-cell" onClick={() => onSub("mediaCache")}>
          <span className="ios-cell-label">{t("协议缓存")}</span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
        <button type="button" className="ios-cell" onClick={() => onSub("notify")}>
          <span className="ios-cell-label">{t("消息提醒")}</span>
          <span className="ios-cell-value">
            {snapshot.settings?.localReplyNotifyEnabled !== false ? t("已开启") : t("已关闭")}
          </span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
        <button type="button" className="ios-cell" onClick={() => onSub("proxy")}>
          <span className="ios-cell-label">{t("代理池")}</span>
          <span className="ios-cell-value">{t("{0} 个池", snapshot.proxyPools?.length ?? 0)}</span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
      </div>
      <div className="ios-settings-card">
        <button type="button" className="ios-cell" onClick={() => onSub("about")}>
          <span className="ios-cell-label">{t("关于 Alan")}</span>
          <span className="ios-cell-value">v39.7</span>
          <Icon name="chevron-right" size={15} strokeWidth={2.2} className="ios-cell-arrow" />
        </button>
      </div>
    </div>
  );
}
