import { useCallback, useEffect, useState } from "react";
import type {
  FpCacheClearResult,
  FpKernelProgressPayload,
  FpKernelStatus,
  FpKernelUpdateInfo,
  InstalledKernelList,
  OldKernelRemoveResult,
  OldKernelScan,
} from "../types";
import * as api from "../lib/ipc";
import { onEvent } from "../lib/ipc";
import { formatFileBytes } from "../lib/format";
import { t, tBackend } from "../i18n";
import { Spinner } from "./common";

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
  const [scanLoading, setScanLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [update, setUpdate] = useState<FpKernelUpdateInfo | null>(null);
  const [updateChecking, setUpdateChecking] = useState(false);
  const [updateError, setUpdateError] = useState("");
  const [removeRes, setRemoveRes] = useState<OldKernelRemoveResult | null>(null);
  const [cacheRes, setCacheRes] = useState<FpCacheClearResult | null>(null);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const [progress, setProgress] = useState<FpKernelProgressPayload | null>(null);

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

  const refreshScan = useCallback(async () => {
    setScanLoading(true);
    try {
      setScan(await api.scanOldFpKernels());
    } catch {
      setScan(null);
    } finally {
      setScanLoading(false);
    }
  }, []);

  useEffect(() => {
    void api.checkFpKernelStatus().then(setStatus).catch(() => {});
    void refreshKernels();
    void refreshScan();
    let unlisten: (() => void) | null = null;
    void onEvent("fp-kernel-progress", (evt) => {
      setProgress(evt);
      if (evt.stage === "done") {
        void api.checkFpKernelStatus().then(setStatus).catch(() => {});
        window.setTimeout(() => setProgress(null), 2400);
      } else if (evt.stage === "error") {
        setError(evt.message || t("指纹内核安装失败"));
        window.setTimeout(() => setProgress(null), 400);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [refreshKernels, refreshScan]);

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
    } finally {
      setBusy(null);
    }
  };

  const install = () =>
    runAction("install", async () => {
      const out = await api.installFpKernel();
      setStatus(out);
      setMessage(t("指纹内核已安装：{0}", kernelLabel(out)));
      await refreshKernels();
      await refreshScan();
    });

  const importZip = () =>
    runAction("import", async () => {
      const out = await api.importFpKernelZip();
      if (out) {
        setStatus(out);
        setMessage(t("已导入指纹内核：{0}", kernelLabel(out)));
      } else {
        setMessage(t("已取消导入"));
      }
      await refreshKernels();
      await refreshScan();
    });

  const clearCache = () =>
    runAction("cache", async () => {
      const out = await api.clearFpBrowserCache();
      setCacheRes(out);
    });

  const cleanOld = () =>
    runAction("remove", async () => {
      const out = await api.removeOldFpKernels();
      setRemoveRes(out);
      setScan(out.scan);
      await refreshKernels();
    });

  const checkUpdate = () => {
    if (busy || updateChecking) return;
    setUpdateChecking(true);
    setUpdateError("");
    void api
      .checkFpKernelUpdate()
      .then((info) => setUpdate(info))
      .catch((err) => setUpdateError(String(err)))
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
      setMessage(t("指纹内核已更新：{0}", kernelLabel(out)));
      await refreshKernels();
      await refreshScan();
    });

  const switchKernel = (path: string) =>
    runAction("switch", async () => {
      const list = await api.switchFpKernel(path);
      setKernels(list);
      const st = await api.checkFpKernelStatus();
      setStatus(st);
      setMessage(t("已切换当前内核：{0}", list.activeLabel || kernelLabel(st)));
    });

  const oldDirs = scan?.oldDirs ?? [];
  const legacy = scan?.legacyDataDir ?? null;
  const hasOld = oldDirs.length > 0 || Boolean(legacy);
  const disabled = Boolean(busy) || !supported;

  return (
    <div className="settings-pane kernel-pane">
      <div className="pane-desc">
        {t("管理指纹内核（{0}）：下载 / 导入 / 切换 / 清缓存 / 清理旧内核 / 检查更新；所有操作都保留全部指纹、Cookie、登录态与配置。", versionLabel)}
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

      <div className="card">
        <div className="card-title">{t("切换 / 替换内核")}</div>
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
                  className={`btn sm ${k.active ? "" : "primary"}`}
                  disabled={disabled || k.active}
                  onClick={() => void switchKernel(k.path)}
                >
                  {busy === "switch" ? t("切换中…") : k.active ? t("当前使用") : t("切换到此内核")}
                </button>
              </div>
            ))}
          </div>
        ) : (
          <div className="card-empty">{t("未扫描到已安装的内核目录")}</div>
        )}
      </div>

      <div className="card">
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("自动下载内核")}</div>
            <div className="card-sub">{t("从官方 Release 直链自动下载并安装默认内核（若已有旧内核，会自动改名保留为可切换备份）")}</div>
          </div>
          <button type="button" className="btn primary" disabled={disabled} onClick={() => void install()}>
            {busy === "install" ? t("下载安装中…") : installed && !status?.needs_upgrade ? t("重新下载安装") : t("自动下载内核")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("手动导入 zip")}</div>
            <div className="card-sub">{t("直接选择本地已下载好的内核 zip 导入安装（自动识别版本；旧内核自动保留为可切换备份）")}</div>
          </div>
          <button type="button" className="btn" disabled={disabled} onClick={() => void importZip()}>
            {busy === "import" ? t("导入中…") : t("手动导入 zip")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("一键清缓存")}</div>
            <div className="card-sub">{t("仅清理各账号内核里可重新生成的组件/缓存垃圾（如 SODA、component_crx_cache、ShaderCache 等），绝不碰 Cookie、登录态、指纹种子与配置")}</div>
          </div>
          <button type="button" className="btn" disabled={disabled} onClick={() => void clearCache()}>
            {busy === "cache" ? t("清理中…") : t("一键清缓存")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("一键清理旧内核")}</div>
            <div className="card-sub">{t("自动保护当前在用内核，仅清理 %LOCALAPPDATA% 下其他旧内核前缀目录（apostate-* / fingerprint-chromium* / moltskin-*）及旧叠号目录，绝不误删其他软件和 com.commandroom.app 数据")}</div>
          </div>
          <button type="button" className="btn danger" disabled={disabled || scanLoading} onClick={() => void cleanOld()}>
            {busy === "remove" ? t("清理中…") : t("一键清理旧内核")}
          </button>
        </div>
        <div className="kernel-action">
          <div className="kernel-action-info">
            <div className="card-title">{t("检查内核更新")}</div>
            <div className="card-sub">{t("查询 Moltskin-Browser 最新 Release 的 Windows 独立内核资产，只做查询并展示更新内容与版本对比；是否升级完全由你决定")}</div>
          </div>
          <button type="button" className="btn" disabled={disabled || updateChecking} onClick={checkUpdate}>
            {updateChecking ? t("检查中…") : t("检查更新")}
          </button>
        </div>
      </div>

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
              <button type="button" className="btn primary" disabled={disabled} onClick={() => void installUpdate()}>
                {busy === "update" ? t("下载安装中…") : t("下载并安装此版本（{0}）", update.assetTag || update.assetVersion || update.assetName)}
              </button>
            </div>
          ) : null}
        </div>
      ) : null}

      <div className="card">
        <div className="card-title">{t("旧内核残留")}</div>
        {scanLoading ? (
          <div className="card-empty">{t("正在扫描旧内核目录…")}</div>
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
    </div>
  );
}
