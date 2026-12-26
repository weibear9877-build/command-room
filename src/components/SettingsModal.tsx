import { useCallback, useEffect, useState } from "react";
import * as api from "../lib/ipc";
import { formatFileBytes } from "../lib/format";
import type { CachedMediaPayload, MediaCacheFileItem, MediaCacheOverview } from "../types";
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
import { Modal, Segmented, Spinner, Switch } from "./common";
import { SyncPane } from "./SyncPane";
import { Icon } from "./Icons";
import { KernelModal } from "./KernelModal";
import { ProxyPoolModal } from "./ProxyPoolModal";

const NAV_ITEMS: Array<{
  id: SettingsSection;
  label: string;
  icon: "settings" | "sun" | "fingerprint" | "globe" | "bolt" | "download" | "sync";
}> = [
  { id: "general", label: t("常规"), icon: "settings" },
  { id: "appearance", label: t("外观"), icon: "sun" },
  { id: "sync", label: t("同步"), icon: "sync" },
  { id: "kernel", label: t("指纹内核"), icon: "fingerprint" },
  { id: "proxy", label: t("代理池"), icon: "globe" },
  { id: "optimize", label: t("后台优化"), icon: "bolt" },
  { id: "mediaCache", label: t("协议缓存"), icon: "download" },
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

// v35：协议缓存面板「点击直接预览」的辅助函数
function previewKindOf(f: MediaCacheFileItem): "image" | "video" | "audio" | "pdf" | "text" | "other" {
  const ext = (f.ext || "").toLowerCase();
  const mime = (f.mimeType || "").toLowerCase();
  if (mime.startsWith("image/") || ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", "svg", "heic", "heif", "ico"].includes(ext)) return "image";
  if (mime.startsWith("video/") || ["mp4", "webm", "mov", "m4v", "mkv", "avi"].includes(ext)) return "video";
  if (mime.startsWith("audio/") || ["mp3", "wav", "ogg", "opus", "m4a", "flac", "aac"].includes(ext)) return "audio";
  if (mime === "application/pdf" || ext === "pdf") return "pdf";
  if (mime.startsWith("text/") || ["txt", "md", "markdown", "json", "csv", "tsv", "xml", "yaml", "yml", "log", "html", "htm", "css", "sql", "sh", "toml", "ini", "py", "rs", "ts", "tsx", "js", "jsx"].includes(ext)) return "text";
  return "other";
}

function decodeBase64Utf8(b64: string): string {
  try {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
    return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
  } catch {
    return "";
  }
}

const PREVIEW_MAX_BYTES = 64 * 1024 * 1024;

// v33.2：设置 → 协议缓存（自定义缓存位置 / 容量总览与上限 / 分类一把清理 / 明细勾选删除 + v35 点击直接预览）
function MediaCachePane() {
  const [overview, setOverview] = useState<MediaCacheOverview | null>(null);
  const [files, setFiles] = useState<MediaCacheFileItem[]>([]);
  const [filter, setFilter] = useState<"all" | "image" | "document" | "other">("all");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [maxFiles, setMaxFiles] = useState("400");
  const [maxSizeMb, setMaxSizeMb] = useState("300");
  const [busy, setBusy] = useState<string>("");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [pendingClear, setPendingClear] = useState<"image" | "document" | "other" | "all" | null>(null);
  // v35：协议缓存文件「点击直接预览」状态
  const [previewFile, setPreviewFile] = useState<MediaCacheFileItem | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewPayload, setPreviewPayload] = useState<CachedMediaPayload | null>(null);
  const [previewError, setPreviewError] = useState("");
  const [previewSaving, setPreviewSaving] = useState(false);
  const [previewSavedMsg, setPreviewSavedMsg] = useState("");

  const openPreview = useCallback(async (f: MediaCacheFileItem) => {
    setPreviewFile(f);
    setPreviewPayload(null);
    setPreviewError("");
    setPreviewSavedMsg("");
    setPreviewLoading(true);
    try {
      const payload = await api.loadCachedMedia(f.filename, PREVIEW_MAX_BYTES);
      setPreviewPayload(payload);
    } catch (err) {
      setPreviewError(String(err));
    } finally {
      setPreviewLoading(false);
    }
  }, []);

  const closePreview = useCallback(() => {
    setPreviewFile(null);
    setPreviewPayload(null);
    setPreviewError("");
    setPreviewSavedMsg("");
  }, []);

  const savePreview = useCallback(async () => {
    if (!previewFile || previewSaving) return;
    setPreviewSaving(true);
    setPreviewError("");
    try {
      const loc = await api.saveCachedMediaToDownloads(previewFile.filename, previewFile.filename);
      setPreviewSavedMsg(t("已保存：{0}", loc));
    } catch (err) {
      setPreviewError(String(err));
    } finally {
      setPreviewSaving(false);
    }
  }, [previewFile, previewSaving]);

  const applyOverview = useCallback((ov: MediaCacheOverview) => {
    setOverview(ov);
    setMaxFiles(String(ov.maxFiles));
    setMaxSizeMb(String(ov.maxSizeMb));
  }, []);

  const reloadFiles = useCallback(async (nextFilter: "all" | "image" | "document" | "other", keepSelection = false) => {
    try {
      const list = await api.listMediaCacheFiles(nextFilter);
      setFiles(list);
      if (!keepSelection) setSelected(new Set());
      else setSelected((prev) => new Set([...prev].filter((name) => list.some((f) => f.filename === name))));
    } catch (err) {
      setError(String(err));
    }
  }, []);

  const reloadAll = useCallback(
    async (keepSelection = false) => {
      try {
        const ov = await api.getMediaCacheOverview();
        applyOverview(ov);
        await reloadFiles(filter, keepSelection);
      } catch (err) {
        setError(String(err));
      }
    },
    [applyOverview, filter, reloadFiles]
  );

  useEffect(() => {
    void reloadAll(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void reloadFiles(filter, false);
  }, [filter, reloadFiles]);

  const run = async (tag: string, fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(tag);
    setError("");
    setNotice("");
    try {
      await fn();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy("");
    }
  };

  const pickDir = () =>
    run("dir", async () => {
      const picked = await api.pickMediaCacheDirectory();
      if (!picked) return;
      const ov = await api.setMediaCacheDirectory(picked);
      applyOverview(ov);
      await reloadFiles(filter, false);
      setNotice(
        ov.migratedFiles > 0 || ov.migrateFailedFiles > 0
          ? t("已切换缓存位置，并自动迁移 {0} 个文件（失败 {1} 个）", ov.migratedFiles, ov.migrateFailedFiles)
          : t("已切换缓存位置")
      );
    });

  const restoreDefaultDir = () =>
    run("dir", async () => {
      const ov = await api.setMediaCacheDirectory(null);
      applyOverview(ov);
      await reloadFiles(filter, false);
      setNotice(
        ov.migratedFiles > 0 || ov.migrateFailedFiles > 0
          ? t("已恢复默认缓存位置，并自动迁移 {0} 个文件（失败 {1} 个）", ov.migratedFiles, ov.migrateFailedFiles)
          : t("已恢复默认缓存位置")
      );
    });

  const saveLimits = () =>
    run("limits", async () => {
      const mf = Math.max(1, Math.floor(Number(maxFiles) || 0));
      const ms = Math.max(1, Math.floor(Number(maxSizeMb) || 0));
      if (!Number.isFinite(mf) || !Number.isFinite(ms) || mf <= 0 || ms <= 0) {
        setError(t("请输入大于 0 的文件数量上限与总容量上限"));
        return;
      }
      const ov = await api.updateMediaCacheLimits(mf, ms);
      applyOverview(ov);
      await reloadFiles(filter, true);
      setNotice(t("已保存上限并立即清理：当前 {0} 个文件，共 {1}", ov.totalFiles, formatFileBytes(ov.totalBytes) || "0KB"));
    });

  const doClearCategory = (category: "image" | "document" | "other" | "all") =>
    run("clear", async () => {
      const ov = await api.clearMediaCacheCategory(category);
      setPendingClear(null);
      applyOverview(ov);
      await reloadFiles(filter, false);
      setNotice(t("清理完成：当前 {0} 个文件，共 {1}", ov.totalFiles, formatFileBytes(ov.totalBytes) || "0KB"));
    });

  const deleteSelected = () =>
    run("delete", async () => {
      const names = Array.from(selected);
      if (names.length === 0) return;
      const ov = await api.deleteMediaCacheFiles(names);
      setSelected(new Set());
      applyOverview(ov);
      await reloadFiles(filter, false);
      setNotice(t("已删除所选 {0} 个文件", names.length));
    });

  const toggleSelected = (name: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });
  };

  const allChecked = files.length > 0 && files.every((f) => selected.has(f.filename));
  const catLabel = (cat: string) => (cat === "image" ? t("图片") : cat === "document" ? t("文档") : t("其他"));
  const clearLabel = (category: "image" | "document" | "other" | "all") => {
    switch (category) {
      case "image":
        return t("确认清空全部图片？");
      case "document":
        return t("确认清空全部文档？");
      case "other":
        return t("确认清空全部其他文件？");
      default:
        return t("确认清空全部缓存？此操作不可恢复。");
    }
  };

  if (!overview) {
    return (
      <div className="settings-pane">
        <div className="card">
          <div className="card-empty">{t("正在读取协议缓存信息…")}</div>
        </div>
      </div>
    );
  }

  return (
    <div className="settings-pane">
      <div className="card">
        <div className="card-title">{t("自定义缓存位置")}</div>
        <div className="card-sub">
          {t("协议聊天的图片 / 文档 / 其他文件缓存目录；切换目录时自动把原目录已有缓存文件迁移到新目录。")}
        </div>
        <div className="kv-row">
          <span className="kv-label">{t("当前目录")}</span>
          <div className="row-input grow">
            <input className="input grow mono" readOnly value={overview.dir} title={overview.dir} />
            <button type="button" className="btn sm" disabled={Boolean(busy)} onClick={() => void pickDir()}>
              {busy === "dir" ? t("迁移中…") : t("选择文件夹…")}
            </button>
            <button type="button" className="btn sm" disabled={Boolean(busy) || !overview.isCustom} onClick={() => void restoreDefaultDir()}>
              {t("恢复默认")}
            </button>
          </div>
        </div>
        <div className="card-sub mono">{t("默认目录：{0}", overview.defaultDir)}</div>
      </div>

      <div className="card">
        <div className="card-title">{t("容量总览与上限设置")}</div>
        <div className="mc-stats">
          <div className="mc-stat">
            <span className="mc-stat-label">{t("总计")}</span>
            <span className="mc-stat-value">{overview.totalFiles} {t("个文件")}</span>
            <span className="mc-stat-sub">{formatFileBytes(overview.totalBytes) || "0KB"}</span>
          </div>
          <div className="mc-stat">
            <span className="mc-stat-label">{t("图片")}</span>
            <span className="mc-stat-value">{overview.image.count}</span>
            <span className="mc-stat-sub">{formatFileBytes(overview.image.bytes) || "0KB"}</span>
          </div>
          <div className="mc-stat">
            <span className="mc-stat-label">{t("文档")}</span>
            <span className="mc-stat-value">{overview.document.count}</span>
            <span className="mc-stat-sub">{formatFileBytes(overview.document.bytes) || "0KB"}</span>
          </div>
          <div className="mc-stat">
            <span className="mc-stat-label">{t("其他文件")}</span>
            <span className="mc-stat-value">{overview.other.count}</span>
            <span className="mc-stat-sub">{formatFileBytes(overview.other.bytes) || "0KB"}</span>
          </div>
        </div>
        <div className="kv-row">
          <span className="kv-label">{t("最大文件数量上限")}</span>
          <div className="row-input">
            <input
              className="input wl-num"
              type="number"
              min={10}
              max={100000}
              value={maxFiles}
              onChange={(ev) => setMaxFiles(ev.target.value)}
              disabled={Boolean(busy)}
            />
            <span className="wl-label">{t("个（默认 400）")}</span>
          </div>
        </div>
        <div className="kv-row">
          <span className="kv-label">{t("最大总容量上限")}</span>
          <div className="row-input">
            <input
              className="input wl-num"
              type="number"
              min={1}
              max={100000}
              value={maxSizeMb}
              onChange={(ev) => setMaxSizeMb(ev.target.value)}
              disabled={Boolean(busy)}
            />
            <span className="wl-label">{t("MB（默认 300）")}</span>
          </div>
        </div>
        <div className="pane-top-row">
          <span className="field-hint">{t("保存后持久化并立即按新上限清理最旧的文件（保留最近 10 分钟内的文件，避免正在读取的文件被打断）")}</span>
          <button type="button" className="btn primary" disabled={Boolean(busy)} onClick={() => void saveLimits()}>
            {busy === "limits" ? t("保存中…") : t("保存上限并立即清理")}
          </button>
        </div>
      </div>

      <div className="card">
        <div className="card-title">{t("分类清理与部分清理")}</div>
        <div className="mc-toolbar">
          <button type="button" className="btn sm" disabled={Boolean(busy)} onClick={() => setPendingClear("image")}>
            {t("清空全部图片")}
          </button>
          <button type="button" className="btn sm" disabled={Boolean(busy)} onClick={() => setPendingClear("document")}>
            {t("清空全部文档")}
          </button>
          <button type="button" className="btn sm" disabled={Boolean(busy)} onClick={() => setPendingClear("other")}>
            {t("清空全部其他文件")}
          </button>
          <button type="button" className="btn sm danger" disabled={Boolean(busy)} onClick={() => setPendingClear("all")}>
            {t("清空全部缓存")}
          </button>
        </div>
        {pendingClear ? (
          <div className="mc-toolbar">
            <span className="inline-error">{clearLabel(pendingClear)}</span>
            <button type="button" className="btn sm danger" disabled={Boolean(busy)} onClick={() => void doClearCategory(pendingClear)}>
              {busy === "clear" ? t("清理中…") : t("确认清理")}
            </button>
            <button type="button" className="btn sm" disabled={Boolean(busy)} onClick={() => setPendingClear(null)}>
              {t("取消")}
            </button>
          </div>
        ) : null}

        <div className="mc-toolbar">
          <div className="mc-filters">
            {(["all", "image", "document", "other"] as const).map((f) => (
              <button
                key={f}
                type="button"
                className={`mac-seg-btn ${filter === f ? "active" : ""}`}
                onClick={() => setFilter(f)}
              >
                {f === "all" ? t("全部") : catLabel(f)}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="btn sm"
            disabled={files.length === 0}
            onClick={() => setSelected(allChecked ? new Set() : new Set(files.map((f) => f.filename)))}
          >
            {allChecked ? t("取消全选") : t("全选")}
          </button>
          <button type="button" className="btn sm danger" disabled={Boolean(busy) || selected.size === 0} onClick={() => void deleteSelected()}>
            {busy === "delete" ? t("删除中…") : t("删除所选（{0}）", selected.size)}
          </button>
          <span className="field-hint">{t("共 {0} 个文件", files.length)}</span>
        </div>

        <div className="mc-file-list">
          {files.length === 0 ? (
            <div className="mc-empty">{t("当前没有符合条件的缓存文件")}</div>
          ) : (
            files.map((f) => (
              <div className="mc-file-row" key={f.filename}>
                <input type="checkbox" checked={selected.has(f.filename)} onChange={() => toggleSelected(f.filename)} />
                <span className={`mc-cat ${f.category}`}>{catLabel(f.category)}</span>
                <button
                  type="button"
                  className="mc-file-name mc-file-open"
                  title={t("点击直接预览")}
                  onClick={() => void openPreview(f)}
                >
                  {f.filename}
                </button>
                <span className="mc-file-meta">{formatFileBytes(f.sizeBytes) || "0KB"}</span>
                <span className="mc-file-meta">{f.modifiedMs ? new Date(f.modifiedMs).toLocaleString() : "-"}</span>
                <button type="button" className="btn sm mc-file-preview-btn" onClick={() => void openPreview(f)}>
                  {t("预览")}
                </button>
              </div>
            ))
          )}
        </div>
      </div>

      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}

      {previewFile ? (
        <Modal
          onClose={() => {
            if (!previewSaving) closePreview();
          }}
          width={860}
          className="mc-preview-modal"
          dismissable={!previewSaving}
        >
          <div className="modal-head">
            <div className="modal-title mc-preview-title" title={previewFile.filename}>
              {previewFile.filename}
            </div>
            <button type="button" className="modal-x" onClick={closePreview} aria-label={t("关闭")}>
              ×
            </button>
          </div>
          <div className="modal-sub">
            {catLabel(previewFile.category)} · {formatFileBytes(previewFile.sizeBytes) || "0KB"} · {previewFile.mimeType || "-"}
          </div>
          <div className="mc-preview-body">
            {previewLoading ? (
              <div className="mc-preview-loading">
                <Spinner size={20} />
                <span>{t("正在读取缓存文件…")}</span>
              </div>
            ) : null}
            {!previewLoading && previewError ? <div className="inline-error">{tBackend(previewError)}</div> : null}
            {!previewLoading && previewPayload
              ? (() => {
                  const kind = previewKindOf(previewFile);
                  const dataUrl = `data:${previewPayload.mimeType || "application/octet-stream"};base64,${previewPayload.dataBase64}`;
                  if (kind === "image") return <img className="mc-preview-image" src={dataUrl} alt={previewFile.filename} />;
                  if (kind === "video") return <video className="mc-preview-video" src={dataUrl} controls playsInline preload="metadata" />;
                  if (kind === "audio") return <audio className="mc-preview-audio" src={dataUrl} controls preload="metadata" />;
                  if (kind === "pdf") return <iframe className="mc-preview-frame" src={dataUrl} title={previewFile.filename} />;
                  const textOut = previewPayload.textContent ?? (kind === "text" ? decodeBase64Utf8(previewPayload.dataBase64) : null);
                  if (textOut) {
                    return <pre className="mc-preview-text">{textOut.length > 200000 ? `${textOut.slice(0, 200000)}\n…` : textOut}</pre>;
                  }
                  return <div className="mc-preview-unsupported">{t("该文件类型不支持内嵌预览，可点下方「保存 / 分享」用系统应用打开。")}</div>;
                })()
              : null}
          </div>
          {previewSavedMsg ? <div className="result-box">{previewSavedMsg}</div> : null}
          <div className="modal-foot">
            <span className="field-hint">{t("预览最大支持 64MB；更大的文件请直接保存")}</span>
            <div className="pane-foot-right">
              <button type="button" className="btn" onClick={closePreview} disabled={previewSaving}>
                {t("关闭")}
              </button>
              <button type="button" className="btn primary" onClick={() => void savePreview()} disabled={previewSaving}>
                {previewSaving ? t("保存中…") : t("保存 / 分享")}
              </button>
            </div>
          </div>
        </Modal>
      ) : null}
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
          <div className="settings-nav-footer">Helm v35.4</div>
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
            {section === "sync" ? <SyncPane /> : null}
            {section === "kernel" ? (
              <div className="settings-pane">
                <KernelModal />
              </div>
            ) : null}
            {section === "proxy" ? <ProxyPoolModal /> : null}
            {section === "optimize" ? <OptimizePane /> : null}
            {section === "mediaCache" ? <MediaCachePane /> : null}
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
