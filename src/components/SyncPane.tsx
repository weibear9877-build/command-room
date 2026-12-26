import { useEffect, useState } from "react";
import * as api from "../lib/ipc";
import { acceptSnapshot, confirmAction, useStore } from "../lib/store";
import type {
  AppSettings,
  CloudSyncRequestConfig,
  ImportSyncBundleResponse,
  LanSyncShareInfo,
  SyncImportSummary,
} from "../types";
import { Switch } from "./common";
import { t, tBackend } from "../i18n";

function buildCloudConfig(settings: AppSettings, overrides?: Partial<CloudSyncRequestConfig>): CloudSyncRequestConfig {
  const w = settings.webdav;
  return {
    provider: w?.provider ?? "google_drive",
    url: w?.url ?? "",
    username: w?.username ?? "",
    password: w?.password ?? "",
    filename: w?.filename ?? null,
    authHeaderName: w?.authHeaderName ?? "",
    authToken: w?.authToken ?? "",
    gistId: w?.gistId ?? "",
    slotId: w?.slotId ?? "default",
    syncRealtimeEnabled: w?.syncRealtimeEnabled ?? true,
    gdriveClientId: w?.gdriveClientId ?? "",
    gdriveClientSecret: w?.gdriveClientSecret ?? "",
    gdriveRefreshToken: w?.gdriveRefreshToken ?? "",
    ...overrides,
  };
}

function summaryText(s: SyncImportSummary): string {
  const parts = [
    t("新增 {0} 账号", s.addedAccounts),
    t("更新 {0} 账号", s.updatedAccounts),
    t("同步 {0} 个登录态", s.importedCookieAccounts),
  ];
  if (s.mergedGroups) parts.push(t("合并 {0} 个群聊", s.mergedGroups));
  if (s.syncedChromeVersion) parts.push(t("沿用电脑端内核 {0}", s.syncedChromeVersion));
  if (s.adoptedGoogleDrive) parts.push(t("已采纳电脑端 Google Drive 授权"));
  return parts.join(" · ");
}

function fmtTime(ms?: number | null): string {
  if (!ms) return "-";
  try {
    return new Date(ms).toLocaleString();
  } catch {
    return String(ms);
  }
}

// ============ v35：Cloudflare Worker 实时同步卡片 ============
function CloudflareSyncCard() {
  const snapshot = useStore((s) => s.snapshot);
  const settings = snapshot?.settings;
  const status = snapshot?.cfSyncStatus;
  const [url, setUrl] = useState(settings?.cfSync?.url ?? "");
  const [pass, setPass] = useState(settings?.cfSync?.passphrase ?? "");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [showHelp, setShowHelp] = useState(false);

  useEffect(() => {
    setUrl(settings?.cfSync?.url ?? "");
    setPass(settings?.cfSync?.passphrase ?? "");
  }, [settings?.cfSync?.url, settings?.cfSync?.passphrase]);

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

  const enabled = Boolean(settings?.cfSync?.enabled || status?.enabled);
  const stateText = status?.connected
    ? t("已连接（实时推送中）")
    : status?.connecting
      ? t("连接中…")
      : enabled
        ? t("已开启（等待连接）")
        : t("未开启");
  const stateClass = status?.connected ? "on" : status?.connecting ? "wait" : enabled ? "idle" : "off";

  return (
    <div className="card sync-card cf-sync-card">
      <div className="card-title">
        {t("Cloudflare Worker 实时同步")}
        <span className={`sync-dot ${stateClass}`} />
        <span className="sync-state-text">{stateText}</span>
      </div>
      <div className="card-sub">
        {t("填 Worker 地址 + 房间加密口令后开启：账号配置、代理、Cookie、内核版本号与本地协议聊天记录全部在本机 AES-256-GCM 加密后实时互通；Worker 只转发密文，看不到任何明文。Windows 与 iOS 通用，两端填同一个口令即可。")}
      </div>
      <div className="kv-row">
        <span className="kv-label">{t("Worker 地址")}</span>
        <input
          className="input grow mono"
          placeholder="https://helm-sync.你的子域.workers.dev"
          value={url}
          disabled={Boolean(busy)}
          onChange={(ev) => setUrl(ev.target.value)}
        />
      </div>
      <div className="kv-row">
        <span className="kv-label">{t("房间加密口令")}</span>
        <input
          className="input grow"
          type="password"
          placeholder={t("两端填同一个口令（新口令至少 10 个字符，旧口令可沿用）")}
          value={pass}
          disabled={Boolean(busy)}
          onChange={(ev) => setPass(ev.target.value)}
        />
      </div>
      <div className="sync-actions">
        <button
          type="button"
          className="btn primary"
          disabled={Boolean(busy) || !url.trim() || pass.trim().length < 4}
          onClick={() =>
            void run("start", async () => {
              acceptSnapshot(await api.cfSyncStart(url.trim(), pass));
              setNotice(t("已开启 Cloudflare Worker 实时同步"));
            })
          }
        >
          {busy === "start" ? t("连接中…") : enabled ? t("保存并重连") : t("开启实时同步")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={Boolean(busy) || !enabled}
          onClick={() =>
            void run("stop", async () => {
              acceptSnapshot(await api.cfSyncStop());
              setNotice(t("已停止实时同步"));
            })
          }
        >
          {t("停止")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={Boolean(busy) || !url.trim() || pass.trim().length < 4}
          onClick={() =>
            void run("now", async () => {
              acceptSnapshot(await api.cfSyncSyncNow());
              setNotice(t("已立即同步一次"));
            })
          }
        >
          {busy === "now" ? t("同步中…") : t("立即同步")}
        </button>
        <button
          type="button"
          className="btn danger-outline"
          disabled={Boolean(busy) || !url.trim() || pass.trim().length < 4}
          onClick={() => {
            confirmAction(
              t("清空云端房间数据"),
              t("确定清空 Cloudflare 云端房间里的同步快照吗？只清理云端（Worker 端）密文，本机数据不受影响，且无法撤销；房间仍绑定当前口令。"),
              t("清空云端"),
              true,
              () => {
                void run("clear", async () => {
                  acceptSnapshot(await api.cfSyncClearRoom());
                  setNotice(t("已清空云端房间数据（本机数据未受影响）"));
                });
              }
            );
          }}
        >
          {busy === "clear" ? t("清空中…") : t("清空云端房间数据")}
        </button>
        <span className="field-hint">{t("上次同步：{0}", fmtTime(status?.lastSyncAtMs || 0))}</span>
      </div>
      {status?.lastError ? <div className="inline-error">{tBackend(status.lastError)}</div> : null}
      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
      {status?.roomId ? (
        <div className="card-sub mono">
          {t("房间 ID")}: {status.roomId} · {t("上次推送：{0}", fmtTime(status?.lastPushAtMs || 0))}
        </div>
      ) : null}
      <button type="button" className="link-btn sync-help-toggle" onClick={() => setShowHelp((v) => !v)}>
        {showHelp ? t("收起 Worker 部署步骤") : t("查看 Cloudflare Worker 傻瓜部署步骤")}
      </button>
      {showHelp ? (
        <ol className="sync-help-list">
          <li>{t("登录 Cloudflare 控制台 → Workers & Pages → Create → Create Worker，名字随意（如 helm-sync），点 Deploy。")}</li>
          <li>{t("点 Edit code，把仓库 scripts/cloudflare-sync-worker.js 的全部内容粘贴进去覆盖默认代码，点 Deploy。")}</li>
          <li>{t("进入该 Worker → Settings → Bindings → 添加 Durable Object：变量名 HELM_SYNC_ROOM、类名 HelmSyncRoom（免费套餐选 SQLite 存储）。")}</li>
          <li>{t("Settings → Runtime（或 Migrations）→ 加一条迁移：tag 填 v1，new_sqlite_classes 填 HelmSyncRoom，保存并 Deploy。")}</li>
          <li>{t("回到 Worker 概览复制 https://helm-sync.xxx.workers.dev 地址，填到上面的「Worker 地址」，再在电脑端与 iPhone 端填同一个「房间加密口令」并开启即可。")}</li>
        </ol>
      ) : null}
    </div>
  );
}

// ============ 谷歌云盘同步 + 云同步配置码卡片 ============
function GoogleDriveCard() {
  const snapshot = useStore((s) => s.snapshot);
  const settings = snapshot?.settings;
  const platform = snapshot?.platform ?? "";
  const isIos = platform === "ios";
  const isMobile = platform === "ios" || platform === "android";
  const w = settings?.webdav;
  const [includeProxy, setIncludeProxy] = useState(Boolean(w?.autoIncludeProxy ?? true));
  const [includeFull, setIncludeFull] = useState(Boolean(w?.autoIncludeFullConfig ?? true));
  const [pass, setPass] = useState(w?.syncPassphrase ?? "");
  const [clientId, setClientId] = useState(w?.gdriveClientId ?? "");
  const [clientSecret, setClientSecret] = useState(w?.gdriveClientSecret ?? "");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [configUri, setConfigUri] = useState("");
  const [qrSvg, setQrSvg] = useState("");
  const [uriDraft, setUriDraft] = useState("");
  const [showHelp, setShowHelp] = useState(false);

  useEffect(() => {
    setIncludeProxy(Boolean(w?.autoIncludeProxy ?? true));
    setIncludeFull(Boolean(w?.autoIncludeFullConfig ?? true));
    setPass(w?.syncPassphrase ?? "");
    setClientId(w?.gdriveClientId ?? "");
    setClientSecret(w?.gdriveClientSecret ?? "");
  }, [w?.autoIncludeProxy, w?.autoIncludeFullConfig, w?.syncPassphrase, w?.gdriveClientId, w?.gdriveClientSecret]);

  const authorized = Boolean(w?.gdriveRefreshToken?.trim());
  const configured = authorized && Boolean(w?.gdriveClientId?.trim());
  const googleConfig = () => buildCloudConfig(settings!, { provider: "google_drive" });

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

  return (
    <div className="card sync-card">
      <div className="card-title">
        {t("谷歌云盘同步（Google Drive）")}
        <span className={`sync-dot ${configured ? "on" : "off"}`} />
        <span className="sync-state-text">{configured ? t("已授权") : t("未授权")}</span>
      </div>
      <div className="card-sub">
        {t("所有账号、代理、Cookie、内核版本号与协议聊天记录在本机用同步口令 AES-256-GCM 加密后，才存到你的 Google Drive 私有备份文件；拉取采用增量合并，不删除本机已有账号。")}
      </div>
      {!configured ? (
        <div className="card-sub">
          {isIos
            ? t("iOS 不打开网页授权：请在电脑端《同步》里生成「云同步配置码」后在本页扫码/粘贴导入，或让电脑端用同步包 / Cloudflare 实时同步带上已授权的 Google Drive 配置。")
            : t("尚未授权 Google Drive：电脑端填写桌面 OAuth Client ID / Secret 后点「浏览器授权登录」，或从其他设备导入「云同步配置码」。")}
        </div>
      ) : null}
      {!isIos ? (
        <>
          <div className="kv-row">
            <span className="kv-label">{t("Google OAuth Client ID")}</span>
            <input
              className="input grow mono"
              placeholder="xxxxx.apps.googleusercontent.com"
              value={clientId}
              disabled={Boolean(busy)}
              onChange={(ev) => setClientId(ev.target.value)}
            />
          </div>
          <div className="kv-row">
            <span className="kv-label">{t("Google OAuth Client Secret")}</span>
            <input
              className="input grow mono"
              placeholder="GOCSPX-..."
              value={clientSecret}
              disabled={Boolean(busy)}
              onChange={(ev) => setClientSecret(ev.target.value)}
            />
          </div>
          <div className="sync-actions">
            <button
              type="button"
              className="btn"
              disabled={Boolean(busy) || !clientId.trim() || !clientSecret.trim()}
              onClick={() =>
                void run("oauth", async () => {
                  const res = await api.googleDriveOAuthAuthorize(clientId.trim(), clientSecret.trim());
                  setNotice(res.message || t("Google Drive 授权成功"));
                  acceptSnapshot(await api.getManagerState());
                })
              }
            >
              {busy === "oauth" ? t("等待浏览器授权…") : t("浏览器授权登录 Google Drive")}
            </button>
          </div>
        </>
      ) : null}
      <div className="kv-row">
        <span className="kv-label">{t("同步加密口令")}</span>
        <input
          className="input grow"
          type="password"
          placeholder={t("至少 10 个字符（所有设备填同一个，旧口令可沿用）")}
          value={pass}
          disabled={Boolean(busy)}
          onChange={(ev) => setPass(ev.target.value)}
        />
      </div>
      <div className="sync-switch-row">
        <label className="switch-row">
          <span>{t("包含代理配置")}</span>
          <Switch checked={includeProxy} onChange={setIncludeProxy} disabled={Boolean(busy)} />
        </label>
        <label className="switch-row">
          <span>{t("包含完整应用配置与协议聊天记录")}</span>
          <Switch checked={includeFull} onChange={setIncludeFull} disabled={Boolean(busy)} />
        </label>
      </div>
      <div className="sync-actions">
        <button
          type="button"
          className="btn primary"
          disabled={Boolean(busy) || !configured || pass.trim().length < 4}
          onClick={() =>
            void run("push", async () => {
              const res = await api.pushCloudSync({
                config: googleConfig(),
                passphrase: pass.trim(),
                includeProxy,
                includeFullConfig: includeFull,
              });
              setNotice(
                t("已加密上传 {0} 个账号（{1} 个登录态，约 {2} KB）到谷歌云盘", res.accountCount, res.cookieAccountCount, Math.max(1, Math.round(res.sizeBytes / 1024)))
              );
              acceptSnapshot(await api.getManagerState());
            })
          }
        >
          {busy === "push" ? t("上传中…") : t("上传到谷歌云盘")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={Boolean(busy) || !configured || pass.trim().length < 4}
          onClick={() =>
            void run("pull", async () => {
              const res = await api.pullCloudSync({
                config: googleConfig(),
                passphrase: pass.trim(),
                includeProxy,
                includeFullConfig: includeFull,
              });
              acceptSnapshot(res.snapshot);
              setNotice(t("已从谷歌云盘拉取并合并：{0}", summaryText(res.summary)));
            })
          }
        >
          {busy === "pull" ? t("拉取中…") : t("从谷歌云盘拉取并合并")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={Boolean(busy) || !configured}
          onClick={() =>
            void run("test", async () => {
              const res = await api.testCloudSync(googleConfig());
              setNotice(res.message || (res.ok ? t("云端连接测试通过") : t("连接测试失败")));
            })
          }
        >
          {t("测试连接")}
        </button>
      </div>
      {w?.lastSyncStatus ? <div className="card-sub">{tBackend(w.lastSyncStatus)}</div> : null}

      <div className="sync-subcard">
        <div className="card-title small">{t("云同步配置码（电脑端 → 手机一键带入谷歌云盘授权）")}</div>
        <div className="card-sub">
          {t("配置码里包含当前同步渠道、同步口令与已授权的 Google Drive 凭据（仅在你两台设备间传递）。电脑端点「生成同步配置码」，iPhone 点「扫描配置码」即可免网页授权直接拉取谷歌云盘同步包。")}
        </div>
        <div className="sync-actions">
          {!isMobile ? (
            <button
              type="button"
              className="btn"
              disabled={Boolean(busy) || pass.trim().length < 4 || (!configured && (w?.provider ?? "google_drive") === "google_drive")}
              onClick={() =>
                void run("qr", async () => {
                  const res = await api.exportCloudSyncConfigQr({
                    config: googleConfig(),
                    syncPassphrase: pass.trim(),
                    autoSyncEnabled: Boolean(w?.autoSyncEnabled),
                    autoPullOnStartup: Boolean(w?.autoPullOnStartup ?? true),
                    autoPushOnAuth: Boolean(w?.autoPushOnAuth ?? true),
                    autoPullOnResume: Boolean(w?.autoPullOnResume ?? true),
                    autoPushIntervalMins: Number(w?.autoPushIntervalMins ?? 5) || 5,
                    autoIncludeProxy: includeProxy,
                  });
                  setConfigUri(res.configUri);
                  setQrSvg(res.qrSvg);
                })
              }
            >
              {busy === "qr" ? t("生成中…") : t("生成同步配置码")}
            </button>
          ) : (
            <button
              type="button"
              className="btn primary"
              disabled={Boolean(busy)}
              onClick={() =>
                void run("scan", async () => {
                  const scanned = await api.scanSyncQrCode();
                  if (!scanned.content.trim()) return;
                  acceptSnapshot(await api.importCloudSyncConfigUri(scanned.content.trim(), true));
                  setNotice(t("已导入配置码并尝试拉取云端同步包"));
                })
              }
            >
              {busy === "scan" ? t("读取中…") : t("扫描同步配置码并拉取")}
            </button>
          )}
          <input
            className="input grow mono"
            placeholder={t("或直接粘贴同步配置码（helm-sync-config://…）")}
            value={uriDraft}
            disabled={Boolean(busy)}
            onChange={(ev) => setUriDraft(ev.target.value)}
          />
          <button
            type="button"
            className="btn"
            disabled={Boolean(busy) || !uriDraft.trim()}
            onClick={() =>
              void run("uri", async () => {
                acceptSnapshot(await api.importCloudSyncConfigUri(uriDraft.trim(), true));
                setUriDraft("");
                setNotice(t("已导入配置码并尝试拉取云端同步包"));
              })
            }
          >
            {t("导入配置码")}
          </button>
        </div>
        {qrSvg ? (
          <div className="sync-qr-wrap">
            <div className="sync-qr-svg" dangerouslySetInnerHTML={{ __html: qrSvg }} />
            <div className="card-sub">
              {t("用 iPhone 版 Helm 的「扫描同步配置码」扫这个二维码；或在手机端粘贴下面的配置码：")}
              <textarea className="textarea mono sync-uri-text" rows={3} readOnly value={configUri} />
            </div>
          </div>
        ) : null}
      </div>

      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}

      <button type="button" className="link-btn sync-help-toggle" onClick={() => setShowHelp((v) => !v)}>
        {showHelp ? t("收起说明") : t("Google Drive 授权怎么弄？")}
      </button>
      {showHelp ? (
        <ol className="sync-help-list">
          <li>{t("在 Google Cloud Console 建一个桌面应用 OAuth Client（类型选「桌面应用」），把 Client ID / Client Secret 填到上面。")}</li>
          <li>{t("点「浏览器授权登录 Google Drive」，在打开的浏览器里用你的谷歌账号同意授权（仅电脑端可用）。")}</li>
          <li>{t("授权成功后回到这里点「生成同步配置码」，用 iPhone 版 Helm 扫码即可免网页授权拉取谷歌云盘同步包。")}</li>
        </ol>
      ) : null}
    </div>
  );
}

// ============ 局域网直传卡片 ============
function LanSyncCard() {
  const snapshot = useStore((s) => s.snapshot);
  const platform = snapshot?.platform ?? "";
  const isMobile = platform === "ios" || platform === "android";
  const [sharePass, setSharePass] = useState("");
  const [includeProxy, setIncludeProxy] = useState(false);
  const [includeFull, setIncludeFull] = useState(true);
  const [shareInfo, setShareInfo] = useState<LanSyncShareInfo | null>(null);
  const [address, setAddress] = useState("");
  const [pass, setPass] = useState("");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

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

  const applyPullResult = (res: ImportSyncBundleResponse) => {
    acceptSnapshot(res.snapshot);
    setNotice(t("已拉取并合并：{0}", summaryText(res.summary)));
  };

  return (
    <div className="card sync-card">
      <div className="card-title">{t("局域网直传 / 加密中转分享")}</div>
      <div className="card-sub">
        {t("同一 Wi-Fi 下电脑直接发给 iPhone（或反向），全程 AES-256-GCM 加密、一次有效；不需要任何云服务。")}
      </div>
      <div className="sync-switch-row">
        <label className="switch-row">
          <span>{t("分享时包含代理配置")}</span>
          <Switch checked={includeProxy} onChange={setIncludeProxy} disabled={Boolean(busy)} />
        </label>
        <label className="switch-row">
          <span>{t("分享时包含完整应用配置与协议聊天记录")}</span>
          <Switch checked={includeFull} onChange={setIncludeFull} disabled={Boolean(busy)} />
        </label>
      </div>
      <div className="sync-actions">
        <input
          className="input sync-pass-input"
          placeholder={t("分享口令（选填，至少 10 个字符，留空自动生成）")}
          value={sharePass}
          disabled={Boolean(busy)}
          onChange={(ev) => setSharePass(ev.target.value)}
        />
        <button
          type="button"
          className="btn primary"
          disabled={Boolean(busy) || Boolean(shareInfo)}
          onClick={() =>
            void run("share", async () => {
              const info = await api.startLanSyncShare({
                passphrase: sharePass.trim() || null,
                includeProxy,
                includeFullConfig: includeFull,
              });
              setShareInfo(info);
            })
          }
        >
          {busy === "share" ? t("准备中…") : t("开启分享（生成二维码）")}
        </button>
        <button
          type="button"
          className="btn"
          disabled={Boolean(busy) || !shareInfo}
          onClick={() =>
            void run("stop", async () => {
              await api.stopLanSyncShare();
              setShareInfo(null);
              setNotice(t("已停止分享"));
            })
          }
        >
          {t("停止分享")}
        </button>
      </div>
      {shareInfo ? (
        <div className="sync-qr-wrap">
          <div className="sync-qr-svg" dangerouslySetInnerHTML={{ __html: shareInfo.qrSvg }} />
          <div className="card-sub">
            {t("共 {0} 个账号（{1} 个登录态）；地址：{2}；口令：{3}；{4} 分钟内有效。对方用「扫描二维码 / 拉取」即可导入。", shareInfo.accountCount, shareInfo.cookieAccountCount, shareInfo.address, shareInfo.passphrase, Math.max(1, Math.round((shareInfo.expiresAtMs - Date.now()) / 60000)))}
          </div>
        </div>
      ) : null}
      <div className="sync-subcard">
        <div className="card-title small">{t("接收 / 拉取")}</div>
        <div className="sync-actions">
          {isMobile ? (
            <button
              type="button"
              className="btn primary"
              disabled={Boolean(busy)}
              onClick={() =>
                void run("scanpull", async () => {
                  const scanned = await api.scanSyncQrCode();
                  if (!scanned.content.trim()) return;
                  setAddress(scanned.content.trim());
                  const res = await api.pullLanSyncShare({
                    address: scanned.content.trim(),
                    passphrase: "",
                    includeProxy,
                    includeFullConfig: includeFull,
                  });
                  applyPullResult(res);
                })
              }
            >
              {busy === "scanpull" ? t("拉取中…") : t("扫码拉取")}
            </button>
          ) : null}
          <input
            className="input grow mono"
            placeholder={t("同步地址 / 二维码内容（maam-sync://… 或 192.168.1.10:52345）")}
            value={address}
            disabled={Boolean(busy)}
            onChange={(ev) => setAddress(ev.target.value)}
          />
          <input
            className="input sync-pass-input"
            placeholder={t("口令（地址里已带可留空）")}
            value={pass}
            disabled={Boolean(busy)}
            onChange={(ev) => setPass(ev.target.value)}
          />
          <button
            type="button"
            className="btn primary"
            disabled={Boolean(busy) || !address.trim()}
            onClick={() =>
              void run("pull", async () => {
                const res = await api.pullLanSyncShare({
                  address: address.trim(),
                  passphrase: pass.trim(),
                  includeProxy,
                  includeFullConfig: includeFull,
                });
                applyPullResult(res);
              })
            }
          >
            {busy === "pull" ? t("拉取中…") : t("拉取并合并")}
          </button>
        </div>
      </div>
      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
    </div>
  );
}

// ============ 加密备份文件（导入 / 导出）卡片 ============
function BackupFileCard() {
  const [pass, setPass] = useState("");
  const [includeProxy, setIncludeProxy] = useState(true);
  const [includeFull, setIncludeFull] = useState(true);
  const [bundleDraft, setBundleDraft] = useState("");
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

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

  return (
    <div className="card sync-card">
      <div className="card-title">{t("加密备份文件（导入 / 导出）")}</div>
      <div className="card-sub">
        {t("导出一份 .maam 加密备份文件（AES-256-GCM），可自行通过隔空投送 / 文件 / 微信传到另一台设备，在本页粘贴导入合并。")}
      </div>
      <div className="kv-row">
        <span className="kv-label">{t("备份口令")}</span>
        <input
          className="input grow"
          type="password"
          placeholder={t("至少 10 个字符")}
          value={pass}
          disabled={Boolean(busy)}
          onChange={(ev) => setPass(ev.target.value)}
        />
      </div>
      <div className="sync-switch-row">
        <label className="switch-row">
          <span>{t("包含代理配置")}</span>
          <Switch checked={includeProxy} onChange={setIncludeProxy} disabled={Boolean(busy)} />
        </label>
        <label className="switch-row">
          <span>{t("包含完整应用配置与协议聊天记录")}</span>
          <Switch checked={includeFull} onChange={setIncludeFull} disabled={Boolean(busy)} />
        </label>
      </div>
      <div className="sync-actions">
        <button
          type="button"
          className="btn"
          disabled={Boolean(busy) || pass.trim().length < 4}
          onClick={() =>
            void run("export", async () => {
              const res = await api.exportSyncBundle({
                passphrase: pass.trim(),
                includeProxy,
                includeFullConfig: includeFull,
              });
              setBundleDraft(res.bundleJson);
              setNotice(
                res.savedPath
                  ? t("已导出加密备份（{0} 个账号，{1} 个登录态）：{2}", res.accountCount, res.cookieAccountCount, res.savedPath)
                  : t("已生成加密备份（{0} 个账号，{1} 个登录态），请复制下面的密文保存", res.accountCount, res.cookieAccountCount)
              );
            })
          }
        >
          {busy === "export" ? t("导出中…") : t("导出加密备份")}
        </button>
        <button
          type="button"
          className="btn primary"
          disabled={Boolean(busy) || pass.trim().length < 4 || !bundleDraft.trim()}
          onClick={() =>
            void run("import", async () => {
              const res = await api.importSyncBundle({
                bundleJson: bundleDraft.trim(),
                passphrase: pass.trim(),
                includeProxy,
                includeFullConfig: includeFull,
              });
              acceptSnapshot(res.snapshot);
              setNotice(t("已导入并合并：{0}", summaryText(res.summary)));
            })
          }
        >
          {busy === "import" ? t("导入中…") : t("导入上面的加密备份并合并")}
        </button>
      </div>
      <textarea
        className="textarea mono sync-bundle-text"
        rows={4}
        placeholder={t("把 .maam 备份文件的全部内容粘贴到这里，再点「导入上面的加密备份并合并」")}
        value={bundleDraft}
        disabled={Boolean(busy)}
        onChange={(ev) => setBundleDraft(ev.target.value)}
      />
      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
    </div>
  );
}

export function SyncPane() {
  const snapshot = useStore((s) => s.snapshot);
  const platform = snapshot?.platform ?? "";
  const isIos = platform === "ios";
  return (
    <div className="settings-pane sync-pane">
      {isIos ? (
        <div className="card ios-protocol-banner-card">
          <div className="card-sub">
            {t("iOS 版仅支持纯协议模式：所有账号都在电脑端指纹浏览器登录后，通过下面的同步方式带到 iPhone；iPhone 端不会打开任何网页聊天或网页弹窗。")}
          </div>
        </div>
      ) : null}
      <CloudflareSyncCard />
      <GoogleDriveCard />
      <LanSyncCard />
      <BackupFileCard />
    </div>
  );
}
