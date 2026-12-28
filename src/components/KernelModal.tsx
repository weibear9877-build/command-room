import { useCallback, useEffect, useRef, useState } from "react";
import type {
  FpBrowserUiPrefsState,
  FpCacheClearResult,
  FpKernelProgressPayload,
  FpKernelStatus,
  FpKernelUpdateInfo,
  FpRejectedUiKey,
  FpUiStyleAccount,
  FpWindowLayoutPref,
  InstalledKernelList,
  OldKernelRemoveResult,
  OldKernelScan,
} from "../types";
import * as api from "../lib/ipc";
import { onEvent } from "../lib/ipc";
import { formatFileBytes } from "../lib/format";
import { t, tBackend } from "../i18n";
import { CollapseCard, Segmented, Spinner, Switch } from "./common";

// v33.1：默认窗口位置与大小（DIP）。
const DEFAULT_WINDOW_LAYOUT: FpWindowLayoutPref = {
  forceLayout: true,
  width: 1280,
  height: 820,
  positionMode: "center",
  x: 80,
  y: 60,
  stagger: true,
  step: 36,
};

const WINDOW_SIZE_PRESETS: Array<{ w: number; h: number; label: string }> = [
  { w: 1280, h: 820, label: "1280×820" },
  { w: 1440, h: 900, label: "1440×900" },
  { w: 1024, h: 720, label: "1024×720" },
];

// v33.2：「快捷隐藏界面元素」↔ Chromium 原生点路径键（与下方高级编辑器共用同一份 overrides）。
// 口径统一为「隐藏 XXX」：开关开启 = 把该键写为 false（隐藏）；关闭 = true（显示）。
// 每一项均来自 Chromium 159 的 pref_names（均已避开 PROTECTED_UI_ROOTS 受保护根键，绝不碰指纹/代理/权限/登录键）。
const QUICK_HIDE_ITEMS: Array<{ key: string; label: string }> = [
  { key: "tab_search.pinned_to_tabstrip", label: "隐藏「标签页搜索」按钮" },
  { key: "projects_panel.pinned_to_tabstrip", label: "隐藏「项目」面板入口按钮" },
  { key: "everything_menu.pinned_to_tabstrip", label: "隐藏「全部功能」菜单按钮" },
  { key: "bookmark_bar.show_on_all_tabs", label: "隐藏书签栏" },
  { key: "bookmark_bar.show_tab_groups", label: "隐藏书签栏里的「标签页分组」" },
  { key: "browser.show_home_button", label: "隐藏主页按钮" },
  { key: "browser.show_forward_button", label: "隐藏前进按钮" },
  { key: "ntp.shortcust_visible", label: "隐藏新标签页快捷方式" },
  { key: "download_bubble.partial_view_enabled", label: "隐藏下载完成气泡" },
  { key: "side_panel.companion_pinned_to_toolbar", label: "隐藏侧边栏「搜索伴侣」工具按钮" },
];

/** 快捷隐藏项是否处于「已隐藏」状态（键值为 false）。 */
function isQuickHidden(overrides: Record<string, unknown>, key: string): boolean {
  return overrides[key] === false;
}

/** 当前已开启（已隐藏）的快捷隐藏项数量。 */
function countQuickHidden(overrides: Record<string, unknown>): number {
  let n = 0;
  for (const item of QUICK_HIDE_ITEMS) {
    if (isQuickHidden(overrides, item.key)) n += 1;
  }
  return n;
}

type UiValueRow = { id: number; key: string; text: string };
let uiRowSeq = 0;

function formatUiValue(value: unknown): string {
  if (typeof value === "string") return JSON.stringify(value);
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

function parseUiValueText(raw: string): { ok: true; value: unknown } | { ok: false; error: string } {
  const s = raw.trim();
  if (!s) return { ok: false, error: t("值不能为空") };
  if (s === "true") return { ok: true, value: true };
  if (s === "false") return { ok: true, value: false };
  if (s === "null") return { ok: false, error: t("值不能为 null；要取消请删除这一行") };
  if (/^-?\d+(\.\d+)?$/.test(s)) return { ok: true, value: Number(s) };
  if (s.startsWith("[") || s.startsWith("{") || s.startsWith('"')) {
    try {
      const v = JSON.parse(s);
      if (v === null) return { ok: false, error: t("值不能为 null；要取消请删除这一行") };
      return { ok: true, value: v };
    } catch (err) {
      return { ok: false, error: t("JSON 格式错误：{0}", String(err)) };
    }
  }
  return { ok: true, value: s };
}

function overridesToRows(overrides: Record<string, unknown>): UiValueRow[] {
  return Object.keys(overrides)
    .sort()
    .map((key) => ({ id: ++uiRowSeq, key, text: formatUiValue(overrides[key]) }));
}

function kernelLabel(st: FpKernelStatus | null): string {
  if (!st) return t("未安装");
  const version = st.version?.trim() || "";
  const tag = st.asset_tag?.trim() || "";
  if (!version) {
    const dir = (st.dir ?? "").replace(/[\\/]+$/, "");
    return dir.split(/[\\/]/).filter(Boolean).pop() || t("已安装内核");
  }
  return tag ? `Moltskin ${version} (${tag})` : `Moltskin ${version}`;
}

function progressLabel(evt: FpKernelProgressPayload): string {
  if (evt.stage === "extracting") return t("正在解压指纹内核…");
  if (evt.stage === "done") return t("指纹内核安装完成");
  if (evt.stage === "error") return evt.message || t("指纹内核安装失败");
  if (evt.stage === "resolving" || evt.stage === "fetching") return evt.message || t("正在获取指纹内核…");
  const total = Number(evt.total) || 0;
  const downloaded = Number(evt.downloaded) || 0;
  const percent = Number.isFinite(evt.percent)
    ? Math.max(0, Math.min(100, Math.round(Number(evt.percent))))
    : total > 0
      ? Math.max(0, Math.min(100, Math.round((downloaded / total) * 100)))
      : 0;
  if (total > 0) {
    return t(
      "正在下载指纹内核 {0}% ({1} / {2})",
      percent,
      formatFileBytes(downloaded) || "0MB",
      formatFileBytes(total) || "0MB"
    );
  }
  return t("正在下载指纹内核 {0}% ({1})", percent, formatFileBytes(downloaded) || "0MB");
}

export function KernelModal() {
  const [status, setStatus] = useState<FpKernelStatus | null>(null);
  const [kernels, setKernels] = useState<InstalledKernelList | null>(null);
  const [kernelsLoading, setKernelsLoading] = useState(true);
  const [scan, setScan] = useState<OldKernelScan | null>(null);
  const [scanLoading, setScanLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [update, setUpdate] = useState<FpKernelUpdateInfo | null>(null);
  const [updateChecking, setUpdateChecking] = useState(false);
  const [updateError, setUpdateError] = useState("");
  const [removeRes, setRemoveRes] = useState<OldKernelRemoveResult | null>(null);
  const [cacheRes, setCacheRes] = useState<FpCacheClearResult | null>(null);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  // v35.5：所有内核操作按钮先弹正面居中确认框；执行结果也在正面居中弹窗展示（独立 fixed 遮罩层）。
  const [pendingConfirm, setPendingConfirm] = useState<{
    title: string;
    message: string;
    confirmLabel: string;
    danger?: boolean;
    run: () => void;
  } | null>(null);
  const [resultDialog, setResultDialog] = useState<{ ok: boolean; title: string; message: string } | null>(null);
  const [progress, setProgress] = useState<FpKernelProgressPayload | null>(null);
  // v35.2：自动隐藏进度条的定时器句柄，卸载 / 重复触发时清理，避免泄漏与卸载后 setState。
  const progressTimerRef = useRef<number | undefined>(undefined);

  // v33.1：默认窗口位置与大小
  const [layoutDraft, setLayoutDraft] = useState<FpWindowLayoutPref | null>(null);
  const [layoutSaving, setLayoutSaving] = useState(false);
  const [layoutMsg, setLayoutMsg] = useState("");
  const [layoutErr, setLayoutErr] = useState("");

  // v33.1：统一浏览器界面样式（快捷开关 + 从账号读取模板 + 默认折叠的高级自定义键值编辑器）
  const [uiOverrides, setUiOverrides] = useState<Record<string, unknown>>({});
  const [uiRows, setUiRows] = useState<UiValueRow[]>([]);
  const [uiAccounts, setUiAccounts] = useState<FpUiStyleAccount[]>([]);
  const [uiLoaded, setUiLoaded] = useState(false);
  const [uiSaving, setUiSaving] = useState(false);
  const [uiApplying, setUiApplying] = useState(false);
  const [uiMsg, setUiMsg] = useState("");
  const [uiErr, setUiErr] = useState("");
  const [uiRejected, setUiRejected] = useState<FpRejectedUiKey[]>([]);
  const [uiRunning, setUiRunning] = useState<string[]>([]);
  const [templateUuid, setTemplateUuid] = useState("");
  const [extracting, setExtracting] = useState(false);
  const [advOpen, setAdvOpen] = useState(false);
  const [quickHideOpen, setQuickHideOpen] = useState(false);
  const [jsonText, setJsonText] = useState("");
  const [jsonErr, setJsonErr] = useState("");

  const refreshKernels = useCallback(async () => {
    setKernelsLoading(true);
    try {
      setKernels(await api.listFpKernels());
    } catch {
      setKernels(null);
    } finally {
      setKernelsLoading(false);
    }
  }, []);

  // v38：旧内核扫描按需触发（只在展开「旧内核残留」时扫一次），不再随面板挂载自动递归全盘目录。
  const scanRequestedRef = useRef(false);
  const refreshScan = useCallback(async () => {
    setScanLoading(true);
    try {
      setScan(await api.scanOldFpKernels());
    } catch {
      setScan(null);
      scanRequestedRef.current = false; // 扫描失败时允许下次展开重试
    } finally {
      setScanLoading(false);
    }
  }, []);

  const ensureScan = useCallback(() => {
    if (scanRequestedRef.current) return;
    scanRequestedRef.current = true;
    void refreshScan();
  }, [refreshScan]);
  // v38：可折叠卡片默认收起状态（高级设置与旧内核列表不再把面板撑爆）。
  const [layoutOpen, setLayoutOpen] = useState(false);
  const [uiStyleOpen, setUiStyleOpen] = useState(false);
  const [kernelsOpen, setKernelsOpen] = useState(false);
  // v39.1：「内核安装与更新」「内核清理与维护」默认折叠；旧内核残留合并进维护卡片，展开时才扫描。
  const [installOpen, setInstallOpen] = useState(false);
  const [cleanOpen, setCleanOpen] = useState(false);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void api.checkFpKernelStatus().then(setStatus).catch(() => {});
    // v38：挂载时只读「当前内核状态 + 已安装内核列表」；旧内核目录递归扫描改为展开「旧内核残留」折叠卡片时再触发（ensureScan）。
    void refreshKernels();
    const scheduleClearProgress = (delay: number) => {
      if (progressTimerRef.current) window.clearTimeout(progressTimerRef.current);
      progressTimerRef.current = window.setTimeout(() => {
        progressTimerRef.current = undefined;
        if (!disposed) setProgress(null);
      }, delay);
    };
    void onEvent("fp-kernel-progress", (evt) => {
      if (disposed) return;
      setProgress(evt);
      if (evt.stage === "done") {
        void api.checkFpKernelStatus().then(setStatus).catch(() => {});
        scheduleClearProgress(2400);
      } else if (evt.stage === "error") {
        setError(evt.message || t("指纹内核安装失败"));
        scheduleClearProgress(400);
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      disposed = true;
      if (progressTimerRef.current) {
        window.clearTimeout(progressTimerRef.current);
        progressTimerRef.current = undefined;
      }
      if (unlisten) unlisten();
    };
  }, [refreshKernels]);

  useEffect(() => {
    void api
      .getFpWindowLayoutPref()
      .then((p) => setLayoutDraft(p))
      .catch((err) => setLayoutErr(String(err)));
    void api
      .getFpBrowserUiPrefs()
      .then((st: FpBrowserUiPrefsState) => {
        const ov = st.overrides ?? {};
        setUiOverrides(ov);
        setUiRows(overridesToRows(ov));
        setUiAccounts(st.accounts ?? []);
        const firstConfigured = (st.accounts ?? []).find((a) => a.configured);
        if (firstConfigured) setTemplateUuid(firstConfigured.uuid);
        setJsonText(JSON.stringify(ov, null, 2));
        setUiLoaded(true);
      })
      .catch((err) => {
        setUiErr(String(err));
        setUiLoaded(true);
      });
  }, []);

  const patchLayout = (patch: Partial<FpWindowLayoutPref>) => {
    setLayoutDraft((d) => (d ? { ...d, ...patch } : d));
    setLayoutMsg("");
    setLayoutErr("");
  };

  const saveLayout = async (pref: FpWindowLayoutPref) => {
    if (layoutSaving) return;
    setLayoutSaving(true);
    setLayoutErr("");
    setLayoutMsg("");
    try {
      const saved = await api.setFpWindowLayoutPref(pref);
      setLayoutDraft(saved);
      setLayoutMsg(t("已保存，下次打开浏览器窗口即按此样式排布"));
    } catch (err) {
      setLayoutErr(String(err));
    } finally {
      setLayoutSaving(false);
    }
  };

  const clearUiNotice = () => {
    setUiMsg("");
    setUiErr("");
    setUiRejected([]);
    setUiRunning([]);
  };

  const setOverride = (key: string, value: unknown) => {
    const next: Record<string, unknown> = { ...uiOverrides };
    if (value === undefined) delete next[key];
    else next[key] = value;
    setUiOverrides(next);
    setUiRows(overridesToRows(next));
    clearUiNotice();
  };

  const toggleAdv = (open: boolean) => {
    setAdvOpen(open);
    if (open) {
      setUiRows(overridesToRows(uiOverrides));
      setJsonText(JSON.stringify(uiOverrides, null, 2));
      setJsonErr("");
    }
  };

  const updateRow = (id: number, patch: Partial<UiValueRow>) =>
    setUiRows((rows) => rows.map((r) => (r.id === id ? { ...r, ...patch } : r)));
  const removeRow = (id: number) => setUiRows((rows) => rows.filter((r) => r.id !== id));
  const addRow = () => setUiRows((rows) => [...rows, { id: ++uiRowSeq, key: "", text: "true" }]);

  const applyRows = () => {
    const next: Record<string, unknown> = {};
    for (const row of uiRows) {
      const key = row.key.trim();
      if (!key) continue;
      const parsed = parseUiValueText(row.text);
      if (!parsed.ok) {
        setUiErr(t("配置项 {0} 的值无法解析：{1}", key, parsed.error));
        return;
      }
      next[key] = parsed.value;
    }
    setUiOverrides(next);
    setUiRows(overridesToRows(next));
    setJsonText(JSON.stringify(next, null, 2));
    setUiErr("");
    setUiRejected([]);
    setUiRunning([]);
    setUiMsg(t("已应用编辑（{0} 项），点「保存并应用到全部账号」生效", Object.keys(next).length));
  };

  const applyJson = () => {
    try {
      const parsed = JSON.parse(jsonText);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        setJsonErr(t("JSON 必须是对象：{ \"键\": 值, ... }"));
        return;
      }
      const next: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
        if (v === null) {
          setJsonErr(t("键 {0} 的值为 null；要取消请直接删掉该键", k));
          return;
        }
        next[k.trim()] = v;
      }
      setUiOverrides(next);
      setUiRows(overridesToRows(next));
      setJsonErr("");
      setUiErr("");
      setUiRejected([]);
      setUiRunning([]);
      setUiMsg(t("已应用 JSON（{0} 项），点「保存并应用到全部账号」生效", Object.keys(next).length));
    } catch (err) {
      setJsonErr(t("JSON 格式错误：{0}", String(err)));
    }
  };

  const extractTemplate = async () => {
    if (!templateUuid || extracting) return;
    setExtracting(true);
    clearUiNotice();
    try {
      const res = await api.extractFpBrowserUiTemplate(templateUuid);
      const next = res.overrides ?? {};
      setUiOverrides(next);
      setUiRows(overridesToRows(next));
      setJsonText(JSON.stringify(next, null, 2));
      const acc = uiAccounts.find((a) => a.uuid === templateUuid);
      const count = Object.keys(next).length;
      setUiMsg(
        count > 0
          ? t("已从「{0}」读取 {1} 项界面配置，确认后点「保存并应用到全部账号」生效", acc?.name ?? templateUuid, count)
          : t("该账号没有可提取的界面样式配置")
      );
    } catch (err) {
      setUiErr(String(err));
    } finally {
      setExtracting(false);
    }
  };

  const saveAndApplyUi = async () => {
    if (uiSaving || uiApplying) return;
    setUiSaving(true);
    clearUiNotice();
    try {
      const saved = await api.saveFpBrowserUiPrefs(uiOverrides);
      setUiOverrides(saved.overrides);
      setUiRows(overridesToRows(saved.overrides));
      setJsonText(JSON.stringify(saved.overrides, null, 2));
      setUiRejected(saved.rejected);
      setUiSaving(false);
      setUiApplying(true);
      const res = await api.applyFpBrowserUiPrefsToAll();
      if (res.rejected.length > 0) {
        setUiRejected((prev) => [...prev, ...res.rejected]);
      }
      setUiRunning(res.running ?? []);
      setUiMsg(t("已保存并应用到 {0} / {1} 个账号", res.updated, res.total));
    } catch (err) {
      setUiErr(String(err));
    } finally {
      setUiSaving(false);
      setUiApplying(false);
    }
  };

  const supported = status?.supported !== false;
  const installed = Boolean(status?.installed);
  const versionLabel = installed ? kernelLabel(status) : t("未安装");
  const statusText = installed
    ? status?.needs_upgrade
      ? t("已安装（旧版）：{0}", versionLabel)
      : t("已安装：{0}", versionLabel)
    : t("未安装");

  const runAction = async (action: string, fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(action);
    setError("");
    setMessage("");
    try {
      await fn();
    } catch (err) {
      setError(String(err));
      setResultDialog({ ok: false, title: t("操作失败"), message: String(err) });
    } finally {
      setBusy(null);
    }
  };

  const install = () =>
    runAction("install", async () => {
      const out = await api.installFpKernel();
      setStatus(out);
      const msg = t("指纹内核已安装：{0}", kernelLabel(out));
      setMessage(msg);
      setResultDialog({ ok: true, title: t("指纹内核安装完成"), message: msg });
      await refreshKernels();
      await refreshScan();
    });

  const importZip = () =>
    runAction("import", async () => {
      const out = await api.importFpKernelZip();
      if (out) {
        setStatus(out);
        const msg = t("已导入指纹内核：{0}", kernelLabel(out));
        setMessage(msg);
        setResultDialog({ ok: true, title: t("指纹内核导入完成"), message: msg });
      } else {
        setMessage(t("已取消导入"));
        setResultDialog({ ok: true, title: t("手动导入 zip"), message: t("已取消导入") });
      }
      await refreshKernels();
      await refreshScan();
    });

  const clearCache = () =>
    runAction("cache", async () => {
      const out = await api.clearFpBrowserCache();
      setCacheRes(out);
      const lines = [t("已扫描 {0} 个账号，释放 {1}", out.accounts, formatFileBytes(out.freedBytes) || "0KB")];
      if (out.skipped > 0) {
        lines.push(t("另有 {0} 个文件正被运行中的内核占用已跳过；关闭该账号窗口或重启软件后会自动再次清理。", out.skipped));
      }
      setResultDialog({ ok: true, title: t("内核缓存清理完成"), message: lines.join("\n") });
    });

  const cleanOld = () =>
    runAction("remove", async () => {
      const out = await api.removeOldFpKernels();
      setRemoveRes(out);
      setScan(out.scan);
      const lines: string[] = [];
      if (out.removed.length > 0) {
        lines.push(t("已删除 {0} 项旧内核残留，释放 {1}", out.removed.length, formatFileBytes(out.freedBytes) || "0KB"));
        lines.push(out.removed.map((d) => d.name).join("、"));
      } else {
        lines.push(t("未发现可删的旧内核残留"));
      }
      if (out.skipped.length > 0) {
        lines.push(t("有 {0} 项正在使用或无法删除已跳过", out.skipped.length));
      }
      setResultDialog({ ok: true, title: t("旧内核清理完成"), message: lines.join("\n") });
      await refreshKernels();
    });

  const checkUpdate = () => {
    if (busy || updateChecking) return;
    setUpdateChecking(true);
    setUpdateError("");
    void api
      .checkFpKernelUpdate()
      .then((info) => {
        setUpdate(info);
        const current = info.currentLabel || versionLabel;
        const latest =
          [info.assetVersion ? `Moltskin ${info.assetVersion}` : "", info.assetTag ? `(${info.assetTag})` : ""]
            .filter(Boolean)
            .join(" ") ||
          info.assetName ||
          "-";
        if (info.updateAvailable) {
          const lines = [
            t("当前版本：{0}", current),
            t("最新版本：{0}", latest),
            info.assetName ? t("更新包：{0}{1}", info.assetName, info.sizeBytes > 0 ? ` · ${formatFileBytes(info.sizeBytes)}` : "") : "",
            t("可在页面下方点「下载并安装此版本」升级；是否升级完全由你决定。"),
          ].filter(Boolean);
          setResultDialog({ ok: true, title: t("发现新内核版本"), message: lines.join("\n") });
        } else {
          setResultDialog({
            ok: true,
            title: t("已是最新内核"),
            message: t("当前版本：{0}，已是最新，无需更新。", current),
          });
        }
      })
      .catch((err) => {
        setUpdateError(String(err));
        setResultDialog({ ok: false, title: t("检查更新失败"), message: String(err) });
      })
      .finally(() => setUpdateChecking(false));
  };

  const installUpdate = () =>
    runAction("update", async () => {
      if (!update?.downloadUrl || !update.assetName) return;
      const out = await api.installFpKernelUpdate({
        downloadUrl: update.downloadUrl,
        assetName: update.assetName,
        sha256: update.sha256 ?? null,
      });
      setStatus(out);
      setUpdate(null);
      const msg = t("指纹内核已更新：{0}", kernelLabel(out));
      setMessage(msg);
      setResultDialog({ ok: true, title: t("指纹内核更新完成"), message: msg });
      await refreshKernels();
      await refreshScan();
    });

  const switchKernel = (path: string) =>
    runAction("switch", async () => {
      const list = await api.switchFpKernel(path);
      setKernels(list);
      const st = await api.checkFpKernelStatus();
      setStatus(st);
      const msg = t("已切换当前内核：{0}", list.activeLabel || kernelLabel(st));
      setMessage(msg);
      setResultDialog({ ok: true, title: t("内核切换完成"), message: msg });
    });

  const oldDirs = scan?.oldDirs ?? [];
  const legacy = scan?.legacyDataDir ?? null;
  const hasOld = oldDirs.length > 0 || Boolean(legacy);
  const oldItemCount = oldDirs.length + (legacy ? 1 : 0);
  const oldFreedBytes = (scan?.oldTotalBytes ?? 0) + (scan?.legacyDataBytes ?? 0);
  const disabled = Boolean(busy) || !supported;

  return (
    <div className="settings-pane kernel-pane">
      <div className="pane-desc">
        {t("管理指纹内核（{0}）：下载 / 导入 / 切换 / 清内核缓存 / 清理旧内核 / 检查更新；所有操作都保留全部指纹、Cookie、登录态与配置。", versionLabel)}
      </div>

      <div className="card">
        <div className="card-row">
          <div>
            <div className="card-title">{t("当前内核：{0}", statusText)}</div>
            {status?.path || status?.dir ? (
              <div className="card-sub mono" title={status.path || status.dir || ""}>
                {status.path || status.dir}
              </div>
            ) : null}
          </div>
          {busy ? <Spinner size={14} /> : null}
        </div>
        {!supported ? <div className="inline-error">{t("当前系统不支持内核级指纹浏览器")}</div> : null}
        {progress ? (
          <div className="kernel-progress">
            <div className="kernel-progress-text">{progressLabel(progress)}</div>
            <div className="kernel-progress-track">
              <div
                className="kernel-progress-fill"
                style={{
                  width:
                    progress.stage === "done"
                      ? "100%"
                      : typeof progress.percent === "number"
                        ? `${Math.max(0, Math.min(100, Math.round(progress.percent)))}%`
                        : progress.total
                          ? `${Math.max(0, Math.min(100, Math.round(((progress.downloaded ?? 0) / progress.total) * 100)))}%`
                          : "30%",
                }}
              />
            </div>
          </div>
        ) : null}
      </div>

      {/* v33.1：默认窗口位置与大小（全局设置，老号新号统一按此排布）；v38：默认折叠为一行，点标题栏展开。 */}
      <CollapseCard
        title={t("默认窗口位置与大小")}
        summary={<span>{t("高级")}</span>}
        open={layoutOpen}
        onToggle={() => setLayoutOpen((v) => !v)}
      >
        <div className="card-sub">
          {t("独立原生浏览器窗口打开时的默认位置与大小。只作用于新打开的窗口，不会移动正在使用的窗口，也绝不改账号资料、Cookie、代理、时区与 FP # 种子。")}
        </div>
        {layoutDraft ? (
          <>
            <div className="switch-row">
              <span>
                {t("每次打开强制按此样式排布")}
                <span className="switch-sub">
                  {t("开启：所有账号（含老账号）每次打开都按下面的宽高、起始位置与阶梯排布；关闭：仅新账号用默认 1280×820 + 阶梯，老账号沿用 Chrome 自己记住的位置。")}
                </span>
              </span>
              <Switch checked={layoutDraft.forceLayout} onChange={(v) => patchLayout({ forceLayout: v })} disabled={layoutSaving} />
            </div>
            <div className={`wl-grid ${layoutDraft.forceLayout ? "" : "is-off"}`}>
              <div className="wl-row">
                <span className="wl-label">{t("默认大小（DIP）")}</span>
                <div className="wl-size">
                  <input
                    className="input wl-num"
                    type="number"
                    min={640}
                    max={2560}
                    step={10}
                    value={layoutDraft.width}
                    aria-label={t("默认宽度")}
                    onChange={(e) => patchLayout({ width: e.target.value === "" ? 0 : Number(e.target.value) })}
                  />
                  <span className="wl-x">×</span>
                  <input
                    className="input wl-num"
                    type="number"
                    min={480}
                    max={1600}
                    step={10}
                    value={layoutDraft.height}
                    aria-label={t("默认高度")}
                    onChange={(e) => patchLayout({ height: e.target.value === "" ? 0 : Number(e.target.value) })}
                  />
                  <div className="tz-presets">
                    {WINDOW_SIZE_PRESETS.map((p) => (
                      <button
                        key={p.label}
                        type="button"
                        className={`tz-chip ${layoutDraft.width === p.w && layoutDraft.height === p.h ? "active" : ""}`}
                        onClick={() => patchLayout({ width: p.w, height: p.h })}
                      >
                        {p.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
              <div className="wl-row">
                <span className="wl-label">{t("起始位置")}</span>
                <div className="wl-pos">
                  <Segmented
                    ariaLabel={t("起始位置")}
                    value={layoutDraft.positionMode}
                    onChange={(v) => patchLayout({ positionMode: v })}
                    options={[
                      { value: "center", label: t("自动居中") },
                      { value: "manual", label: t("手动指定 X / Y") },
                    ]}
                  />
                  {layoutDraft.positionMode === "manual" ? (
                    <span className="wl-xy">
                      X
                      <input
                        className="input wl-num"
                        type="number"
                        min={0}
                        max={8000}
                        step={10}
                        value={layoutDraft.x}
                        aria-label="X"
                        onChange={(e) => patchLayout({ x: e.target.value === "" ? 0 : Number(e.target.value) })}
                      />
                      Y
                      <input
                        className="input wl-num"
                        type="number"
                        min={0}
                        max={8000}
                        step={10}
                        value={layoutDraft.y}
                        aria-label="Y"
                        onChange={(e) => patchLayout({ y: e.target.value === "" ? 0 : Number(e.target.value) })}
                      />
                    </span>
                  ) : null}
                </div>
              </div>
              <div className="wl-row">
                <span className="wl-label">{t("多窗自动阶梯错开")}</span>
                <div className="wl-pos">
                  <Switch checked={layoutDraft.stagger} onChange={(v) => patchLayout({ stagger: v })} disabled={layoutSaving} />
                  <span className="wl-xy">
                    {t("步长")}
                    <input
                      className="input wl-num"
                      type="number"
                      min={0}
                      max={120}
                      step={2}
                      value={layoutDraft.step}
                      aria-label={t("阶梯步长")}
                      onChange={(e) => patchLayout({ step: e.target.value === "" ? 0 : Number(e.target.value) })}
                    />
                    DIP
                  </span>
                </div>
              </div>
            </div>
            <div className="card-sub">
              {t("超过屏幕工作区右边/底边会自动换行并回绕，绝不超出屏幕与任务栏；手动 X / Y 为屏幕坐标（DIP），超出时自动夹回工作区内；宽高大于工作区时自动收紧到工作区。")}
            </div>
            <div className="row-actions">
              <button type="button" className="btn primary" disabled={layoutSaving} onClick={() => void saveLayout(layoutDraft)}>
                {layoutSaving ? t("保存中…") : t("保存设置")}
              </button>
              <button type="button" className="btn" disabled={layoutSaving} onClick={() => void saveLayout({ ...DEFAULT_WINDOW_LAYOUT })}>
                {t("恢复默认")}
              </button>
              {layoutMsg ? <span className="wl-msg ok">{tBackend(layoutMsg)}</span> : null}
            </div>
          </>
        ) : (
          <div className="card-empty">{t("正在读取窗口布局设置…")}</div>
        )}
        {layoutErr ? <div className="inline-error">{tBackend(layoutErr)}</div> : null}
      </CollapseCard>

      {/* v33.1：统一浏览器界面样式（快捷开关 + 从任意账号复制样式 + 默认折叠的高级自定义编辑器）；v38：整张卡片默认折叠为一行。 */}
      <CollapseCard
        title={t("统一浏览器界面样式")}
        summary={<span>{t("已开启隐藏 {0} 项", countQuickHidden(uiOverrides))}</span>}
        open={uiStyleOpen}
        onToggle={() => setUiStyleOpen((v) => !v)}
      >
        <div className="card-sub">
          {t("统一应用到所有独立浏览器窗口：写入各账号 Chrome 原生界面设置（Default/Preferences），不传命令行参数（零黄色警告条），绝不碰 Cookie、登录态、代理、时区、FP # 种子与指纹参数。每次打开窗口自动生效；改完点下方按钮立即同步到全部账号。")}
        </div>
        {!uiLoaded ? (
          <div className="card-empty">{t("正在读取界面样式…")}</div>
        ) : (
          <>
            {/* v33.2：快捷开关统一改写为「隐藏 XXX」口径，并收纳进可展开/收起的折叠下拉面板（平时只占一行） */}
            <button
              type="button"
              className={`ui-quick-toggle ${quickHideOpen ? "open" : ""}`}
              onClick={() => setQuickHideOpen((v) => !v)}
              aria-expanded={quickHideOpen}
            >
              <span>{t("快捷隐藏界面元素（已开启 {0} 项）", countQuickHidden(uiOverrides))}</span>
              <span className="ui-quick-caret">{quickHideOpen ? "▴" : "▾"}</span>
            </button>
            {quickHideOpen ? (
              <div className="switch-rows ui-quick-panel">
                {QUICK_HIDE_ITEMS.map((item) => (
                  <label className="switch-row" key={item.key}>
                    <span>
                      {t(item.label)}
                      <span className="switch-sub ui-inline-key">{item.key} = false</span>
                    </span>
                    <Switch
                      checked={isQuickHidden(uiOverrides, item.key)}
                      onChange={(v) => setOverride(item.key, !v)}
                    />
                  </label>
                ))}
                <div className="card-sub">
                  {t("开启 = 隐藏对应界面元素（写入 false），关闭 = 显示（写入 true）；每一项都只改 Chromium 原生界面键，不碰指纹、代理、权限与登录态。")}
                </div>
              </div>
            ) : null}

            <div className="ui-copy-row">
              <span className="wl-label">{t("从任意账号复制样式")}</span>
              <select
                className="select"
                value={templateUuid}
                onChange={(e) => setTemplateUuid(e.target.value)}
              >
                {uiAccounts.length === 0 ? <option value="">{t("暂无账号")}</option> : null}
                {uiAccounts.map((a) => (
                  <option key={a.uuid} value={a.uuid} disabled={!a.configured}>
                    {a.name}
                    {a.configured ? "" : t("（未打开过）")}
                  </option>
                ))}
              </select>
              <button
                type="button"
                className="btn sm"
                disabled={
                  !templateUuid ||
                  extracting ||
                  !uiAccounts.find((a) => a.uuid === templateUuid)?.configured
                }
                onClick={() => void extractTemplate()}
              >
                {extracting ? t("读取中…") : t("读取为模板")}
              </button>
            </div>
            <div className="card-sub">
              {t("先在任意一个 Chrome 窗口里把外观调成喜欢的样子并正常关闭，再选该账号点「读取为模板」——只提取安全的外壳/界面相关键（browser.* / bookmark_bar.* / tab_search.* / toolbar.* / side_panel.* / extensions.ui.* / ntp.* / download.* 等），绝不提取 Cookie、账号、代理、密码、站点权限与指纹参数。")}
            </div>

            <div className="row-actions">
              <button
                type="button"
                className="btn primary"
                disabled={uiSaving || uiApplying}
                onClick={() => void saveAndApplyUi()}
              >
                {uiSaving || uiApplying ? t("正在同步…") : t("保存并应用到全部账号")}
              </button>
              {uiMsg ? <span className="wl-msg ok">{tBackend(uiMsg)}</span> : null}
            </div>
            {uiRunning.length > 0 ? (
              <div className="wl-msg">
                {t("以下账号窗口正在运行，关闭重开后生效：{0}", uiRunning.join("、"))}
              </div>
            ) : null}
            {uiRejected.length > 0 ? (
              <div className="ui-warn">
                {t("以下配置项涉及受保护的键（登录态 / 账号资料 / 密码支付 / 代理 / 语言时区 / 扩展设置 / 安全或指纹），已拒绝并跳过：")}
                <ul>
                  {uiRejected.map((r, i) => (
                    <li key={`${r.key}-${i}`}>
                      <code>{r.key}</code> — {r.reason}
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
            {uiErr ? <div className="inline-error">{tBackend(uiErr)}</div> : null}

            <button type="button" className="btn sm ui-adv-toggle" onClick={() => toggleAdv(!advOpen)}>
              {advOpen ? t("收起高级自定义配置项 ▴") : t("高级自定义键值 / JSON 编辑器 ▾")}
            </button>
            {advOpen ? (
              <div className="ui-adv">
                <div className="card-sub">
                  {t("自由新增 / 修改 / 删除 Chromium 原生配置项（点路径键）。值支持：true / false / 数字 / JSON 数组或对象 / 字符串（请加双引号，例如 \"abc\"）。涉及登录态、账号资料、密码支付、代理、语言时区、扩展设置、安全或指纹的受保护键会在保存时被拒绝并跳过。")}
                </div>
                <div className="ui-rows">
                  {uiRows.map((row) => (
                    <div className="wl-row ui-row" key={row.id}>
                      <input
                        className="input ui-key"
                        value={row.key}
                        placeholder="例如 browser.show_home_button"
                        spellCheck={false}
                        onChange={(e) => updateRow(row.id, { key: e.target.value })}
                      />
                      <span className="wl-x">=</span>
                      <input
                        className="input ui-val"
                        value={row.text}
                        placeholder='true / 36 / ["a"] / "文本"'
                        spellCheck={false}
                        onChange={(e) => updateRow(row.id, { text: e.target.value })}
                      />
                      <button
                        type="button"
                        className="btn sm ui-row-del"
                        title={t("删除这一项")}
                        onClick={() => removeRow(row.id)}
                      >
                        ×
                      </button>
                    </div>
                  ))}
                </div>
                <div className="row-actions">
                  <button type="button" className="btn sm" onClick={() => addRow()}>
                    + {t("添加配置项")}
                  </button>
                  <button type="button" className="btn sm primary" onClick={() => applyRows()}>
                    {t("应用编辑")}
                  </button>
                </div>
                <div className="ui-json-head">
                  <span className="wl-label">{t("高级 JSON（整表替换）")}</span>
                  <button
                    type="button"
                    className="btn sm"
                    onClick={() => {
                      setJsonText(JSON.stringify(uiOverrides, null, 2));
                      setJsonErr("");
                    }}
                  >
                    {t("从当前配置生成")}
                  </button>
                  <button type="button" className="btn sm" onClick={() => applyJson()}>
                    {t("应用 JSON")}
                  </button>
                </div>
                <textarea
                  className="textarea ui-json"
                  rows={8}
                  value={jsonText}
                  spellCheck={false}
                  placeholder='{ "bookmark_bar.show_on_all_tabs": true }'
                  onChange={(e) => {
                    setJsonText(e.target.value);
                    setJsonErr("");
                  }}
                />
                {jsonErr ? <div className="inline-error">{jsonErr}</div> : null}
              </div>
            ) : null}
          </>
        )}
      </CollapseCard>

      <CollapseCard
        title={t("切换 / 替换内核")}
        summary={
          <span>
            {kernels ? t("已安装 {0} 个", kernels.kernels.length) : kernelsLoading ? t("读取中…") : "-"}
          </span>
        }
        open={kernelsOpen}
        onToggle={() => setKernelsOpen((v) => !v)}
      >
        <div className="card-sub">
          {t("本机已安装的全部内核（扫描 %LOCALAPPDATA%，列出含 chrome.exe 的目录）。点「切换到此内核」即可换用另一版本；只改当前内核选择，绝不动账号资料、Cookie、代理、时区与 FP # 种子。")}
        </div>
        {kernelsLoading ? (
          <div className="card-empty">{t("正在扫描已安装内核…")}</div>
        ) : kernels && kernels.kernels.length > 0 ? (
          <div className="kernel-list">
            {kernels.kernels.map((k) => (
              <div key={k.path} className={`kernel-item ${k.active ? "active" : ""}`}>
                <div className="kernel-item-info">
                  <div className="kernel-item-title">
                    <span>{k.label}</span>
                    {k.active ? <span className="badge blue">{t("当前使用")}</span> : null}
                    {k.inUse ? <span className="badge green">{t("运行中")}</span> : null}
                  </div>
                  <div className="kernel-item-meta" title={k.exePath}>
                    {k.name} · {formatFileBytes(k.sizeBytes)}
                  </div>
                </div>
                <button
                  type="button"
                  className="btn sm"
                  disabled={disabled || k.active}
                  onClick={() =>
                    setPendingConfirm({
                      title: t("确认切换内核"),
                      message: t(
                        "将把当前使用的指纹内核切换为「{0}」。只改当前内核选择，绝不动账号资料、Cookie、代理、时区与 FP # 种子。确定继续？",
                        k.label
                      ),
                      confirmLabel: t("确认切换"),
                      run: () => void switchKernel(k.path),
                    })
                  }
                >
                  {busy === "switch" ? t("切换中…") : k.active ? t("当前使用") : t("切换到此内核")}
                </button>
              </div>
            ))}
          </div>
        ) : (
          <div className="card-empty">{t("未扫描到已安装的内核目录")}</div>
        )}
      </CollapseCard>

      {/* v39.1：「内核安装与更新」默认折叠：自动下载内核 / 手动导入 zip / 检查内核更新 */}
      <CollapseCard
        title={t("内核安装与更新")}
        summary={<span>{t("下载 · 导入 · 检查更新")}</span>}
        open={installOpen}
        onToggle={() => setInstallOpen((v) => !v)}
      >
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("自动下载内核")}</div>
            <div className="card-sub">{t("从官方 Release 直链自动下载并安装默认内核（若已有旧内核，会自动改名保留为可切换备份）")}</div>
          </div>
          <button
            type="button"
            className="btn"
            disabled={disabled}
            onClick={() =>
              setPendingConfirm({
                title: installed ? t("确认重新下载安装内核") : t("确认自动下载内核"),
                message: t(
                  "将从官方 Release 直链下载默认指纹内核（Moltskin 159）并安装；若已有旧内核，会自动改名保留为可切换备份。不会影响账号资料、Cookie、登录态、配置与 FP # 种子。确定继续？"
                ),
                confirmLabel: t("确认下载安装"),
                run: () => void install(),
              })
            }
          >
            {busy === "install" ? t("下载安装中…") : installed && !status?.needs_upgrade ? t("重新下载安装") : t("自动下载内核")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("手动导入 zip")}</div>
            <div className="card-sub">{t("直接选择本地已下载好的内核 zip 导入安装（自动识别版本；旧内核自动保留为可切换备份）")}</div>
          </div>
          <button
            type="button"
            className="btn"
            disabled={disabled}
            onClick={() =>
              setPendingConfirm({
                title: t("确认手动导入内核 zip"),
                message: t(
                  "将选择一个本地已下载好的内核 zip 导入安装（自动识别版本；旧内核自动保留为可切换备份）。不会影响账号资料、Cookie、登录态、配置与 FP # 种子。确定继续？"
                ),
                confirmLabel: t("选择 zip 并导入"),
                run: () => void importZip(),
              })
            }
          >
            {busy === "import" ? t("导入中…") : t("手动导入 zip")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("检查内核更新")}</div>
            <div className="card-sub">{t("查询 Moltskin-Browser 最新 Release 的 Windows 独立内核资产，只做查询并展示更新内容与版本对比；是否升级完全由你决定")}</div>
          </div>
          <button
            type="button"
            className="btn"
            disabled={disabled || updateChecking}
            onClick={() =>
              setPendingConfirm({
                title: t("确认检查内核更新"),
                message: t(
                  "将联网查询 Moltskin-Browser 最新 Release 的 Windows 独立内核资产，只做查询并展示更新内容与版本对比；不会自动下载或安装，是否升级完全由你决定。确定继续？"
                ),
                confirmLabel: t("确认检查"),
                run: checkUpdate,
              })
            }
          >
            {updateChecking ? t("检查中…") : t("检查更新")}
          </button>
        </div>
      </CollapseCard>

      {/* v39.1：「内核清理与维护」默认折叠：一键清内核缓存 / 一键清理旧内核 / 旧内核残留（展开时才触发扫描，保持零卡顿） */}
      <CollapseCard
        title={t("内核清理与维护")}
        summary={
          <span>
            {scanLoading
              ? t("扫描中…")
              : scan
                ? hasOld
                  ? t("可释放 {0}", formatFileBytes(oldFreedBytes) || "0KB")
                  : t("无残留")
                : t("缓存清理 · 旧内核残留")}
          </span>
        }
        open={cleanOpen}
        onToggle={() => {
          const next = !cleanOpen;
          setCleanOpen(next);
          if (next) ensureScan();
        }}
      >
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("一键清内核缓存")}</div>
            <div className="card-sub">{t("仅清理各账号内核里可重新生成的组件/缓存垃圾（如 SODA、component_crx_cache、ShaderCache 等），绝不碰 Cookie、登录态、指纹种子与配置；协议聊天缓存请到左侧「协议缓存」管理")}</div>
          </div>
          <button
            type="button"
            className="btn"
            disabled={disabled}
            onClick={() =>
              setPendingConfirm({
                title: t("确认清理内核缓存"),
                message: t(
                  "将扫描各账号的指纹内核资料目录，仅清理可重新生成的组件 / 缓存垃圾（如 SODA、component_crx_cache、ShaderCache 等）；绝不碰 Cookie、登录态、指纹种子与配置。确定继续？"
                ),
                confirmLabel: t("确认清理"),
                run: () => void clearCache(),
              })
            }
          >
            {busy === "cache" ? t("清理中…") : t("一键清内核缓存")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("一键清理旧内核")}</div>
            <div className="card-sub">{t("自动保护当前在用内核，仅清理 %LOCALAPPDATA% 下其他旧内核前缀目录（apostate-* / fingerprint-chromium* / moltskin-*）及旧版数据目录，绝不误删其他软件和 com.commandroom.app 数据")}</div>
          </div>
          <button
            type="button"
            className="btn"
            disabled={disabled || scanLoading}
            onClick={() =>
              setPendingConfirm({
                title: t("确认清理旧内核"),
                message: hasOld
                  ? t(
                      "将清理 %LOCALAPPDATA% 下 {0} 项旧内核残留（apostate-* / fingerprint-chromium* / moltskin-* 及旧版数据目录），预计释放 {1}。当前在用内核与 com.commandroom.app 的指纹 / Cookie / 配置全部保留，确定继续？",
                      oldItemCount,
                      formatFileBytes(oldFreedBytes) || "0KB"
                    )
                  : scan
                    ? t("当前未发现可清理的旧内核残留，仍要执行一次清理扫描吗？当前在用内核与 com.commandroom.app 的全部指纹 / Cookie / 配置都会保留。")
                    : t("将扫描 %LOCALAPPDATA% 下旧内核残留（apostate-* / fingerprint-chromium* / moltskin-* 及旧版数据目录）并清理；当前在用内核与 com.commandroom.app 的全部指纹 / Cookie / 配置都会保留。确定继续？"),
                confirmLabel: t("确认清理"),
                run: () => void cleanOld(),
              })
            }
          >
            {busy === "remove" ? t("清理中…") : t("一键清理旧内核")}
          </button>
        </div>
        <div className="kernel-old-section">
          <div className="kernel-old-head">
            <span className="card-title small">{t("旧内核残留")}</span>
            <span className="collapse-summary">
              {scanLoading
                ? t("扫描中…")
                : scan
                  ? hasOld
                    ? t("可释放 {0}", formatFileBytes(oldFreedBytes) || "0KB")
                    : t("无残留")
                  : t("展开时自动扫描")}
            </span>
          </div>
        {scanLoading ? (
          <div className="card-empty">{t("正在扫描旧内核目录…")}</div>
        ) : !scan ? (
          <div className="card-empty">{t("尚未扫描旧内核目录，重新展开本卡片即可扫描")}</div>
        ) : hasOld ? (
          <div className="kernel-old-list">
            {oldDirs.map((d) => (
              <div key={d.path} className="kernel-old-item">
                <span className="mono" title={d.path}>
                  {d.name}
                </span>
                <span>{formatFileBytes(d.sizeBytes)}</span>
              </div>
            ))}
            {legacy ? (
              <div className="kernel-old-item">
                <span className="mono" title={legacy.path}>
                  {t("旧版数据目录 {0}", legacy.name)}
                </span>
                <span>{formatFileBytes(legacy.sizeBytes)}</span>
              </div>
            ) : null}
            <div className="kernel-old-total">
              {t("合计可释放：{0}", formatFileBytes((scan?.oldTotalBytes ?? 0) + (scan?.legacyDataBytes ?? 0)))}
            </div>
          </div>
        ) : (
          <div className="card-empty">{t("无旧内核残留")}</div>
        )}
        {scan?.currentName ? (
          <div className="card-sub">{t("当前保留（不删）：{0} 与 com.commandroom.app 全部指纹 / Cookie / 配置", scan.currentName)}</div>
        ) : null}
        </div>
      </CollapseCard>


      {updateError ? <div className="inline-error">{tBackend(updateError)}</div> : null}
      {update ? (
        <div className={`card kernel-update-box ${update.updateAvailable ? "has-update" : ""}`}>
          <div className="card-row">
            <div className="card-title">{update.updateAvailable ? t("发现新内核版本") : t("已是最新内核")}</div>
            {update.releaseTag ? <span className="badge">{`Release ${update.releaseTag}`}</span> : null}
          </div>
          <div className="kernel-update-rows">
            <div className="kv-row">
              <span>{t("当前版本")}</span>
              <strong>{update.currentLabel || versionLabel}</strong>
            </div>
            <div className="kv-row">
              <span>{t("最新版本")}</span>
              <strong>
                {[update.assetVersion ? `Moltskin ${update.assetVersion}` : "", update.assetTag ? `(${update.assetTag})` : ""].filter(Boolean).join(" ") ||
                  update.assetName ||
                  "-"}
              </strong>
            </div>
            {update.assetName ? (
              <div className="card-sub mono">
                {update.assetName}
                {update.sizeBytes > 0 ? ` · ${formatFileBytes(update.sizeBytes)}` : ""}
              </div>
            ) : null}
            {update.sha256 ? <div className="card-sub mono">SHA-256: {update.sha256}</div> : null}
            {update.publishedAt ? <div className="card-sub">{t("发布时间：{0}", update.publishedAt)}</div> : null}
          </div>
          <div className="card-title small">{t("更新内容")}</div>
          <pre className="kernel-notes">{(update.notes || "").trim() || t("（该 Release 未附带更新说明）")}</pre>
          {update.updateAvailable && update.downloadUrl && update.assetName ? (
            <div className="kernel-update-actions">
              <button
                type="button"
                className="btn"
                disabled={disabled}
                onClick={() =>
                  setPendingConfirm({
                    title: t("确认下载并安装此版本"),
                    message: t(
                      "将下载并安装新内核版本（{0}，{1}），安装后旧内核自动保留为可切换备份；不会影响账号资料、Cookie、登录态、配置与 FP # 种子。确定继续？",
                      update.assetTag || update.assetVersion || update.assetName,
                      update.assetName || "-"
                    ),
                    confirmLabel: t("确认下载安装"),
                    run: () => void installUpdate(),
                  })
                }
              >
                {busy === "update" ? t("下载安装中…") : t("下载并安装此版本（{0}）", update.assetTag || update.assetVersion || update.assetName)}
              </button>
            </div>
          ) : null}
        </div>
      ) : null}

      {removeRes ? (
        <div className="result-box">
          <strong>
            {removeRes.removed.length > 0
              ? t("已删除 {0} 项旧内核残留，释放 {1}", removeRes.removed.length, formatFileBytes(removeRes.freedBytes))
              : t("未发现可删的旧内核残留")}
          </strong>
          {removeRes.removed.length > 0 ? <div className="result-sub">{removeRes.removed.map((d) => d.name).join("、")}</div> : null}
          {removeRes.skipped.length > 0 ? <div className="result-sub">{t("有 {0} 项正在使用或无法删除已跳过", removeRes.skipped.length)}</div> : null}
        </div>
      ) : null}
      {cacheRes ? (
        <div className="result-box">
          <strong>{t("已扫描 {0} 个账号，释放 {1}", cacheRes.accounts, formatFileBytes(cacheRes.freedBytes))}</strong>
          {cacheRes.skipped > 0 ? (
            <div className="result-sub">{t("另有 {0} 个文件正被运行中的内核占用已跳过；关闭该账号窗口或重启软件后会自动再次清理。", cacheRes.skipped)}</div>
          ) : null}
        </div>
      ) : null}
      {message ? <div className="result-box">{tBackend(message)}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}

      {/* v35.5：正面居中确认框（独立 fixed 遮罩层，永远盖在设置弹窗最上方，不被滚动区遮住） */}
      {pendingConfirm ? (
        <div className="helm-front-overlay" role="presentation">
          <div className="helm-front-dialog" role="alertdialog" aria-modal="true" aria-label={pendingConfirm.title}>
            <div className={`helm-front-title ${pendingConfirm.danger ? "is-error" : ""}`}>{pendingConfirm.title}</div>
            <div className="helm-front-msg">{pendingConfirm.message}</div>
            <div className="helm-front-actions">
              <button
                type="button"
                className="btn sm"
                disabled={Boolean(busy)}
                onClick={() => setPendingConfirm(null)}
              >
                {t("取消")}
              </button>
              <button
                type="button"
                className={`btn sm ${pendingConfirm.danger ? "danger" : ""}`}
                disabled={Boolean(busy)}
                onClick={() => {
                  const c = pendingConfirm;
                  setPendingConfirm(null);
                  c.run();
                }}
              >
                {pendingConfirm.confirmLabel}
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {/* v35.5：正面居中结果弹窗（扫描账号数 / 释放空间 / 跳过占用提示 / 更新检查结果等） */}
      {resultDialog ? (
        <div className="helm-front-overlay" role="presentation">
          <div className="helm-front-dialog" role="alertdialog" aria-modal="true" aria-label={resultDialog.title}>
            <div className={`helm-front-title ${resultDialog.ok ? "is-ok" : "is-error"}`}>{resultDialog.title}</div>
            <div className="helm-front-msg" style={{ whiteSpace: "pre-line" }}>
              {resultDialog.ok ? resultDialog.message : tBackend(resultDialog.message)}
            </div>
            <div className="helm-front-actions">
              <button type="button" className="btn sm primary" onClick={() => setResultDialog(null)} autoFocus>
                {t("确定")}
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
