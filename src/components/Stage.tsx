import { useEffect, useState } from "react";
import type { AccountRecord, ManagerSnapshot, ProviderInfo } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  clearStage,
  closeIosChat,
  notifyInlineError,
  openSettings,
  setModal,
  switchToAccount,
  toggleDetailDrawer,
  useStore,
} from "../lib/store";
import { useIosEdgeSwipe } from "../lib/ios";
import {
  findBestAvailableAccount,
  fpAccountRouteLabel,
  isCustomProviderId,
  localizeAccountAlias,
  quotaRemainingLabel,
  quotaRemainingPercent,
  quotaValueNumbers,
  resolveAccountPoolSummary,
  resolveAccountPresence,
  resolveQuotaState,
  splitQuotaValue,
  supportsLightweightMode,
  usesNativeDirectStage,
} from "../lib/quota";
import { shortRoutePillLabel as shortRouteLabel } from "../lib/format";
import { formatAccountLaunchLangLabel } from "../lib/launchLang";
import { DirectChatPane, useFpAccountState } from "./DirectChatPane";
import { GroupChatPane } from "./GroupChatPane";
import { SplitLayout } from "./SplitLayout";
import { DetailDrawer } from "./DetailDrawer";
import { AccountAvatar, EmptyState, IconButton, PresenceDot, Segmented, Spinner } from "./common";
import { Icon } from "./Icons";
import { useActivePoll } from "../lib/activePoll";
import { t, tBackend } from "../i18n";

function quotaPillText(acc: AccountRecord): string {
  const d = acc.quotaDetail;
  if (d) {
    const planRem = quotaRemainingLabel(d.planUsedPercent, d.planLabel, d.planSubtext, {
      fallbackText: splitQuotaValue(d.planValue).main,
    });
    const planPart =
      quotaRemainingPercent(d.planUsedPercent) !== null && quotaValueNumbers(d.planValue)
        ? `${planRem}${quotaValueNumbers(d.planValue)}`
        : planRem;
    const parts = [planPart];
    if (d.extraLabel || d.extraUsedPercent !== null || d.extraValue) {
      parts.push(quotaRemainingLabel(d.extraUsedPercent, d.extraLabel, d.extraSubtext, { extra: true, fallbackText: d.extraValue ?? "" }));
    }
    return parts.filter(Boolean).join(" · ");
  }
  if (acc.quotaText && acc.quotaText !== "协议已连接") return tBackend(acc.quotaText.replace(/^余\s*/, "剩余 "));
  return "";
}

function singleRouteShort(snapshot: ManagerSnapshot, acc: AccountRecord): { label: string; short: string } {
  const label = fpAccountRouteLabel(snapshot, acc);
  const summary = resolveAccountPoolSummary(snapshot, acc);
  return { label, short: shortRouteLabel(label, summary?.pinnedNodeIndex ?? null) };
}

// v35.3：支持协议登录态探测 / 切协议的平台（Cue / Hark / Muse / Dot / Gemini / 小豆）。
function providerSupportsProtocolLogin(providerId: string): boolean {
  return providerId === "cue" || providerId === "hark" || providerId === "muse" || providerId === "dot" || providerId === "gemini" || providerId === "xiaodou" || providerId === "pickle";
}

// v35.3：Windows 桌面端，尚未登录成功的账号（含 Cue / Hark / Dot / Gemini / Muse / 小豆 与全部网页账号）
// 右侧统一展示带 代理 / 时区 / FP # / 换新指纹 / 打开或置顶浏览器窗口 的网页状态卡，
// 不进空舞台，也不直接进纯协议未登录视图（iOS 端不调用此函数，保持纯协议提示卡）。
function shouldShowWebStatusCard(snapshot: ManagerSnapshot, acc: AccountRecord): boolean {
  if (snapshot.platform !== "windows") return false;
  if (isCustomProviderId(acc.providerId, snapshot)) return true;
  if (!providerSupportsProtocolLogin(acc.providerId)) return true;
  const presence = resolveAccountPresence(snapshot, acc);
  return acc.authState !== "authenticated" || presence.state === "offline";
}

// ---------- web (fingerprint browser) stage ----------
// v32.3 路线B：指纹网页账号一律在「独立原生 Moltskin 159 浏览器窗口」里运行（AdsPower / BitBrowser 风格）。
// 右侧舞台不再有被裁剪贴靠的空白洞（.fp-single-hole），改成一张清爽的状态与启动卡：
// 账号 / 平台 / 实时运行状态 / 代理 / FP # / 时区 / 额度 + 主按钮「打开 / 置顶浏览器窗口」+ 休眠 / 换新指纹 / 编辑。
function WebStage({ acc, provider, snapshot }: { acc: AccountRecord; provider?: ProviderInfo; snapshot: ManagerSnapshot }) {
  const fp = useFpAccountState(acc.uuid);
  const platform = snapshot.platform;
  const isWindows = platform === "windows";
  const presence = resolveAccountPresence(snapshot, acc);
  const quotaState = resolveQuotaState(acc);
  const route = singleRouteShort(snapshot, acc);
  const pill = quotaPillText(acc);
  const langLabel = formatAccountLaunchLangLabel(
    acc.launchLang,
    acc.providerId,
    snapshot.settings.providerLaunchLang,
    isCustomProviderId(acc.providerId, snapshot)
  );
  const supportsMode = supportsLightweightMode(acc, platform);
  const running = Boolean(fp.state?.running);
  // v35.5：Cue / Dot / Gemini 只有协议登录、没有可打开的网页窗口——状态卡主按钮改为直接拉起/置顶
  // Moltskin 登录授权窗（startCueBrowserLogin / startDotBrowserLogin / startGeminiBrowserLogin），
  // 不再调用 ensureFpAccountRunning（避免报「该账号只有协议模式，没有可打开的网页窗口」）。
  const isAuthWindowProvider = acc.providerId === "cue" || acc.providerId === "dot" || acc.providerId === "gemini" || acc.providerId === "pickle";
  const [busy, setBusy] = useState<"" | "open" | "sleep" | "rotate">("");
  const [launching, setLaunching] = useState(false);
  // v35.3：「我已登录，同步 Cookie / 切协议」按钮状态 + 内联提示
  const [syncingLogin, setSyncingLogin] = useState(false);
  const [syncHint, setSyncHint] = useState<{ ok: boolean; text: string } | null>(null);
  const canSyncLoginCookies = isWindows && providerSupportsProtocolLogin(acc.providerId) && acc.authState !== "authenticated" && acc.providerId !== "pickle";
  const status: "running" | "launching" | "sleeping" = launching || fp.state === null ? "launching" : running ? "running" : "sleeping";
  const statusText = fp.state === null && !launching ? t("查询中…") : launching ? t("启动中") : running ? t("浏览器窗口运行中") : t("已休眠释放");

  // v32.3：实时状态——查一次内核运行表：
  // 手动点浏览器窗口 × 关闭 → 卡片立即变「已休眠释放」；打开成功 → 变「浏览器窗口运行中」。
  // v36.2 流畅度：原 2 秒无条件轮询改为「仅窗口可见且聚焦时 8 秒一次 + 切回前台/聚焦立即补一次」。
  useActivePoll(() => fp.reload(), 8000, isWindows);

  // 「启动中」最多显示 6 秒，或等运行表确实返回 running。
  useEffect(() => {
    if (!launching) return;
    if (running) {
      setLaunching(false);
      return;
    }
    const timer = window.setTimeout(() => setLaunching(false), 6000);
    return () => window.clearTimeout(timer);
  }, [launching, running]);

  const openOrFocus = async () => {
    if (busy) return;
    setBusy("open");
    setLaunching(true);
    try {
      if (isAuthWindowProvider) {
        // v35.5：Cue / Dot / Gemini / Pickle 直接打开或置顶 Moltskin 登录授权窗（后端登记等待状态 → AuthWaitStage）。
        if (acc.providerId === "cue") {
          acceptSnapshot(await api.startCueBrowserLogin(acc.uuid));
        } else if (acc.providerId === "dot") {
          acceptSnapshot(await api.startDotBrowserLogin(acc.uuid));
        } else if (acc.providerId === "pickle") {
          acceptSnapshot(await api.startPickleBrowserLogin(acc.uuid));
        } else {
          acceptSnapshot(await api.startGeminiBrowserLogin(acc.uuid));
        }
        fp.reload();
        return;
      }
      await api.ensureFpAccountRunning(acc.providerId, acc.uuid, true);
      fp.reload();
    } catch (err) {
      setLaunching(false);
      notifyInlineError(err);
    } finally {
      setBusy("");
    }
  };

  const sleepNow = async () => {
    if (busy) return;
    setBusy("sleep");
    try {
      // 不传 release_single：休眠后仍停在当前账号卡片（显示「已休眠释放」），随时一键重新打开。
      await api.sleepFpAccount(acc.uuid);
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy("");
    }
  };

  const rotateSeed = async () => {
    if (busy) return;
    setBusy("rotate");
    try {
      await api.rotateFpSeed(acc.providerId, acc.uuid);
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy("");
    }
  };

  // v35.3：不重开 / 不重启浏览器窗口，后台同步读取 Moltskin 资料目录 Cookie 并立即探测登录态；
  // 已登录成功 → 自动切入协议界面；未登录 → 内联提示。
  const syncLoginCookies = async () => {
    if (busy || syncingLogin) return;
    setSyncingLogin(true);
    setSyncHint(null);
    try {
      const res = await api.syncLoginCookiesAndProbe(acc.providerId, acc.uuid);
      acceptSnapshot(res.snapshot);
      setSyncHint({ ok: res.loggedIn, text: res.message });
      fp.reload();
    } catch (err) {
      setSyncHint({ ok: false, text: String(err) });
    } finally {
      setSyncingLogin(false);
    }
  };

  const editAccount = () => {
    void setModal({ kind: "account", mode: "rename", providerId: acc.providerId, account: acc });
  };

  const relogin = () => {
    if (acc.providerId === "cue" || acc.providerId === "dot" || acc.providerId === "gemini" || acc.providerId === "hark" || acc.providerId === "xiaodou" || acc.providerId === "pickle") {
      setModal({ kind: "auth", providerId: acc.providerId, uuid: acc.uuid });
      return;
    }
    void api
      .reloadAccount(acc.providerId, acc.uuid)
      .then(acceptSnapshot)
      .catch((err) => notifyInlineError(err));
  };

  return (
    <div className="web-stage">
      <header className="pane-header">
        <div className="pane-head-left">
          <PresenceDot state={presence.state} title={presence.label} />
          <span className="pane-title">{localizeAccountAlias(acc.alias)}</span>
          {/* v35.1：浅灰底短名称胶囊只显示极简短名（Hark / Muse / Cue / 小豆 / Dot / Gemini），不再拼「· 协议」 */}
          <span className="tag" title={provider?.name ?? provider?.shortName ?? acc.providerId}>
            {provider?.shortName ?? acc.providerId}
          </span>
          {supportsMode ? (
            <Segmented
              ariaLabel={t("对话模式切换")}
              value="web"
              onChange={(v) => {
                if (v === "proto") {
                  void api
                    .setAccountLightweightChat(acc.providerId, acc.uuid, true)
                    .then((snap) => acceptSnapshot(snap))
                    .catch((err) => notifyInlineError(err));
                }
              }}
              options={[
                { value: "proto", label: t("协议"), tone: "proto" },
                { value: "web", label: t("网页"), tone: "web" },
              ]}
            />
          ) : null}
          {presence.state === "limited" ? (
            <button
              type="button"
              className="pill-pill critical"
              title={t("当前账号已达限额，点击智能切到有余量的账号")}
              onClick={() => {
                const best = findBestAvailableAccount(snapshot, acc.providerId, acc.uuid);
                if (best) void switchToAccount(best.providerId, best.uuid);
              }}
            >
              {t("已限额 · 智能切号")}
            </button>
          ) : pill ? (
            <span className={`pill-pill pane-quota ${quotaState.status}`} title={pill}>
              {pill}
            </span>
          ) : null}
          {route.label ? (
            <span className="pill-pill route" title={route.label}>
              {route.short}
            </span>
          ) : null}
          {isWindows ? (
            <span className={`pill-pill fp ${fp.state?.customSeed ? "custom" : ""}`} title={t("当前指纹种子号")}>
              FP #{fp.state ? fp.state.seed : "…"}
            </span>
          ) : null}
        </div>
        <div className="pane-head-actions">
          {presence.state === "offline" ? (
            <button type="button" className="hdr-btn primary" onClick={relogin}>
              {t("重新登录")}
            </button>
          ) : null}
          <IconButton
            name="refresh"
            className="hdr-sec1"
            title={t("重新加载网页窗口")}
            onClick={() => void api.reloadAccount(acc.providerId, acc.uuid).then(acceptSnapshot).catch(notifyInlineError)}
          />
          <IconButton name="more" className="hdr-sec2" title={t("展开详情面板")} onClick={() => toggleDetailDrawer()} />
          {/* v33.0：单屏顶栏 × —— 只清空右侧舞台，不关闭/不休眠任何后台账号与浏览器窗口 */}
          <IconButton name="close" title={t("关闭右侧屏幕")} onClick={() => clearStage()} />
        </div>
      </header>
      <div className="web-stage-body">
        <div className="web-stage-card">
          <div className="wsc-head">
            <AccountAvatar acc={acc} provider={provider} size={56} presence={presence.state} />
            <div className="wsc-id">
              <div className="wsc-name">{localizeAccountAlias(acc.alias)}</div>
              <div className="wsc-sub">
                <span className="tag">{provider?.shortName ?? acc.providerId}</span>
                <span className={`wsc-status ${status}`}>
                  <i className="wsc-dot" />
                  {statusText}
                </span>
              </div>
            </div>
          </div>

          <div className="wsc-meta">
            <div className="wsc-meta-item">
              <span>{t("代理")}</span>
              <strong title={route.label}>{route.label || t("跟随代理池")}</strong>
            </div>
            <div className="wsc-meta-item">
              <span>{t("指纹")}</span>
              <strong className="wsc-fp">
                <span>
                  FP #{fp.state ? fp.state.seed : "…"}
                  {fp.state?.customSeed ? ` · ${t("自定义")}` : ""}
                </span>
                {fp.state ? (
                  <button
                    type="button"
                    className="wsc-mini-btn"
                    title={t("复制 FP # 种子号")}
                    onClick={() => {
                      void navigator.clipboard?.writeText(String(fp.state!.seed)).catch(() => {});
                    }}
                  >
                    <Icon name="copy" size={12} />
                  </button>
                ) : null}
              </strong>
            </div>
            <div className="wsc-meta-item">
              <span>{t("时区")}</span>
              <strong>{acc.timezone?.trim() || t("跟随系统 / 代理")}</strong>
            </div>
            <div className="wsc-meta-item">
              <span>{t("语言")}</span>
              <strong>{langLabel}</strong>
            </div>
            {pill ? (
              <div className="wsc-meta-item">
                <span>{t("额度")}</span>
                <strong title={pill}>{pill}</strong>
              </div>
            ) : null}
          </div>

          <div className="wsc-actions">
            {acc.providerId === "pickle" ? (
              /* v38（需求 8）：Pickle 状态卡两个并排主按钮 ——「短信登录」「谷歌授权登录」（弹窗里不再重复谷歌等待入口）。 */
              <div className="wsc-pickle-primary">
                <button
                  type="button"
                  className="btn primary wsc-open"
                  disabled={busy !== ""}
                  onClick={() => setModal({ kind: "auth", providerId: acc.providerId, uuid: acc.uuid })}
                >
                  <Icon name="chat" size={15} />
                  {t("短信登录")}
                </button>
                <button
                  type="button"
                  className="btn primary wsc-open"
                  disabled={busy !== ""}
                  onClick={() => void openOrFocus()}
                >
                  {status === "launching" ? <Spinner size={13} /> : <Icon name="globe" size={15} />}
                  {t("谷歌授权登录")}
                </button>
              </div>
            ) : (
              <button type="button" className="btn primary wsc-open" disabled={busy !== ""} onClick={() => void openOrFocus()}>
                {status === "launching" ? <Spinner size={13} /> : <Icon name="globe" size={15} />}
                {isAuthWindowProvider ? t("打开登录授权窗口") : t("打开 / 置顶浏览器窗口")}
              </button>
            )}
            <div className="wsc-sub-actions">
              {canSyncLoginCookies ? (
                <button
                  type="button"
                  className="btn sync-login-btn"
                  disabled={busy !== "" || syncingLogin}
                  onClick={() => void syncLoginCookies()}
                >
                  {syncingLogin ? <Spinner size={12} /> : null}
                  {syncingLogin ? t("同步中…") : t("我已登录，同步 Cookie / 切协议")}
                </button>
              ) : null}
              {!isAuthWindowProvider ? (
                <button type="button" className="btn" disabled={busy !== "" || !running} onClick={() => void sleepNow()}>
                  {t("休眠释放内存")}
                </button>
              ) : null}
              <button type="button" className="btn" disabled={busy !== ""} onClick={() => void rotateSeed()}>
                {t("换新指纹")}
              </button>
              <button type="button" className="btn" onClick={editAccount}>
                {t("编辑账号 / 代理")}
              </button>
              {supportsMode ? (
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    void api
                      .setAccountLightweightChat(acc.providerId, acc.uuid, true)
                      .then((snap) => acceptSnapshot(snap))
                      .catch((err) => notifyInlineError(err));
                  }}
                >
                  {t("切到协议模式")}
                </button>
              ) : null}
            </div>
          </div>

          {acc.providerId === "pickle" && acc.pickleWaitState ? (
            <PickleWaitCard acc={acc} />
          ) : null}

          {syncHint ? (
            <div className={`wsc-sync-hint ${syncHint.ok ? "ok" : "err"}`} role="status">
              {tBackend(syncHint.text)}
            </div>
          ) : null}

          <div className="wsc-note">
            {acc.providerId === "pickle"
              ? t("Pickle 纯协议平台：无网页聊天；已登录后自动进入协议聊天窗。未登录时可点「短信登录」（含邀请码）或「谷歌授权登录」（独立指纹浏览器授权）。")
              : t("独立原生浏览器窗口（Moltskin 159）：同一资料目录、FP # 种子、代理、时区完全隔离；分屏请用 Win11 自带贴靠（鼠标悬停窗口右上角 □ 或 Win + ← / →）。")}
          </div>
        </div>
      </div>
    </div>
  );
}

// v36：Pickle 等待队列卡片（WebStage 内嵌）：邀请链接/邀请码验证 + 打开指纹浏览器（或📱手机环境）+ 立即检测。
function PickleWaitCard({ acc }: { acc: AccountRecord }) {
  const [invite, setInvite] = useState(acc.pickleInvite ?? "");
  const [busy, setBusy] = useState(false);
  const [hint, setHint] = useState<{ ok: boolean; text: string } | null>(null);
  const run = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await fn();
    } catch (err) {
      setHint({ ok: false, text: String(err) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="pickle-wait-card">
      <div className="pickle-wait-title">
        {t("等待邀请激活（{0}）", acc.pickleWaitState ?? "waitlist")}
      </div>
      <div className="pickle-small">
        {t("登录会话已保存在本机（不用重新收验证码）；系统每 6–8 秒自动复查，激活后自动进入 Pickle 协议聊天。")}
      </div>
      <div className="auth-row">
        <input
          className="input"
          placeholder={t("粘贴邀请链接或邀请码")}
          value={invite}
          disabled={busy}
          onChange={(e) => setInvite(e.target.value)}
        />
        <button
          type="button"
          className="btn sm"
          disabled={busy || !invite.trim()}
          onClick={() =>
            void run(async () => {
              const res = await api.verifyPickleInvite(acc.uuid, invite.trim());
              setHint({ ok: res.ok, text: res.message });
            })
          }
        >
          {t("验证有效性")}
        </button>
      </div>
      <div className="wsc-sub-actions">
        <button
          type="button"
          className="btn sm"
          disabled={busy}
          onClick={() =>
            void run(async () => {
              acceptSnapshot(await api.openPickleInviteWindow(acc.uuid, invite.trim() || null, false));
              setHint({ ok: true, text: t("已在指纹浏览器打开邀请链接：用对应手机号登录并接受邀请。") });
            })
          }
        >
          {t("指纹浏览器打开邀请链接")}
        </button>
        <button
          type="button"
          className="btn sm"
          disabled={busy}
          onClick={() =>
            void run(async () => {
              acceptSnapshot(await api.openPickleInviteWindow(acc.uuid, invite.trim() || null, true));
              setHint({ ok: true, text: t("已用「📱 手机环境」临时打开邀请链接（不改平台设置）。") });
            })
          }
        >
          {t("📱 手机环境打开")}
        </button>
        <button
          type="button"
          className="btn sm primary"
          disabled={busy}
          onClick={() =>
            void run(async () => {
              const snap = await api.refreshPickleAccountStatus(acc.uuid);
              acceptSnapshot(snap);
              const updated = snap.accounts.find((a) => a.providerId === "pickle" && a.uuid === acc.uuid);
              if (updated?.authState === "authenticated" && !updated.pickleWaitState) {
                setHint({ ok: true, text: t("邀请已接受，账号已激活并进入 Pickle 协议聊天") });
              } else {
                setHint({ ok: true, text: t("仍在等待激活，系统会继续自动复查。") });
              }
            })
          }
        >
          {t("我已接受邀请，立即检测")}
        </button>
      </div>
      <div className="pickle-small pickle-warn">
        {t("如无效或仍处于等待队列，请在手机端用对应手机号打开邀请链接接受邀请后，再点刷新/重试")}
      </div>
      {hint ? <div className={`wsc-sync-hint ${hint.ok ? "ok" : "err"}`}>{tBackend(hint.text)}</div> : null}
    </div>
  );
}

// ---------- auth-wait stage (standalone native fingerprint browser waiting for login) ----------
function AuthWaitStage({ acc, provider, snapshot, kind }: { acc: AccountRecord; provider?: ProviderInfo; snapshot: ManagerSnapshot; kind: "cue" | "hark" | "dot" | "gemini" | "pickle" }) {
  const fp = useFpAccountState(acc.uuid, true);
  const route = singleRouteShort(snapshot, acc);
  const [busy, setBusy] = useState(false);
  const [syncingLogin, setSyncingLogin] = useState(false);
  const [syncHint, setSyncHint] = useState<{ ok: boolean; text: string } | null>(null);
  // v38（需求 9）：等待授权登录页直接内嵌回调 URL / Token 粘贴框，不用先点「取消等待」。
  const [callbackDraft, setCallbackDraft] = useState("");
  const isWindows = snapshot.platform === "windows";
  const running = Boolean(fp.state?.running);

  // v36.2 流畅度：等待授权窗口状态同样改为仅活跃时 8 秒轮询 + 切回前台立即补一次。
  useActivePoll(() => fp.reload(), 8000, isWindows);

  // v35.3：「我已登录，同步 Cookie / 切协议」——不重开 / 不重启浏览器窗口，
  // 后台只读同步 Moltskin 资料目录里的最新 Cookie 并立即探测登录态。
  const syncLoginCookies = async () => {
    if (busy || syncingLogin) return;
    setSyncingLogin(true);
    setSyncHint(null);
    try {
      const res = await api.syncLoginCookiesAndProbe(acc.providerId, acc.uuid);
      acceptSnapshot(res.snapshot);
      setSyncHint({ ok: res.loggedIn, text: res.message });
      fp.reload();
    } catch (err) {
      setSyncHint({ ok: false, text: String(err) });
    } finally {
      setSyncingLogin(false);
    }
  };

  const cancelWaiting = async () => {
    try {
      if (kind === "cue") acceptSnapshot(await api.cancelCueBrowserWaiting(acc.uuid));
      else if (kind === "hark") acceptSnapshot(await api.cancelHarkBrowserWaiting(acc.uuid));
      else if (kind === "dot") acceptSnapshot(await api.cancelDotBrowserLogin(acc.uuid));
      else if (kind === "pickle") acceptSnapshot(await api.cancelPickleBrowserWaiting(acc.uuid));
      else acceptSnapshot(await api.cancelGeminiBrowserLogin(acc.uuid));
    } catch (err) {
      notifyInlineError(err);
    }
  };
  const reopen = async () => {
    if (busy) return;
    setBusy(true);
    try {
      if (kind === "cue") acceptSnapshot(await api.startCueBrowserLogin(acc.uuid));
      else if (kind === "hark") acceptSnapshot(await api.reopenHarkBrowserLogin(acc.uuid));
      else if (kind === "dot") acceptSnapshot(await api.startDotBrowserLogin(acc.uuid));
      else if (kind === "pickle") acceptSnapshot(await api.startPickleBrowserLogin(acc.uuid));
      else acceptSnapshot(await api.startGeminiBrowserLogin(acc.uuid));
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };
  const refreshPickle = async () => {
    if (busy || syncingLogin) return;
    setSyncingLogin(true);
    setSyncHint(null);
    try {
      const snap = await api.refreshPickleAccountStatus(acc.uuid);
      acceptSnapshot(snap);
      const updated = snap.accounts.find((a) => a.providerId === "pickle" && a.uuid === acc.uuid);
      if (updated?.pickleWaitState) {
        setSyncHint({ ok: true, text: t("仍在等待队列（{0}）：请先接受邀请，系统会自动复查。", updated.pickleWaitState) });
      } else if (updated?.authState === "authenticated") {
        setSyncHint({ ok: true, text: t("Pickle 已登录，进入协议聊天") });
      }
      fp.reload();
    } catch (err) {
      setSyncHint({ ok: false, text: String(err) });
    } finally {
      setSyncingLogin(false);
    }
  };
  const rotateSeed = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.rotateFpSeed(acc.providerId, acc.uuid, true);
      fp.reload();
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };
  // v38（需求 9）：在等待授权页直接提交粘贴的回调 URL / Token（无需先取消等待）。
  const submitPickleCallback = async () => {
    if (busy || !callbackDraft.trim()) return;
    setBusy(true);
    setSyncHint(null);
    try {
      const snap = await api.importPickleCallbackOrToken(acc.uuid, callbackDraft.trim());
      acceptSnapshot(snap);
      setCallbackDraft("");
      const updated = snap.accounts.find((a) => a.providerId === "pickle" && a.uuid === acc.uuid);
      if (updated?.pickleWaitState) {
        setSyncHint({ ok: true, text: t("谷歌授权成功，但账号处于等待队列：请完成邀请激活（可点「短信登录」填邀请码）。") });
      } else if (updated?.authState === "authenticated") {
        setSyncHint({ ok: true, text: t("Pickle 已登录，进入协议聊天") });
      }
    } catch (err) {
      setSyncHint({ ok: false, text: String(err) });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="web-stage auth-stage">
      <header className="pane-header">
        <div className="pane-head-left">
          <Spinner size={13} />
          <span className="pane-title">{localizeAccountAlias(acc.alias)}</span>
          <span className="tag" title={provider?.name ?? provider?.shortName ?? acc.providerId}>
            {provider?.shortName ?? acc.providerId}
          </span>
          <span className="pill-pill warn">{t("等待授权登录")}</span>
          {route.label ? (
            <span className="pill-pill route" title={route.label}>
              {route.short}
            </span>
          ) : null}
          {isWindows ? (
            <span className={`pill-pill fp ${fp.state?.customSeed ? "custom" : ""}`} title={t("当前指纹种子号")}>
              FP #{fp.state ? fp.state.seed : "…"}
            </span>
          ) : null}
        </div>
        <div className="pane-head-actions">
          <button type="button" className="hdr-btn hdr-sec2" onClick={() => void cancelWaiting()}>
            {t("取消等待")}
          </button>
          <IconButton name="close" title={t("关闭右侧屏幕")} onClick={() => clearStage()} />
        </div>
      </header>
      <div className="auth-stage-body">
        <div className="web-stage-card auth-card">
          <div className="wsc-head">
            <AccountAvatar acc={acc} provider={provider} size={56} />
            <div className="wsc-id">
              <div className="wsc-name">{localizeAccountAlias(acc.alias)}</div>
              <div className="wsc-sub">
                <span className="tag" title={provider?.name ?? provider?.shortName ?? acc.providerId}>
                  {provider?.shortName ?? acc.providerId}
                </span>
                <span className={`wsc-status ${running ? "running" : "sleeping"}`}>
                  <i className="wsc-dot" />
                  {running ? t("授权窗口运行中") : t("等待授权窗口")}
                </span>
              </div>
            </div>
          </div>
          <div className="wsc-meta">
            <div className="wsc-meta-item">
              <span>{t("代理")}</span>
              <strong title={route.label}>{route.label || t("跟随代理池")}</strong>
            </div>
            <div className="wsc-meta-item">
              <span>{t("指纹")}</span>
              <strong>
                FP #{fp.state ? fp.state.seed : "…"}
                {fp.state?.customSeed ? ` · ${t("自定义")}` : ""}
              </strong>
            </div>
            <div className="wsc-meta-item">
              <span>{t("时区")}</span>
              <strong>{acc.timezone?.trim() || t("跟随系统 / 代理")}</strong>
            </div>
          </div>
          <div className="wsc-hint">
            {kind === "pickle"
              ? t("已在独立的指纹浏览器窗口中打开 Pickle Google 授权页；默认不抢注系统协议，若没有自动捕获，直接把回调 URL / Token 粘贴到下面的输入框提交即可（不用先点「取消等待」）。")
              : t("已在独立的指纹浏览器窗口中打开 {0} 授权页，完成登录后会自动回传凭据；窗口被关闭可点下方按钮重新打开。", provider?.shortName ?? acc.providerId)}
          </div>
          <div className="wsc-actions">
            <button type="button" className="btn primary wsc-open" disabled={busy} onClick={() => void reopen()}>
              <Icon name="globe" size={15} />
              {running ? t("重新打开授权窗口") : t("打开授权窗口")}
            </button>
            <div className="wsc-sub-actions">
              {kind === "pickle" ? (
                <button
                  type="button"
                  className="btn sync-login-btn"
                  disabled={busy || syncingLogin}
                  onClick={() => void refreshPickle()}
                >
                  {syncingLogin ? <Spinner size={12} /> : null}
                  {syncingLogin ? t("检测中…") : t("重新检测 / 登录")}
                </button>
              ) : (
                <button
                  type="button"
                  className="btn sync-login-btn"
                  disabled={busy || syncingLogin}
                  onClick={() => void syncLoginCookies()}
                >
                  {syncingLogin ? <Spinner size={12} /> : null}
                  {syncingLogin ? t("同步中…") : t("我已登录，同步 Cookie / 切协议")}
                </button>
              )}
              {isWindows ? (
                <button type="button" className="btn" disabled={busy} onClick={() => void rotateSeed()}>
                  {t("换新指纹")}
                </button>
              ) : null}
              <button type="button" className="btn" onClick={() => void cancelWaiting()}>
                {t("取消等待")}
              </button>
            </div>
          </div>
          {syncHint ? (
            <div className={`wsc-sync-hint ${syncHint.ok ? "ok" : "err"}`} role="status">
              {tBackend(syncHint.text)}
            </div>
          ) : null}
          {kind === "pickle" ? (
            <div className="auth-form pickle-wait-callback">
              <div className="auth-label">{t("粘贴回调 URL / Token（自动没捕到时直接粘在这里）")}</div>
              <textarea
                className="textarea"
                rows={3}
                placeholder="com.pickle.client.auth://google?token=… 或裸 token"
                value={callbackDraft}
                disabled={busy}
                onChange={(e) => setCallbackDraft(e.target.value)}
              />
              <button
                type="button"
                className="btn primary"
                disabled={busy || !callbackDraft.trim()}
                onClick={() => void submitPickleCallback()}
              >
                {t("验证并写入")}
              </button>
            </div>
          ) : null}
          <div className="wsc-note">
            {t("授权窗口同样是独立原生浏览器窗口（同一 FP # 种子 / 代理 / 时区），不再贴靠裁剪进右侧舞台。")}
          </div>
        </div>
      </div>
    </div>
  );
}

function waitingKindFor(snapshot: ManagerSnapshot, acc: AccountRecord): "cue" | "hark" | "dot" | "gemini" | "pickle" | null {
  if (snapshot.platform !== "windows") return null;
  if (acc.providerId === "cue" && snapshot.cueBrowserWaitingUuid === acc.uuid) return "cue";
  if (acc.providerId === "hark" && snapshot.harkBrowserWaitingUuid === acc.uuid) return "hark";
  if (acc.providerId === "dot" && snapshot.dotBrowserWaitingUuid === acc.uuid) return "dot";
  if (acc.providerId === "gemini" && snapshot.geminiBrowserWaitingUuid === acc.uuid) return "gemini";
  if (acc.providerId === "pickle" && snapshot.pickleBrowserWaitingUuid === acc.uuid) return "pickle";
  return null;
}

// ---------- v35: iOS 纯协议提示卡（绝不渲染网页舞台 / 网页弹窗） ----------
// v37：新增「‹ 返回」顶栏（居中账号名 + 「协议 · xxx ms」）、「切换为协议聊天」与「重新检测登录态」，避免卡死在拦截页。
function IosProtocolOnlyStage({ acc, provider, snapshot }: { acc: AccountRecord; provider?: ProviderInfo; snapshot: ManagerSnapshot }) {
  const presence = resolveAccountPresence(snapshot, acc);
  const isPickle = acc.providerId === "pickle";
  const proxyLatency = useStore((s) => s.proxyLatency[`${acc.providerId}:${acc.uuid}`]);
  const [busy, setBusy] = useState<"" | "switch" | "recheck">("");
  const [hint, setHint] = useState("");
  useIosEdgeSwipe(() => closeIosChat(), true);
  const isProtocolCapable = acc.providerId === "hark" || acc.providerId === "muse" || acc.providerId === "xiaodou";
  const subtitle = `${t("协议")}${
    proxyLatency && proxyLatency.status === "ok" && typeof proxyLatency.latencyMs === "number"
      ? ` · ${Math.max(0, Math.round(proxyLatency.latencyMs))} ms`
      : ""
  }`;

  // v37：「切换为协议聊天」——标记 lightweightChat 后立即进入原生协议聊天页（不再卡在「待检测」拦截页）。
  const switchToProtocol = async () => {
    if (busy) return;
    setBusy("switch");
    setHint("");
    try {
      acceptSnapshot(await api.setAccountLightweightChat(acc.providerId, acc.uuid, true));
    } catch (err) {
      setHint(String(err));
    } finally {
      setBusy("");
    }
  };

  // v37：一键重新检测登录态（Muse / Hark → 后台重测协议登录态；Pickle → refresh 状态；Cue → refresh；其他 → 刷新快照）。
  const recheckLogin = async () => {
    if (busy) return;
    setBusy("recheck");
    setHint("");
    try {
      if (acc.providerId === "pickle") acceptSnapshot(await api.refreshPickleAccountStatus(acc.uuid));
      else if (acc.providerId === "cue") acceptSnapshot(await api.refreshCueAccountStatus(acc.uuid));
      else if (
        acc.providerId === "hark" ||
        acc.providerId === "muse" ||
        acc.providerId === "xiaodou" ||
        acc.providerId === "dot" ||
        acc.providerId === "gemini"
      ) {
        acceptSnapshot(await api.reloadAccount(acc.providerId, acc.uuid));
      } else {
        acceptSnapshot(await api.getManagerState());
      }
      setHint(t("已重新检测登录态"));
    } catch (err) {
      setHint(String(err));
    } finally {
      setBusy("");
    }
  };

  return (
    <div className="ios-proto-page">
      <header className="pane-header ios-chat-header">
        <button type="button" className="ios-chat-back" onClick={() => closeIosChat()} aria-label={t("返回")}>
          <Icon name="chevron-left" size={22} strokeWidth={2.4} />
          <span>{t("返回")}</span>
        </button>
        <div className="ios-chat-title">
          <div className="ios-chat-name">{localizeAccountAlias(acc.alias)}</div>
          <div className="ios-chat-sub">{subtitle}</div>
        </div>
        <div className="ios-chat-spacer" />
      </header>
      <div className="ios-proto-stage">
        <div className="ios-proto-card">
          <div className="ios-proto-icon">
            <Icon name="proto-chat" size={30} />
          </div>
          <div className="ios-proto-title">
            {isPickle ? t("Pickle 请在电脑端登录后同步") : t("iOS 版仅支持纯协议模式")}
          </div>
          <div className="ios-proto-desc">
            {isPickle
              ? t("手机端不支持 Pickle 登录（短信与谷歌授权均不提供）。请在电脑端 Alan 登录 Pickle，保持电脑端在线自动续票，iPhone 端用同步过来的 5 分钟短票直接发消息；短票过期时仍可查看全部历史记录。")
              : t("请在电脑端指纹浏览器登录后同步账号（谷歌云盘 / Cloudflare 实时同步均可）；iPhone 端不再打开网页聊天与网页弹窗。")}
          </div>
          <div className="ios-proto-acc">
            <AccountAvatar acc={acc} provider={provider} size={36} presence={presence.state} />
            <div className="ios-proto-acc-meta">
              <div className="ios-proto-acc-name">{localizeAccountAlias(acc.alias)}</div>
              <div className="ios-proto-acc-sub">
                {provider?.shortName ?? acc.providerId}
                {acc.pickleWaitState ? ` · ${t("等待队列（{0}）", acc.pickleWaitState)}` : ""}
                {presence.state === "offline" ? ` · ${t("需在电脑端重新登录后同步")}` : ` · ${presence.label}`}
              </div>
            </div>
          </div>
          <div className="ios-proto-actions">
            {isProtocolCapable ? (
              <button type="button" className="btn primary" disabled={Boolean(busy)} onClick={() => void switchToProtocol()}>
                {busy === "switch" ? t("切换中…") : t("切换为协议聊天")}
              </button>
            ) : (
              <button type="button" className="btn primary" onClick={() => openSettings("sync")}>
                {t("打开同步设置")}
              </button>
            )}
            <button type="button" className="btn" disabled={Boolean(busy)} onClick={() => void recheckLogin()}>
              {busy === "recheck" ? t("检测中…") : t("重新检测登录态")}
            </button>
            {!isPickle ? (
              <button
                type="button"
                className="btn"
                onClick={() => {
                  void setModal({ kind: "auth", providerId: acc.providerId, uuid: acc.uuid });
                }}
              >
                {t("协议登录方式")}
              </button>
            ) : (
              <button type="button" className="btn" onClick={() => openSettings("sync")}>
                {t("打开同步设置")}
              </button>
            )}
          </div>
          {hint ? <div className="ios-proto-hint">{tBackend(hint)}</div> : null}
        </div>
      </div>
    </div>
  );
}

// ---------- main stage ----------
// v39.7.1：舞台快照轻量签名——只包含 Stage 自身与当前聊天窗真正读取的字段：
// 平台 / 设置 / 平台列表 / 账号 / 代理池 / 账号错误 / 等待中的授权账号 / 当前群聊完整记录 /
// 当前账号（含切号目标）的直聊记录与输入状态；后台其它会话的流式吐字与无关消息体变化不改变签名，Stage 不重绘。
function computeStageSnapshotSignature(snap: ManagerSnapshot): string {
  const gid = snap.activeGroupId;
  const activeGroup = gid ? snap.groupChats.find((g) => g.id === gid) ?? null : null;
  const focusKeys = new Set<string>();
  for (const k of [snap.activeAccount, snap.switchingAccount]) {
    if (k) focusKeys.add(`${k.providerId}:${k.uuid}`);
  }
  const cueChats = (snap.cueDirectChats ?? []).map((c) => {
    const key = `${c.providerId ?? "cue"}:${c.accountUuid}`;
    if (focusKeys.has(key)) return c;
    return [
      c.providerId ?? "cue",
      c.accountUuid,
      c.activeTopicId ?? "",
      c.activeTopicTitle ?? "",
      c.messages?.length ?? 0,
      c.archivedTopics?.length ?? 0,
    ];
  });
  return JSON.stringify([
    snap.platform,
    snap.activeAccount,
    snap.switchingAccount,
    gid ?? "",
    activeGroup,
    cueChats,
    snap.historyStarts ?? null,
    snap.cueStreamTyping ?? null,
    snap.settings,
    snap.providers,
    snap.accounts,
    snap.proxyPools ?? [],
    snap.accountErrors ?? [],
    snap.customProviders ?? [],
    snap.cueBrowserWaitingUuid ?? "",
    snap.harkBrowserWaitingUuid ?? "",
    snap.dotBrowserWaitingUuid ?? "",
    snap.dotOauthAuthorizeUrl ?? "",
    snap.geminiBrowserWaitingUuid ?? "",
    snap.pickleBrowserWaitingUuid ?? "",
  ]);
}

const stageSnapshotSigCache = new WeakMap<ManagerSnapshot, string>();

function stageSnapshotSignature(snap: ManagerSnapshot | null): string {
  if (!snap) return "null";
  const hit = stageSnapshotSigCache.get(snap);
  if (hit !== undefined) return hit;
  const next = computeStageSnapshotSignature(snap);
  stageSnapshotSigCache.set(snap, next);
  return next;
}

export function Stage() {
  const snapshot = useStore(
    (s) => s.snapshot,
    (a, b) => a === b || stageSnapshotSignature(a) === stageSnapshotSignature(b)
  );
  const splitMode = useStore((s) => s.splitMode);
  const detailDrawerOpen = useStore((s) => s.detailDrawerOpen);
  const stageCleared = useStore((s) => s.stageCleared);
  const stageFocus = useStore((s) => s.stageFocus);

  if (!snapshot) return <main className="stage" />;

  // v33.0：单屏顶栏 × 清空右侧舞台 —— 只显示 Alan 图标 + 名称，不动任何后台账号与浏览器窗口。
  if (stageCleared) {
    return (
      <main className="stage">
        <div className="stage-empty helm-rest">
          <div className="helm-rest-inner">
            <img src="/logos/app-logo.png" alt="" className="helm-rest-logo" loading="lazy" decoding="async" draggable={false} />
            <div className="helm-rest-name">Alan</div>
          </div>
        </div>
      </main>
    );
  }

  const activeGroup = snapshot.activeGroupId ? snapshot.groupChats.find((g) => g.id === snapshot.activeGroupId) : undefined;
  const isWindows = snapshot.platform === "windows";
  // v35：iOS 端彻底纯协议（不显示任何网页舞台 / 网页弹窗入口）。
  const isIos = snapshot.platform === "ios";

  if (isWindows && splitMode > 1 && !snapshot.activeGroupId) {
    return (
      <main className="stage">
        <SplitLayout />
      </main>
    );
  }

  // v35.3：点选瞬时就有舞台目标（stageFocus → switchingAccount → activeAccount），
  // 后端快照尚未确认或切换在途时也立即展示该账号的状态卡，绝不停在空舞台。
  const focusKey = snapshot.activeGroupId
    ? snapshot.activeAccount
    : stageFocus ?? snapshot.activeAccount ?? snapshot.switchingAccount;
  const acc = focusKey
    ? snapshot.accounts.find((a) => a.providerId === focusKey.providerId && a.uuid === focusKey.uuid)
    : undefined;
  const provider = acc ? snapshot.providers.find((p) => p.id === acc.providerId) : undefined;

  let content: React.ReactNode;
  if (activeGroup) {
    content = <GroupChatPane group={activeGroup} snapshot={snapshot} />;
  } else if (acc) {
    const waitKind = waitingKindFor(snapshot, acc);
    if (isIos) {
      if (acc.providerId === "pickle") {
        content =
          acc.authState === "authenticated" ? (
            <DirectChatPane acc={acc} provider={provider} snapshot={snapshot} />
          ) : (
            <IosProtocolOnlyStage acc={acc} provider={provider} snapshot={snapshot} />
          );
      } else if (usesNativeDirectStage(acc, snapshot.platform)) {
        // v37：Muse / Hark 在 iOS 永远按协议展示（绿色「协议」徽标）；
        // 未登录 / 待检测时仍先显示拦截卡，除非用户点了「切换为协议聊天」（lightweightChat=true）。
        const needsBlockingCard =
          (acc.providerId === "hark" || acc.providerId === "muse") &&
          acc.authState !== "authenticated" &&
          !acc.lightweightChat;
        content = needsBlockingCard ? (
          <IosProtocolOnlyStage acc={acc} provider={provider} snapshot={snapshot} />
        ) : (
          <DirectChatPane acc={acc} provider={provider} snapshot={snapshot} />
        );
      } else {
        content = <IosProtocolOnlyStage acc={acc} provider={provider} snapshot={snapshot} />;
      }
    } else if (waitKind) {
      content = <AuthWaitStage acc={acc} provider={provider} snapshot={snapshot} kind={waitKind} />;
    } else if (shouldShowWebStatusCard(snapshot, acc)) {
      // v35.3：尚未登录成功的账号（Windows）一律展示网页状态卡（代理 / 时区 / FP # / 换新指纹 / 打开窗口）。
      content = <WebStage acc={acc} provider={provider} snapshot={snapshot} />;
    } else if (usesNativeDirectStage(acc, snapshot.platform)) {
      content = <DirectChatPane acc={acc} provider={provider} snapshot={snapshot} />;
    } else {
      content = <WebStage acc={acc} provider={provider} snapshot={snapshot} />;
    }
  } else {
    content = (
      <div className="stage-empty">
        <EmptyState
          title={t("选择左侧账号开始对话")}
          desc={
            isIos
              ? t("iOS 版仅支持纯协议模式：请在电脑端登录账号后，用同步（谷歌云盘 / Cloudflare 实时同步）把账号带到 iPhone。")
              : t("支持 Muse / Hark / Cue / Dot / Gemini / Pickle / 小豆 等协议与指纹网页多开。")
          }
        >
          {isIos ? (
            <button type="button" className="btn primary" onClick={() => openSettings("sync")}>
              {t("同步电脑端账号")}
            </button>
          ) : (
            <button
              type="button"
              className="btn primary"
              onClick={() => {
                const first = snapshot.providers.find((p) => p.enabled);
                if (first) void setModal({ kind: "account", mode: "add", providerId: first.id });
              }}
            >
              {t("新增账号")}
            </button>
          )}
          <button type="button" className="btn" onClick={() => void setModal({ kind: "group" })}>
            {t("发起群聊")}
          </button>
        </EmptyState>
      </div>
    );
  }

  return (
    <main className="stage">
      <div className="stage-inner">
        <div className="stage-primary">{content}</div>
        {detailDrawerOpen ? <DetailDrawer snapshot={snapshot} account={acc} group={activeGroup} /> : null}
      </div>
    </main>
  );
}


