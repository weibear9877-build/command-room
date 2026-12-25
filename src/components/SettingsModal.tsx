import { useEffect, useState } from "react";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  closeModal,
  notifyInlineError,
  setShowDock,
  setState,
  useStore,
  type SettingsSection,
} from "../lib/store";
import { applyTheme } from "../lib/theme";
import { getLanguage, setLanguage, t, tBackend } from "../i18n";
import {
  applyProtoChatFontVars,
  PROTO_FONT_DEFAULT,
  PROTO_FONT_FAMILIES,
  PROTO_FONT_SIZES,
  protoFontFamilyCss,
  protoFontFamilyLabel,
  protoFontSanitizeName,
  saveProtoChatFont,
  type ProtoChatFontSettings,
} from "../lib/protoFont";
import { Modal, Segmented, Switch } from "./common";
import { Icon } from "./Icons";
import { KernelModal } from "./KernelModal";
import { ProxyPoolModal } from "./ProxyPoolModal";

const NAV_ITEMS: Array<{ id: SettingsSection; label: string; icon: "settings" | "sun" | "fingerprint" | "globe" | "bolt" }> = [
  { id: "general", label: t("常规"), icon: "settings" },
  { id: "appearance", label: t("外观"), icon: "sun" },
  { id: "kernel", label: t("指纹内核"), icon: "fingerprint" },
  { id: "proxy", label: t("代理池"), icon: "globe" },
  { id: "optimize", label: t("后台优化"), icon: "bolt" },
];

function ProtoFontCard() {
  const [font, setFont] = useState<ProtoChatFontSettings>(() => {
    try {
      return JSON.parse(localStorage.getItem("commandroom.protoChatFont.v1") || "null") ?? { ...PROTO_FONT_DEFAULT };
    } catch {
      return { ...PROTO_FONT_DEFAULT };
    }
  });
  const [customDraft, setCustomDraft] = useState(font.customName);
  const update = (next: ProtoChatFontSettings) => {
    const clean = { ...next, customName: protoFontSanitizeName(next.customName) };
    setFont(clean);
    saveProtoChatFont(clean);
  };
  const famCss = protoFontFamilyCss(font.family, font.customName);
  const sizeIdx = PROTO_FONT_SIZES.indexOf(font.size);
  return (
    <div className="card proto-font-card">
      <div className="card-title">{t("协议聊天字体格式与字号")}</div>
      <div className="card-sub">{t("全局作用于 Cue / Muse / Hark / Dot 等所有协议聊天正文，即时生效并自动记忆")}</div>
      <div className="kv-row">
        <span className="kv-label">{t("字体格式")}</span>
        <select
          className="input select"
          value={font.family}
          onChange={(ev) => update({ ...font, family: ev.target.value })}
          style={{ fontFamily: protoFontFamilyCss(font.family, font.customName) }}
        >
          {PROTO_FONT_FAMILIES.map((f) => (
            <option key={f.id} value={f.id} style={{ fontFamily: f.css }}>
              {f.label}
            </option>
          ))}
          <option value="custom">{t("自定义字体（在下方输入字体名）")}</option>
        </select>
      </div>
      <div className="kv-row">
        <span className="kv-label">{t("自定义字体名")}</span>
        <div className="row-input">
          <input
            className="input grow"
            maxLength={48}
            placeholder={t("任意已安装字体，如：华文中宋 / 仿宋_GB2312")}
            value={customDraft}
            onChange={(ev) => setCustomDraft(ev.target.value)}
          />
          <button
            type="button"
            className={`btn sm ${font.family === "custom" ? "primary" : ""}`}
            disabled={!customDraft.trim() && font.family !== "custom"}
            onClick={() => update({ ...font, family: "custom", customName: customDraft })}
          >
            {t("应用")}
          </button>
        </div>
      </div>
      <div className="kv-row">
        <span className="kv-label">{t("字体大小")}</span>
        <div className="font-size-row">
          <button
            type="button"
            className="step-btn"
            disabled={sizeIdx <= 0}
            onClick={() => update({ ...font, size: PROTO_FONT_SIZES[Math.max(0, sizeIdx - 1)] })}
            aria-label={t("减小字号")}
          >
            −
          </button>
          <span className="font-size-val">{font.size}px</span>
          <button
            type="button"
            className="step-btn"
            disabled={sizeIdx >= PROTO_FONT_SIZES.length - 1}
            onClick={() => update({ ...font, size: PROTO_FONT_SIZES[Math.min(PROTO_FONT_SIZES.length - 1, sizeIdx + 1)] })}
            aria-label={t("增大字号")}
          >
            ＋
          </button>
          <input
            className="range grow"
            type="range"
            min={PROTO_FONT_SIZES[0]}
            max={PROTO_FONT_SIZES[PROTO_FONT_SIZES.length - 1]}
            step={1}
            value={font.size}
            onChange={(ev) => update({ ...font, size: Number(ev.target.value) })}
          />
        </div>
      </div>
      <div className="proto-font-preview" style={{ fontFamily: famCss, fontSize: font.size }}>
        {t("示例：你好，这是协议聊天的字体预览。The quick brown fox jumps over the lazy dog. 0123456789")}
      </div>
      <div className="card-row">
        <span className="card-sub">{t("当前字体：{0}", protoFontFamilyLabel(font.family, font.customName))}</span>
        <button
          type="button"
          className="btn sm"
          onClick={() => {
            setCustomDraft("");
            setFont({ ...PROTO_FONT_DEFAULT });
            saveProtoChatFont({ ...PROTO_FONT_DEFAULT });
            applyProtoChatFontVars({ ...PROTO_FONT_DEFAULT });
          }}
        >
          {t("恢复默认")}
        </button>
      </div>
    </div>
  );
}

function GeneralPane({ onSaved }: { onSaved: () => void }) {
  const snapshot = useStore((s) => s.snapshot);
  const settings = snapshot?.settings;
  const [minimizeToTray, setMinimizeToTray] = useState(Boolean(settings?.minimizeToTray));
  const [preventSleep, setPreventSleep] = useState(Boolean(settings?.preventSleep));
  const [globalShortcut, setGlobalShortcut] = useState(settings?.globalShortcut ?? "");
  const [downloadDirectory, setDownloadDirectory] = useState(settings?.downloadDirectory ?? "");
  const [zoom, setZoom] = useState(Number(settings?.uiZoomPercent ?? 100));
  const [language, setLang] = useState(getLanguage());
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (!settings) return;
    setMinimizeToTray(Boolean(settings.minimizeToTray));
    setPreventSleep(Boolean(settings.preventSleep));
    setGlobalShortcut(settings.globalShortcut ?? "");
    setDownloadDirectory(settings.downloadDirectory ?? "");
    setZoom(Number(settings.uiZoomPercent ?? 100));
  }, [settings]);

  if (!settings) return null;

  const pickDir = async () => {
    try {
      const dir = await api.pickDownloadDirectory(downloadDirectory || null);
      if (dir) setDownloadDirectory(dir);
    } catch (err) {
      setError(String(err));
    }
  };

  const save = async () => {
    if (saving) return;
    setSaving(true);
    setError("");
    try {
      const snap = await api.updateAppSettings({
        minimizeToTray,
        preventSleep,
        globalShortcut: globalShortcut.trim(),
        autoApprove: settings.autoApprove,
        isolateSameProxyKeepAlive: settings.isolateSameProxyKeepAlive,
        maxWarmDesktopViews: settings.maxWarmDesktopViews,
        idleReclaimMins: settings.idleReclaimMins,
        silentSyncIntervalMins: settings.silentSyncIntervalMins,
        enableProtocolTransport: settings.enableProtocolTransport,
        uiZoomPercent: zoom,
        replyNotificationEnabled: settings.replyNotificationEnabled,
        replySoundEnabled: settings.replySoundEnabled,
        replySoundPreset: settings.replySoundPreset,
        replySoundVolume: settings.replySoundVolume,
        notifyOnlyWhenBackground: settings.notifyOnlyWhenBackground,
        downloadDirectory: downloadDirectory !== (settings.downloadDirectory ?? "") ? downloadDirectory : undefined,
        domesticDirectEnabled: settings.domesticDirectEnabled,
        domesticDirectRules: settings.domesticDirectRules,
      });
      acceptSnapshot(snap);
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="settings-pane">
      <ProtoFontCard />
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
                .catch((err) => setError(String(err)));
            }}
            options={[80, 90, 100, 110, 125].map((v) => ({ value: v, label: `${v}%` }))}
          />
        </div>
        <div className="kv-row">
          <span className="kv-label">{t("全局呼出 / 隐藏快捷键")}</span>
          <input
            className="input grow"
            maxLength={80}
            placeholder="CommandOrControl+Shift+M"
            value={globalShortcut}
            disabled={saving}
            onChange={(ev) => setGlobalShortcut(ev.target.value)}
          />
        </div>
        {snapshot?.globalShortcutError ? <div className="inline-error">{tBackend(snapshot.globalShortcutError)}</div> : null}
        <div className="kv-row">
          <span className="kv-label">{t("文件下载位置")}</span>
          <div className="row-input grow">
            <input className="input grow" readOnly value={downloadDirectory || t("系统默认下载目录")} />
            <button type="button" className="btn sm" onClick={() => void pickDir()} disabled={saving}>
              {t("选择文件夹")}
            </button>
            <button type="button" className="btn sm" disabled={saving || !downloadDirectory} onClick={() => setDownloadDirectory("")}>
              {t("恢复默认")}
            </button>
          </div>
        </div>
      </div>
      <div className="card">
        <label className="switch-row">
          <span>{t("关闭主窗口时最小化到系统托盘")}</span>
          <Switch checked={minimizeToTray} onChange={setMinimizeToTray} disabled={saving} />
        </label>
        <label className="switch-row">
          <span>{t("防止电脑休眠（运行期间保持系统唤醒）")}</span>
          <Switch checked={preventSleep} onChange={setPreventSleep} disabled={saving} />
        </label>
      </div>
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
      <div className="pane-foot">
        <span className="field-hint">{t("字体、语言与缩放即时生效；其余选项点「保存」应用")}</span>
        <div className="pane-foot-right">
          <button type="button" className="btn" onClick={closeModal} disabled={saving}>
            {t("关闭")}
          </button>
          <button type="button" className="btn primary" onClick={() => void save()} disabled={saving}>
            {saving ? t("保存中…") : t("保存")}
          </button>
        </div>
      </div>
    </div>
  );
}

function AppearancePane() {
  const theme = useStore((s) => s.theme);
  const showDock = useStore((s) => s.showDock);
  return (
    <div className="settings-pane">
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
        <div className="card-sub">{t("macOS 风格极简界面：纯实底不透明（零毛玻璃），浅色 / 深色两套配色。")}</div>
      </div>
      <div className="card">
        <label className="switch-row">
          <span>
            {t("显示底部 Dock")}
            <span className="switch-sub">{t("关闭后为聊天与分屏腾出更多高度，左下角保留一个 ⚙ 设置入口")}</span>
          </span>
          <Switch checked={showDock} onChange={(v) => setShowDock(v)} />
        </label>
      </div>
    </div>
  );
}

function OptimizePane() {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ convertedToProtocol: number; closedChrome: number; closedWarmViews: number } | null>(null);
  const [error, setError] = useState("");
  const run = async () => {
    if (busy) return;
    setBusy(true);
    setError("");
    setResult(null);
    try {
      const out = await api.optimizeBackgroundChromium({});
      acceptSnapshot(out.snapshot);
      setResult({
        convertedToProtocol: out.convertedToProtocol,
        closedChrome: out.closedChrome,
        closedWarmViews: out.closedWarmViews,
      });
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="settings-pane">
      <div className="card">
        <div className="card-title">{t("优化后台 / 批量转协议")}</div>
        <div className="card-sub">
          {t(
            "把非主屏账号（当前单屏账号 / 2、4 分屏格 / 弹出大窗 / 授权窗以外的账号）做后台优化：Hark / Muse 支持转为内置协议会话（更省内存）；其他分类没有内置协议引擎，仅安全关闭后台 Chrome 内核释放内存，不会改登录态，也不会把网页号标成失效。主屏显示的账号保持不变，不会清除任何 Cookie、资料与指纹。"
          )}
        </div>
        <div className="pane-top-row">
          <span className="field-hint">{t("可转协议与仅关内核的账号会按平台自动区分处理")}</span>
          <button type="button" className="btn primary" disabled={busy} onClick={() => void run()}>
            {busy ? t("处理中…") : t("一键全转协议 / 全优化")}
          </button>
        </div>
        {result ? (
          <div className="result-box">
            <strong>{t("后台优化完成")}</strong>
            <div className="result-sub">
              {t(
                "已将 {0} 个账号转为协议，释放 {1} 个后台内核，关闭 {2} 个后台网页视图",
                result.convertedToProtocol,
                result.closedChrome,
                result.closedWarmViews
              )}
            </div>
          </div>
        ) : null}
        {error ? <div className="inline-error">{tBackend(error)}</div> : null}
      </div>
    </div>
  );
}

export function SettingsModal() {
  const modal = useStore((s) => s.modal);
  if (modal.kind !== "settings") return null;
  const section = modal.section;
  const go = (next: SettingsSection) => setState({ modal: { kind: "settings", section: next } });
  const activeItem = NAV_ITEMS.find((n) => n.id === section) ?? NAV_ITEMS[0];

  return (
    <Modal onClose={closeModal} width={860} className="settings-modal" dismissable>
      <div className="settings-shell">
        <aside className="settings-nav">
          <div className="settings-nav-title">{t("设置")}</div>
          {NAV_ITEMS.map((item) => (
            <button
              key={item.id}
              type="button"
              className={`settings-nav-item ${section === item.id ? "active" : ""}`}
              onClick={() => go(item.id)}
            >
              <Icon name={item.icon} size={15} />
              <span>{item.label}</span>
            </button>
          ))}
          <div className="settings-nav-footer">Helm v32.2</div>
        </aside>
        <section className="settings-content">
          <div className="settings-head">
            <span className="settings-head-title">{activeItem.label}</span>
            <button type="button" className="modal-x" onClick={closeModal} aria-label={t("关闭")}>
              ×
            </button>
          </div>
          <div className="settings-body">
            {section === "general" ? <GeneralPane onSaved={() => {}} /> : null}
            {section === "appearance" ? <AppearancePane /> : null}
            {section === "kernel" ? (
              <div className="settings-pane">
                <KernelModal />
              </div>
            ) : null}
            {section === "proxy" ? <ProxyPoolModal /> : null}
            {section === "optimize" ? <OptimizePane /> : null}
          </div>
          {section !== "general" && section !== "proxy" ? (
            <div className="settings-foot-simple">
              <button type="button" className="btn" onClick={closeModal}>
                {t("关闭")}
              </button>
            </div>
          ) : null}
        </section>
      </div>
    </Modal>
  );
}

export { notifyInlineError };
