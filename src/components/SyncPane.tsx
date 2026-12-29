import { useEffect, useRef, useState, type ChangeEvent } from "react";
import * as api from "../lib/ipc";
import { acceptSnapshot, confirmAction, useStore } from "../lib/store";
import type {
  AppSettings,
  CfRoomMeta,
  CfSyncEstimate,
  ChatMediaKinds,
  CloudSyncRequestConfig,
  SyncImportSummary,
} from "../types";
import { CollapseCard, Switch } from "./common";
import { Icon } from "./Icons";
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

// ============ v35/v36.2：Cloudflare Worker 实时同步卡片 ============
const DEFAULT_CF_CONTENT = {
  accountsAndCookies: true,
  proxies: true,
  settings: true,
  groupDefs: true,
  chatText: true,
  chatMedia: true,
};

/** v38：图片与附件 9 个细分类型（默认全开，兼容旧 `chatMedia: true`）。 */
const DEFAULT_MEDIA_KINDS: ChatMediaKinds = {
  image: true,
  video: true,
  audio: true,
  word: true,
  ppt: true,
  excel: true,
  pdf: true,
  archive: true,
  other: true,
};

/** v38：用户可切换的 10 项 = 文字 + 图片 / 视频 / 音频 / Word / PPT / Excel / PDF / 压缩包 / 其他附件；核心同步（账号 / 代理 / 群聊）锁定开启、不可关闭，软件设置不同步。 */
const USER_TOGGLE_COUNT = 10;
const MEDIA_KIND_ITEMS: Array<{ key: keyof ChatMediaKinds; label: string }> = [
  { key: "image", label: "图片" },
  { key: "video", label: "视频" },
  { key: "audio", label: "音频" },
  { key: "word", label: "Word" },
  { key: "ppt", label: "PPT" },
  { key: "excel", label: "Excel" },
  { key: "pdf", label: "PDF" },
  { key: "archive", label: "压缩包" },
  { key: "other", label: "其他附件" },
];
const ESTIMATE_MEDIA_FIELD: Record<
  keyof ChatMediaKinds,
  | "mediaImage"
  | "mediaVideo"
  | "mediaAudio"
  | "mediaWord"
  | "mediaPpt"
  | "mediaExcel"
  | "mediaPdf"
  | "mediaArchive"
  | "mediaOther"
> = {
  image: "mediaImage",
  video: "mediaVideo",
  audio: "mediaAudio",
  word: "mediaWord",
  ppt: "mediaPpt",
  excel: "mediaExcel",
  pdf: "mediaPdf",
  archive: "mediaArchive",
  other: "mediaOther",
};

function fmtMB(bytes?: number | null): string {
  const n = Number(bytes || 0);
  if (!Number.isFinite(n) || n <= 0) return "0 MB";
  const mb = n / (1024 * 1024);
  if (mb < 0.01) return "<0.01 MB";
  if (mb < 10) return `${mb.toFixed(2)} MB`;
  return `${mb.toFixed(1)} MB`;
}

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
  const [meta, setMeta] = useState<CfRoomMeta | null>(null);
  const [metaBusy, setMetaBusy] = useState(false);
  const [metaErr, setMetaErr] = useState("");
  const [estimate, setEstimate] = useState<CfSyncEstimate | null>(null);
  const [estimateBusy, setEstimateBusy] = useState(false);
  const [estimateErr, setEstimateErr] = useState("");
  const [toggling, setToggling] = useState("");
  // v38：同步内容收进可折叠摘要行（默认收起，标题直接显示「已选 X/7 项」）。
  const [contentOpen, setContentOpen] = useState(false);

  useEffect(() => {
    setUrl(settings?.cfSync?.url ?? "");
    setPass(settings?.cfSync?.passphrase ?? "");
  }, [settings?.cfSync?.url, settings?.cfSync?.passphrase]);

  const savedUrl = (settings?.cfSync?.url ?? "").trim();
  const savedPass = (settings?.cfSync?.passphrase ?? "").trim();
  const canQuery = savedUrl.length > 0 && savedPass.length >= 4;

  const refreshMeta = async (silent = false) => {
    if (!canQuery || metaBusy) return;
    setMetaBusy(true);
    if (!silent) setMetaErr("");
    try {
      const m = await api.cfSyncRoomMeta();
      setMeta(m);
      setMetaErr("");
    } catch (err) {
      if (!silent) setMetaErr(String(err));
    } finally {
      setMetaBusy(false);
    }
  };

  // 打开卡片（或保存地址/口令后）自动刷新一次云端占用（只读 /meta，很轻量）。
  useEffect(() => {
    if (!canQuery) {
      setMeta(null);
      return;
    }
    void refreshMeta(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [canQuery]);

  const rawContent = { ...DEFAULT_CF_CONTENT, ...(settings?.cfSync?.content ?? {}) };
  const chatTextOn = Boolean(rawContent.chatText);
  const rawKinds: ChatMediaKinds = {
    ...DEFAULT_MEDIA_KINDS,
    ...(settings?.cfSync?.content?.chatMediaKinds ?? {}),
  };
  // 旧版总开关 chatMedia 关闭时视为六类全关；任一类型开启即代表 chatMedia 开启。
  const mediaKinds: ChatMediaKinds = rawContent.chatMedia
    ? rawKinds
    : { image: false, video: false, audio: false, word: false, ppt: false, excel: false, pdf: false, archive: false, other: false };
  const mediaSelectedCount = MEDIA_KIND_ITEMS.filter((k) => mediaKinds[k.key]).length;
  const contentSelectedCount = (chatTextOn ? 1 : 0) + mediaSelectedCount;

  const pushContent = async (nextTop: typeof DEFAULT_CF_CONTENT, nextKinds: ChatMediaKinds) => {
    setError("");
    try {
      acceptSnapshot(
        await api.cfSyncSetContent({
          ...nextTop,
          // v38：核心同步（账号 / 代理 / 群聊）锁定开启；软件设置与界面偏好恒不同步；chatMedia 由 6 个类型推导。
          accountsAndCookies: true,
          proxies: true,
          settings: false,
          groupDefs: true,
          chatMedia: MEDIA_KIND_ITEMS.some((k) => nextKinds[k.key]),
          chatMediaKinds: nextKinds,
        })
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setToggling("");
    }
  };

  const toggleChatText = async (label: string) => {
    if (toggling) return;
    const nextOn = !chatTextOn;
    setToggling("chatText");
    setNotice(
      nextOn
        ? t("已勾选「{0}」：下次推送会包含它，拉取也会合并它", label)
        : t("已取消「{0}」：下次推送不带它，拉取也不合并它（本机已有数据绝不删除）", label)
    );
    await pushContent({ ...rawContent, chatText: nextOn }, mediaKinds);
  };

  const toggleMediaKind = async (key: keyof ChatMediaKinds, label: string) => {
    if (toggling) return;
    const nextKinds = { ...mediaKinds, [key]: !mediaKinds[key] };
    setToggling(key);
    setNotice(
      nextKinds[key]
        ? t("已勾选「{0}」：下次推送会包含它，拉取也会合并它", label)
        : t("已取消「{0}」：下次推送不带它，拉取也不合并它（本机已有数据绝不删除）", label)
    );
    await pushContent(rawContent, nextKinds);
  };

  const estimateSizes = async () => {
    if (estimateBusy) return;
    setEstimateBusy(true);
    setEstimateErr("");
    try {
      setEstimate(await api.cfSyncEstimateSizes());
    } catch (err) {
      setEstimateErr(String(err));
    } finally {
      setEstimateBusy(false);
    }
  };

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
        {t("填 Worker 地址 + 房间加密口令后开启：账号配置、代理、Cookie、内核版本号与本地协议聊天记录全部在本机 AES-256-GCM 加密后按 2MB 分段实时互通；Worker 只转发密文，看不到任何明文。Windows 与 iOS 通用，两端填同一个口令即可。")}
      </div>

      {/* v36.2：云端占用面板（GET /meta） */}
      <div className="cf-usage-panel">
        <div className="cf-usage-head">
          <span className="cf-usage-title">{t("云端占用")}</span>
          <span className="cf-usage-actions">
            <button
              type="button"
              className="btn sm"
              disabled={!canQuery || metaBusy}
              onClick={() => void refreshMeta(false)}
            >
              {metaBusy ? t("刷新中…") : t("刷新占用")}
            </button>
            <button
              type="button"
              className="btn sm"
              disabled={estimateBusy}
              onClick={() => void estimateSizes()}
            >
              {estimateBusy ? t("估算中…") : t("预估各类体积")}
            </button>
          </span>
        </div>
        {meta ? (
          <div className="cf-usage-grid">
            <div className="cf-usage-item">
              <span>{t("云端总占用")}</span>
              <strong>{meta.hasSnapshot ? fmtMB(meta.totalBytes || meta.ciphertextLength) : t("暂无快照")}</strong>
            </div>
            <div className="cf-usage-item">
              <span>{t("分块数")}</span>
              <strong>{meta.hasSnapshot ? t("{0} 块", meta.chunkCount) : "0"}</strong>
            </div>
            <div className="cf-usage-item">
              <span>{t("代号")}</span>
              <strong>{meta.hasSnapshot ? `#${meta.generation}` : "-"}</strong>
            </div>
            <div className="cf-usage-item wide">
              <span>{t("上次推送设备 / 时间")}</span>
              <strong>
                {meta.hasSnapshot
                  ? `${meta.deviceName || meta.deviceId || t("未知设备")}${meta.platform ? ` · ${meta.platform}` : ""} · ${fmtTime(meta.updatedAt)}`
                  : "-"}
              </strong>
            </div>
          </div>
        ) : (
          <div className="card-sub cf-usage-empty">
            {canQuery
              ? t("点「刷新占用」查看云端当前占用与上次推送设备")
              : t("填好并保存 Worker 地址与房间加密口令后，这里会显示云端当前总占用、分块数与上次推送设备")}
          </div>
        )}
        {metaErr ? <div className="inline-error">{tBackend(metaErr)}</div> : null}
        {estimate ? (
          <div className="cf-estimate-grid">
            <div className="cf-estimate-item">
              <span>{t("核心同步")}</span>
              <strong>
                {fmtMB(estimate.accountsAndCookies + estimate.proxies + estimate.groupDefs)}
              </strong>
            </div>
            <div className={`cf-estimate-item ${chatTextOn ? "" : "off"}`}>
              <span>{t("文字")}</span>
              <strong>{fmtMB(estimate.chatText)}</strong>
            </div>
            {MEDIA_KIND_ITEMS.map((k) => (
              <div key={k.key} className={`cf-estimate-item ${mediaKinds[k.key] ? "" : "off"}`}>
                <span>{t(k.label)}</span>
                <strong>{fmtMB(estimate[ESTIMATE_MEDIA_FIELD[k.key]])}</strong>
              </div>
            ))}
            <div className="cf-estimate-item total">
              <span>{t("合计")}</span>
              <strong>
                {fmtMB(estimate.totalBytes)} · {t("{0} 块", estimate.chunkCount)}
              </strong>
            </div>
          </div>
        ) : null}
        {estimateErr ? <div className="inline-error">{tBackend(estimateErr)}</div> : null}
      </div>

      {/* v36.2：同步内容勾选项（推送与拉取共用；取消勾选绝不删除本机数据）
          v38：收进可折叠摘要行（默认收起）——核心同步（账号 · 代理 · 群聊）锁定开启，只留 7 项用户开关：
          文字 + 图片 / 视频 / Word / PDF / Excel / 其他附件；软件设置与界面偏好不同步。 */}
      <div className={`cf-content-panel ${contentOpen ? "open" : ""}`}>
        <button
          type="button"
          className="cf-content-head"
          aria-expanded={contentOpen}
          onClick={() => setContentOpen((v) => !v)}
        >
          <span className="cf-content-title">{t("同步内容（已选 {0}/{1} 项）", contentSelectedCount, USER_TOGGLE_COUNT)}</span>
          <span className="cf-content-head-right">
            <span className="field-hint">{t("推送 / 拉取共用")}</span>
            <span className="collapse-chevron" aria-hidden="true">
              <Icon name="chevron-down" size={14} strokeWidth={2.2} />
            </span>
          </span>
        </button>
        {contentOpen ? (
          <div className="collapse-inset">
            <div className="cf-core-locked">
              <div className="cf-core-locked-info">
                <span className="cf-core-locked-title">{t("核心同步（账号 · 代理 · 群聊）")}</span>
                <span className="cf-core-locked-sub">
                  {t("账号与登录态（Cookie）· 代理与代理池配置 · 群聊名单与配置 —— 默认开启，不可关闭")}
                </span>
              </div>
              <span className="cf-core-lock">{t("已开启")}</span>
            </div>
            <div className="cf-check-grid">
              <label className={`cf-check-pill ${chatTextOn ? "on" : ""}`}>
                <input
                  type="checkbox"
                  checked={chatTextOn}
                  disabled={Boolean(busy) || Boolean(toggling)}
                  onChange={() => void toggleChatText(t("文字"))}
                />
                <span>{t("文字")}</span>
              </label>
              {MEDIA_KIND_ITEMS.map((k) => (
                <label key={k.key} className={`cf-check-pill ${mediaKinds[k.key] ? "on" : ""}`}>
                  <input
                    type="checkbox"
                    checked={mediaKinds[k.key]}
                    disabled={Boolean(busy) || Boolean(toggling)}
                    onChange={() => void toggleMediaKind(k.key, t(k.label))}
                  />
                  <span>{t(k.label)}</span>
                </label>
              ))}
            </div>
            <div className="field-hint">
              {t("文字 = 协议聊天记录的纯文字消息（单聊 / 群聊）；其余为图片与附件明细。取消勾选只影响本次推送上云的内容和拉取合并的字段，绝不删除本机已有的任何数据。")}
            </div>
          </div>
        ) : null}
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
              void refreshMeta(true);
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
              void refreshMeta(true);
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
                  void refreshMeta(true);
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
          <li>{t("点 Edit code，把仓库 scripts/cloudflare-sync-worker.js 的全部内容粘贴进去覆盖默认代码，点 Deploy（v36.2 起支持 2MB 分段上传/拉取与云端占用查询）。")}</li>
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
  // v38：谷歌云盘同步默认折叠成一行卡片（点标题栏展开）；已授权状态用右侧绿点显示。
  const [open, setOpen] = useState(false);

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
    <CollapseCard
      className="sync-card"
      title={t("谷歌云盘同步（Google Drive）")}
      summary={
        <>
          <span className={`sync-dot ${configured ? "on" : "off"}`} />
          <span className="sync-state-text">{configured ? t("已授权") : t("未授权")}</span>
        </>
      }
      open={open}
      onToggle={() => setOpen((v) => !v)}
    >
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
              {t("用 iPhone 版 Alan 的「扫描同步配置码」扫这个二维码；或在手机端粘贴下面的配置码：")}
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
          <li>{t("授权成功后回到这里点「生成同步配置码」，用 iPhone 版 Alan 扫码即可免网页授权拉取谷歌云盘同步包。")}</li>
        </ol>
      ) : null}
    </CollapseCard>
  );
}

// ============ 加密备份文件（导入 / 导出）卡片 ============
// v37：精简为仅 2 个按钮 —— 左「导出加密备份」、右「导入 .maam 文件」（点后直接弹出文件选择器并自动读取、解密导入合并）；
// 彻底删除「导入上面的加密备份并合并」按钮与整个粘贴 textarea。
function BackupFileCard() {
  const [pass, setPass] = useState("");
  const [includeProxy, setIncludeProxy] = useState(true);
  const [includeFull, setIncludeFull] = useState(true);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const passRef = useRef<HTMLInputElement | null>(null);
  const [busy, setBusy] = useState<"" | "export" | "import">("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  // v38：加密备份文件默认折叠成一行卡片（点标题栏展开）。
  const [open, setOpen] = useState(false);

  const run = async (tag: "export" | "import", fn: () => Promise<void>) => {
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

  // v37：选中 .maam 文件后直接读取、解密并导入合并（无需再点第二个导入按钮，也没有粘贴文本框）。
  const onPickFile = (ev: ChangeEvent<HTMLInputElement>) => {
    const file = ev.target.files?.[0];
    ev.target.value = "";
    if (!file) return;
    const passphrase = pass.trim();
    if (passphrase.length < 4) {
      setError(t("请先填写上面的「备份口令」，再点「导入 .maam 文件」选择文件"));
      passRef.current?.focus();
      return;
    }
    void run("import", async () => {
      setNotice(t("已读取文件 {0}（{1}），正在解密导入并合并…", file.name, fmtMB(file.size)));
      const text = await file.text();
      const trimmed = text.trim();
      if (!trimmed) throw new Error(t("备份内容为空：{0}", file.name));
      const res = await api.importSyncBundle({
        bundleJson: trimmed,
        passphrase,
        includeProxy,
        includeFullConfig: includeFull,
      });
      acceptSnapshot(res.snapshot);
      setNotice(t("已导入并合并：{0}", summaryText(res.summary)));
    });
  };

  const openPicker = () => {
    if (busy) return;
    if (pass.trim().length < 4) {
      setError(t("请先填写上面的「备份口令」，再点「导入 .maam 文件」选择文件"));
      passRef.current?.focus();
      return;
    }
    setError("");
    fileInputRef.current?.click();
  };

  return (
    <CollapseCard
      className="sync-card"
      title={t("加密备份文件（导入 / 导出）")}
      summary={<span className="sync-state-text">{t("本地 .maam 文件")}</span>}
      open={open}
      onToggle={() => setOpen((v) => !v)}
    >
      <div className="card-sub">
        {t("导出一份 .maam 加密备份文件（AES-256-GCM），可自行通过隔空投送 / 文件 / 微信传到另一台设备；导入时点「导入 .maam 文件」选择文件即可自动读取、解密导入并合并。")}
      </div>
      <div className="kv-row">
        <span className="kv-label">{t("备份口令")}</span>
        <input
          ref={passRef}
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
      <div className="sync-actions sync-backup-actions">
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
              setNotice(
                res.savedPath
                  ? t("已导出加密备份（{0} 个账号，{1} 个登录态）：{2}", res.accountCount, res.cookieAccountCount, res.savedPath)
                  : t("已导出加密备份（{0} 个账号，{1} 个登录态）", res.accountCount, res.cookieAccountCount)
              );
            })
          }
        >
          {busy === "export" ? t("导出中…") : t("导出加密备份")}
        </button>
        <input
          ref={fileInputRef}
          type="file"
          accept=".maam,.json,.txt"
          className="sync-file-input"
          onChange={onPickFile}
        />
        <button type="button" className="btn primary" disabled={Boolean(busy)} onClick={openPicker}>
          {busy === "import" ? t("导入中…") : t("导入 .maam 文件")}
        </button>
      </div>
      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
    </CollapseCard>
  );
}

export function SyncPane() {
  const snapshot = useStore((s) => s.snapshot);
  const platform = snapshot?.platform ?? "";
  const isIos = platform === "ios";
  // v39.7（第 13 项）：「允许补回本机已删内容」——清空本机已删清单（账号 / 消息），下次同步从另一台设备补回。
  const [clearedDeletedNotice, setClearedDeletedNotice] = useState("");
  const [clearingDeleted, setClearingDeleted] = useState(false);
  const askClearLocalDeleted = () => {
    confirmAction(
      t("允许补回本机已删内容？"),
      t("会清空本机的「已删清单」（只影响这台设备，不会改动另一台设备的数据）。下次点「立即同步」时，本机删除过的账号与聊天消息会从另一台设备重新补回来。"),
      t("清空本机已删记录"),
      false,
      () => {
        setClearingDeleted(true);
        setClearedDeletedNotice("");
        void api
          .clearLocalDeletedItems()
          .then((snap) => {
            acceptSnapshot(snap);
            setClearedDeletedNotice(t("已清空本机已删记录，下次点「立即同步」即可从另一台设备补回"));
          })
          .catch((err) =>
            setClearedDeletedNotice(t("清空失败：{0}", tBackend(String(err instanceof Error ? err.message : err))))
          )
          .finally(() => setClearingDeleted(false));
      }
    );
  };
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
      <BackupFileCard />
      <div className="card sync-reset-deleted-card">
        <div className="card-title">{t("允许补回本机已删内容")}</div>
        <div className="card-sub">
          {t("本机主动删除的账号与消息只记录在本机（不会发给另一台设备，也不改云端数据）。清空这份记录后，下次同步会把它们从另一台设备补回来。")}
        </div>
        <div className="sync-actions">
          <button type="button" className="btn sm" disabled={clearingDeleted} onClick={askClearLocalDeleted}>
            {clearingDeleted ? t("处理中…") : t("允许补回本机已删内容")}
          </button>
        </div>
        {clearedDeletedNotice ? <div className="result-box">{clearedDeletedNotice}</div> : null}
      </div>
    </div>
  );
}
