import { useEffect, useMemo, useRef, useState } from "react";
import type { AccountRecord, ProxyTestResult } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, closeModal, confirmAction, useStore } from "../lib/store";
import { forceResyncCurrentFp } from "../lib/fp";
import { Modal, Segmented } from "./common";
import { Icon } from "./Icons";
import { LaunchLangField } from "./LaunchLangField";
import { PickleSettingsPanel } from "./PickleLogin";
import { effectiveProviderLaunchLang } from "../lib/launchLang";
import { t, tBackend } from "../i18n";

type ProxyMode = "direct" | "manual" | "pool";
type TimezoneMode = "proxy" | "system" | "manual";

const SYSTEM_TIMEZONE: string = (() => {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "";
  } catch {
    return "";
  }
})();

const TIMEZONE_PRESETS = ["Asia/Shanghai", "Asia/Tokyo", "America/New_York", "America/Los_Angeles", "Europe/London", "UTC"];

function isFollowProxyLiteral(raw: string): boolean {
  const s = raw.trim().toLowerCase();
  return s === "跟随代理" || s === "follow proxy" || s === "follow-proxy" || s === "proxy";
}

/** v32.1: treat literal 跟随代理 / follow proxy as empty (auto-follow proxy) before calling IPC. */
function sanitizeTimezone(raw: string | undefined | null): string {
  const v = (raw ?? "").trim();
  if (!v || isFollowProxyLiteral(v)) return "";
  return v;
}

function detectTimezoneMode(stored: string | undefined | null): TimezoneMode {
  const v = (stored ?? "").trim();
  if (!v || isFollowProxyLiteral(v)) return "proxy";
  if (SYSTEM_TIMEZONE && v.toLowerCase() === SYSTEM_TIMEZONE.toLowerCase()) return "system";
  return "manual";
}

export function AccountModal({ mode, providerId, account }: { mode: "add" | "rename"; providerId: string; account?: AccountRecord }) {
  const snapshot = useStore((s) => s.snapshot);
  const modal = useStore((s) => s.modal);
  const provider = snapshot?.providers.find((p) => p.id === providerId);
  const pools = snapshot?.proxyPools ?? [];
  const creating = mode === "add";
  const [alias, setAlias] = useState(account ? account.alias : "");
  const [proxyMode, setProxyMode] = useState<ProxyMode>(account?.proxyPoolId ? "pool" : account?.proxyUrl ? "manual" : "direct");
  const [proxyUrl, setProxyUrl] = useState(account?.proxyUrl ?? "");
  const [poolId, setPoolId] = useState(account?.proxyPoolId ?? "");
  const [poolNodeId, setPoolNodeId] = useState(account?.proxyPoolNodeId ?? "");
  const [timezoneMode, setTimezoneMode] = useState<TimezoneMode>(() => detectTimezoneMode(account?.timezone));
  const [timezone, setTimezone] = useState(() => {
    const mode = detectTimezoneMode(account?.timezone);
    return mode === "manual" ? sanitizeTimezone(account?.timezone) : "";
  });
  // v35.5：统一五档「语言」控件（账号级优先于平台级；未单独设置时显示平台当前生效值）。
  const [launchLang, setLaunchLang] = useState<string>(
    () =>
      account?.launchLang?.trim() ||
      effectiveProviderLaunchLang(
        providerId,
        providerId.startsWith("custom-") || Boolean(snapshot?.customProviders?.some((c) => c.id === providerId)),
        snapshot?.settings.providerLaunchLang
      )
  );
  const [rawCookies, setRawCookies] = useState("");
  // v36：账号级「浏览器环境」覆盖：跟随平台默认 / 桌面 / 手机。
  const [browserEnv, setBrowserEnv] = useState<string>(() =>
    account?.browserEnv === "mobile" ? "mobile" : account?.browserEnv === "desktop" ? "desktop" : "follow"
  );
  const [importCookies, setImportCookies] = useState("");
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testRes, setTestRes] = useState<ProxyTestResult | null>(null);
  const [error, setError] = useState("");
  const [showCookieImport, setShowCookieImport] = useState(false);
  // v35.3：「账号设置」弹窗内直接显示指纹种子 FP #xxxx 与「换新指纹」按钮
  const [fpSeed, setFpSeed] = useState<number | null>(null);
  const [fpCustomSeed, setFpCustomSeed] = useState(false);
  const [fpRotating, setFpRotating] = useState(false);
  const [fpMsg, setFpMsg] = useState("");
  const [fpErr, setFpErr] = useState("");
  // v35.4（M7）：始终拿到当前最新账号 / 快照的 ref，避免异步返回时把旧账号的指纹写到另一个账号上。
  const accountUuid = account?.uuid ?? "";
  const accountProviderId = account?.providerId ?? "";
  const platform = snapshot?.platform;
  // v36.1：「跟随平台默认」动态显示当前平台实际值（跟随平台（桌面）/ 跟随平台（手机））。
  const envProviderId = account?.providerId ?? providerId;
  const providerEnvCfg =
    snapshot?.settings.providerBrowserEnv?.[envProviderId] ??
    snapshot?.settings.providerBrowserEnv?.[envProviderId.toLowerCase()];
  const platformEnvIsMobile = providerEnvCfg?.mode === "mobile";
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const accountKeyRef = useRef(accountUuid);
  accountKeyRef.current = accountUuid;

  useEffect(() => {
    if (modal.kind !== "account") return;
    let alive = true;
    // refresh from latest snapshot when opening
    const snap = snapshotRef.current;
    const acc = accountUuid
      ? snap?.accounts.find((a) => a.providerId === accountProviderId && a.uuid === accountUuid)
      : undefined;
    if (acc) {
      setAlias(acc.alias);
      setProxyMode(acc.proxyPoolId ? "pool" : acc.proxyUrl ? "manual" : "direct");
      setProxyUrl(acc.proxyUrl ?? "");
      setPoolId(acc.proxyPoolId ?? "");
      setPoolNodeId(acc.proxyPoolNodeId ?? "");
      const tzMode = detectTimezoneMode(acc.timezone);
      setTimezoneMode(tzMode);
      setTimezone(tzMode === "manual" ? sanitizeTimezone(acc.timezone) : "");
      const isCustomProv =
        acc.providerId.startsWith("custom-") || Boolean(snap?.customProviders?.some((c) => c.id === acc.providerId));
      setLaunchLang(
        acc.launchLang?.trim() ||
          effectiveProviderLaunchLang(acc.providerId, isCustomProv, snap?.settings.providerLaunchLang)
      );
      setBrowserEnv(acc.browserEnv === "mobile" ? "mobile" : acc.browserEnv === "desktop" ? "desktop" : "follow");
    }
    // v35.3：编辑已有账号（Windows）时挂载即拉取指纹种子，在弹窗内直接展示。
    // v38（需求 15）：iOS 账号设置里也展示 FP #xxxx，但只读不改（不显示「换新指纹」按钮）。
    setFpSeed(null);
    setFpCustomSeed(false);
    setFpMsg("");
    setFpErr("");
    if (!creating && accountUuid && (platform === "windows" || platform === "ios")) {
      const targetUuid = accountUuid;
      void api
        .getFpAccountState(targetUuid)
        .then((st) => {
          if (!alive || accountKeyRef.current !== targetUuid) return;
          setFpSeed(st.seed);
          setFpCustomSeed(st.customSeed);
        })
        .catch((err) => {
          if (!alive || accountKeyRef.current !== targetUuid) return;
          setFpErr(String(err));
        });
    }
    return () => {
      alive = false;
    };
  }, [modal.kind, creating, accountUuid, accountProviderId, platform]);

  const rotateSeedInModal = async () => {
    if (!account || fpRotating) return;
    const targetUuid = account.uuid;
    setFpRotating(true);
    setFpMsg("");
    setFpErr("");
    try {
      // v35.4（H1）：只换种子并刷新弹窗内 FP #，传入 authOnly=true——绝不在弹窗上方自动弹浏览器窗口抢焦点。
      const next = await api.rotateFpSeed(account.providerId, targetUuid, true);
      // v35.4（M7）：异步返回后校验账号没被切走，避免把结果写到另一个账号的弹窗上。
      if (accountKeyRef.current !== targetUuid) return;
      setFpSeed(next);
      setFpCustomSeed(false);
      setFpMsg(t("已换新指纹：FP #{0}", next));
      window.dispatchEvent(new Event("commandroom:fp-resync"));
    } catch (err) {
      if (accountKeyRef.current !== targetUuid) return;
      setFpErr(String(err));
    } finally {
      setFpRotating(false);
    }
  };

  const copySeedInModal = () => {
    if (fpSeed == null) return;
    void navigator.clipboard?.writeText(String(fpSeed)).catch(() => {});
    setFpMsg(t("已复制指纹种子 FP #{0}", fpSeed));
  };

  const selectedPool = useMemo(() => pools.find((p) => p.id === poolId), [pools, poolId]);
  const poolNodes = useMemo(() => {
    if (!selectedPool) return [] as Array<{ id: string; name: string }>;
    const subs = (selectedPool.subscriptionNodes ?? []).filter((n) => n.enabled !== false).map((n) => ({ id: n.id, name: n.name }));
    const raws = selectedPool.proxies.map((p, i) => ({ id: p, name: `节点 ${i + 1} · ${p.replace(/^[a-z0-9+]+:\/\//i, "").slice(0, 28)}` }));
    return [...subs, ...raws];
  }, [selectedPool]);

  if (!snapshot || modal.kind !== "account") return null;
  const provShort = provider?.shortName ?? providerId;
  const isCueLike = providerId === "cue" || providerId === "hark" || providerId === "dot" || providerId === "gemini" || providerId === "xiaodou";

  const beforeChange = () => {
    setError("");
    setTestRes(null);
  };

  const testProxy = async () => {
    if (testing) return;
    setTesting(true);
    setError("");
    setTestRes(null);
    try {
      const res = await api.testAccountProxy({
        providerId,
        proxyUrl: proxyMode === "manual" ? proxyUrl.trim() : "",
        accountUuid: account?.uuid ?? null,
        proxyPoolId: proxyMode === "pool" ? poolId || null : null,
        proxyPoolNodeId: proxyMode === "pool" ? poolNodeId || null : null,
      });
      setTestRes(res);
    } catch (err) {
      setError(String(err));
    } finally {
      setTesting(false);
    }
  };

  const save = async () => {
    if (saving) return;
    setSaving(true);
    setError("");
    try {
      // v34：「选代理就自动设为代理的时区，不允许留空」——跟随代理模式下若刚测过出口 IP 时区就直接带上；
      // 没测过则传空，由后端立刻按代理关键词兜底写入并异步探测真实出口时区覆盖。
      const probedTz = proxyMode !== "direct" ? sanitizeTimezone(testRes?.timezone) : "";
      const resolvedTimezone =
        timezoneMode === "proxy"
          ? probedTz
          : timezoneMode === "system"
            ? SYSTEM_TIMEZONE
            : sanitizeTimezone(timezone);
      const common = {
        alias: alias.trim(),
        proxyUrl: proxyMode === "manual" ? proxyUrl.trim() : "",
        timezone: resolvedTimezone,
        launchLang,
        proxyPoolId: proxyMode === "pool" ? poolId || undefined : undefined,
        proxyPoolNodeId: proxyMode === "pool" ? poolNodeId || undefined : undefined,
      };
      if (creating) {
        const snap = await api.addAccount({
          providerId,
          alias: common.alias,
          proxyUrl: common.proxyUrl,
          timezone: common.timezone,
          launchLang: common.launchLang,
          rawCookies: rawCookies.trim() || undefined,
          proxyPoolId: common.proxyPoolId,
          proxyPoolNodeId: common.proxyPoolNodeId,
        });
        acceptSnapshot(snap);
        if (browserEnv !== "follow") {
          const created =
            (snap.activeAccount && snap.activeAccount.providerId === providerId
              ? snap.accounts.find((a) => a.providerId === providerId && a.uuid === snap.activeAccount!.uuid)
              : undefined) ??
            snap.accounts
              .filter((a) => a.providerId === providerId)
              .sort((a, b) => (b.createdAtMs ?? 0) - (a.createdAtMs ?? 0))[0];
          if (created) {
            acceptSnapshot(await api.setAccountBrowserEnv(providerId, created.uuid, browserEnv));
          }
        }
      } else if (account) {
        const prevEnv = account.browserEnv === "mobile" ? "mobile" : account.browserEnv === "desktop" ? "desktop" : "follow";
        const snap = await api.renameAccount({
          providerId: account.providerId,
          uuid: account.uuid,
          alias: common.alias,
          proxyUrl: common.proxyUrl,
          timezone: common.timezone,
          launchLang: common.launchLang,
          proxyPoolId: proxyMode === "pool" ? poolId ?? "" : "",
          proxyPoolNodeId: proxyMode === "pool" ? poolNodeId ?? "" : "",
        });
        acceptSnapshot(snap);
        if (browserEnv !== prevEnv) {
          acceptSnapshot(await api.setAccountBrowserEnv(account.providerId, account.uuid, browserEnv));
        }
      }
      closeModal();
      // v32.1: new web account / edited account — push the .fp-single-hole geometry immediately
      // (modalActive just became false; rAF re-measures after React commits the new stage).
      forceResyncCurrentFp();
      requestAnimationFrame(() => forceResyncCurrentFp());
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  const doImportCookies = async () => {
    if (!account || !importCookies.trim() || saving) return;
    setSaving(true);
    setError("");
    try {
      const snap = await api.importAccountCookies(account.providerId, account.uuid, importCookies.trim());
      acceptSnapshot(snap);
      setImportCookies("");
      setShowCookieImport(false);
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  const isIosPage = snapshot.platform === "ios";
  return (
    <Modal onClose={closeModal} width={520} dismissable={!saving} page={isIosPage}>
      {isIosPage ? (
        <header className="pane-header ios-chat-header">
          <button type="button" className="ios-chat-back" onClick={closeModal} disabled={saving} aria-label={t("返回")}>
            <Icon name="chevron-left" size={22} strokeWidth={2.4} />
            <span>{t("返回")}</span>
          </button>
          <div className="ios-chat-title">
            <div className="ios-chat-name">{creating ? t("新增 {0} 账号", provShort) : t("账号设置")}</div>
            <div className="ios-chat-sub">{provShort}</div>
          </div>
          <div className="ios-chat-spacer" />
        </header>
      ) : (
        <div className="modal-head">
          <div className="modal-title">{creating ? t("新增 {0} 账号", provShort) : t("账号设置")}</div>
          <button type="button" className="modal-x" onClick={closeModal} disabled={saving} aria-label={t("关闭")}>
            ×
          </button>
        </div>
      )}
      {!creating && account && !isIosPage ? <div className="modal-sub">{account.alias}</div> : null}
      {creating && snapshot.platform === "ios" ? (
        <div className="ios-protocol-banner">
          {t("iOS 版仅支持纯协议模式：建议在电脑端指纹浏览器登录账号后通过同步导入；新增时请尽量直接粘贴 Cookie / Token。")}
        </div>
      ) : null}
      <div className="modal-body form-stack">
        <label className="field">
          <span className="field-label">{t("备注名称")}</span>
          <input
            className="input"
            autoFocus
            placeholder={creating ? t("备注名称（留空则自动获取登录邮箱）") : t("备注名称（留空保留原备注）")}
            value={alias}
            disabled={saving}
            onChange={(ev) => setAlias(ev.target.value)}
          />
        </label>

        {creating && isCueLike ? (
          <label className="field">
            <span className="field-label">{t("Cookie / Token（选填）")}</span>
            <textarea
              className="textarea"
              rows={2}
              placeholder={t("可直接粘贴 Cookie / Token，留空则新增后再登录")}
              value={rawCookies}
              disabled={saving}
              onChange={(ev) => setRawCookies(ev.target.value)}
            />
          </label>
        ) : null}

        <div className="field">
          <span className="field-label">{t("代理方式")}</span>
          <Segmented
            ariaLabel={t("代理方式")}
            value={proxyMode}
            onChange={(v) => {
              beforeChange();
              setProxyMode(v);
            }}
            options={[
              { value: "direct", label: t("直连") },
              { value: "manual", label: t("独立代理") },
              { value: "pool", label: t("代理池") },
            ]}
          />
        </div>

        {proxyMode === "manual" ? (
          <label className="field">
            <span className="field-label">{t("代理地址")}</span>
            <input
              className="input"
              placeholder="socks5://user:pass@host:port 或 anytls://..."
              value={proxyUrl}
              disabled={saving}
              onChange={(ev) => {
                beforeChange();
                setProxyUrl(ev.target.value);
              }}
            />
          </label>
        ) : null}

        {proxyMode === "pool" ? (
          <div className="field-row">
            <label className="field grow">
              <span className="field-label">{t("选择代理池")}</span>
              <select
                className="input select"
                value={poolId}
                disabled={saving}
                onChange={(ev) => {
                  beforeChange();
                  setPoolId(ev.target.value);
                  setPoolNodeId("");
                }}
              >
                <option value="">{t("请选择代理池…")}</option>
                {pools.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="field grow">
              <span className="field-label">{t("固定节点（可选）")}</span>
              <select
                className="input select"
                value={poolNodeId}
                disabled={saving || !selectedPool}
                onChange={(ev) => {
                  beforeChange();
                  setPoolNodeId(ev.target.value);
                }}
              >
                <option value="">{t("自动轮询")}</option>
                {poolNodes.map((n) => (
                  <option key={n.id} value={n.id}>
                    {n.name}
                  </option>
                ))}
              </select>
            </label>
          </div>
        ) : null}

        {proxyMode !== "direct" ? (
          <div className="proxy-test-row">
            <button type="button" className="btn sm" disabled={testing || saving} onClick={() => void testProxy()}>
              {testing ? t("测速中…") : t("测试代理连通性")}
            </button>
            {testRes ? (
              <span className={`test-result ${testRes.ok ? "ok" : "err"}`}>
                {testRes.ok ? t("连通 · {0} ms", testRes.latencyMs) : t("失败：{0}", testRes.message)}
                {testRes.exitIp ? ` · ${testRes.exitIp}${testRes.exitLocation ? ` (${testRes.exitLocation})` : ""}` : ""}
              </span>
            ) : null}
          </div>
        ) : null}

        <div className="field">
          <span className="field-label">{t("时区")}</span>
          <Segmented<TimezoneMode>
            ariaLabel={t("时区")}
            value={timezoneMode}
            onChange={(mode) => {
              setTimezoneMode(mode);
              if (mode === "manual" && !timezone.trim()) setTimezone(SYSTEM_TIMEZONE);
            }}
            options={[
              { value: "proxy", label: t("跟随代理") },
              { value: "system", label: t("跟随系统") },
              { value: "manual", label: t("手填") },
            ]}
          />
          {timezoneMode === "manual" ? (
            <div className="tz-manual">
              <input
                className="input"
                placeholder="Asia/Shanghai"
                value={timezone}
                disabled={saving}
                onChange={(ev) => setTimezone(ev.target.value)}
              />
              <div className="tz-presets">
                {TIMEZONE_PRESETS.map((preset) => (
                  <button
                    key={preset}
                    type="button"
                    className={`tz-chip ${timezone.trim() === preset ? "active" : ""}`}
                    disabled={saving}
                    onClick={() => setTimezone(preset)}
                  >
                    {preset}
                  </button>
                ))}
              </div>
              <span className="field-hint">{t("IANA 时区（例如 Asia/Shanghai、America/New_York）")}</span>
            </div>
          ) : (
            <span className="field-hint">
              {timezoneMode === "proxy"
                ? proxyMode !== "direct"
                  ? `${t("自动跟随当前代理出口的时区")}${sanitizeTimezone(testRes?.timezone) ? ` · ${sanitizeTimezone(testRes?.timezone)}` : ""}`
                  : t("自动跟随当前代理出口的时区")
                : t("跟随本机系统时区：{0}", SYSTEM_TIMEZONE || "—")}
            </span>
          )}
        </div>

        {/* v35.5：统一五档「语言」控件（跟随系统 | 跟随代理 | 英文 | 日文 | 手填），位于时区下方；账号级设置优先于平台级设置 */}
        <div className="field">
          <span className="field-label">{t("语言")}</span>
          <LaunchLangField
            ariaLabel={t("语言")}
            value={launchLang}
            disabled={saving}
            onChange={setLaunchLang}
          />
        </div>

        {/* v36：账号级「浏览器环境」覆盖（桌面（默认）/ 手机），优先于平台级「浏览器环境」；v37 iOS 全宽账号设置页不显示电脑端专属项 */}
        {!isIosPage ? (
        <div className="field">
          <span className="field-label">{t("浏览器环境")}</span>
          <Segmented
            ariaLabel={t("浏览器环境")}
            value={browserEnv}
            onChange={setBrowserEnv}
            options={[
              { value: "follow", label: platformEnvIsMobile ? t("跟随平台（手机）") : t("跟随平台（桌面）") },
              { value: "desktop", label: t("桌面") },
              { value: "mobile", label: t("手机") },
            ]}
          />
          <span className="field-hint">
            {t("账号级覆盖平台级：「桌面」= 指纹参数与原来完全一致；选「手机」套用『设置 → 手机指纹内核』的当前默认手机预设。")}
          </span>
        </div>
        ) : null}

        {/* v35.3：指纹种子与「换新指纹」——不用退出「账号设置」弹窗就能看指纹、换指纹 */}
        {/* v38（需求 15）：iOS 账号设置里 FP #xxxx 只读展示，绝不提供「换新指纹」按钮（回避误触轮换指纹同步回电脑端）；桌面端不变。 */}
        {!creating && account && (snapshot.platform === "windows" || isIosPage) ? (
          <div className="field fp-seed-field">
            <span className="field-label fp-seed-label">
              {/* v38：桌面端用 fingerprint-desktop、iOS 用 fingerprint-mobile（与设置左栏指纹内核图标一致）。 */}
              <Icon name={isIosPage ? "fingerprint-mobile" : "fingerprint-desktop"} size={14} strokeWidth={1.8} />
              {t("指纹种子")}
            </span>
            <div className="fp-seed-row">
              {isIosPage ? (
                <span className="fp-seed-value fp-seed-readonly">
                  <strong>FP #{fpSeed != null ? fpSeed : "…"}</strong>
                  {fpCustomSeed ? <span className="fp-seed-tag">{t("自定义")}</span> : null}
                </span>
              ) : (
                <button
                  type="button"
                  className="fp-seed-value"
                  disabled={fpSeed == null}
                  title={t("点击复制指纹种子")}
                  onClick={copySeedInModal}
                >
                  <strong>FP #{fpSeed != null ? fpSeed : "…"}</strong>
                  {fpCustomSeed ? <span className="fp-seed-tag">{t("自定义")}</span> : null}
                </button>
              )}
              {!isIosPage ? (
                <button
                  type="button"
                  className="btn sm"
                  disabled={fpRotating || saving}
                  onClick={() => void rotateSeedInModal()}
                >
                  {fpRotating ? t("更换中…") : t("换新指纹")}
                </button>
              ) : (
                <span className="fp-seed-msg">{t("只读")}</span>
              )}
              {fpMsg ? <span className="fp-seed-msg ok">{fpMsg}</span> : null}
              {fpErr ? <span className="fp-seed-msg err">{tBackend(fpErr)}</span> : null}
            </div>
          </div>
        ) : null}

        {!creating && account && account.providerId === "pickle" ? (
          <div className="field">
            <span className="field-label">{t("Pickle 协议设置（画像 / 请求头高级设置 / Build 锁）")}</span>
            <PickleSettingsPanel acc={account} onError={setError} />
          </div>
        ) : null}

        {!creating && account && isCueLike ? (
          <div className="account-cookie-tools">
            <button type="button" className="btn sm" onClick={() => setShowCookieImport((v) => !v)}>
              {showCookieImport ? t("收起 Cookie 导入") : t("导入 Cookie")}
            </button>
            <button
              type="button"
              className="btn sm danger-outline"
              disabled={saving}
              onClick={() =>
                confirmAction(
                  t("清除该账号数据"),
                  t("将清除该账号在本机的 Cookie 与浏览器数据（保留账号条目、指纹种子与配置），确定继续？"),
                  t("清除数据"),
                  true,
                  () => {
                    void api
                      .clearAccountData(account.providerId, account.uuid)
                      .then(acceptSnapshot)
                      .catch((err) => setError(String(err)));
                  }
                )
              }
            >
              {t("清除 Cookie 数据")}
            </button>
          </div>
        ) : null}
        {showCookieImport && account ? (
          <div className="field">
            <textarea
              className="textarea"
              rows={3}
              placeholder={t("粘贴 Cookie（Header / JSON / Netscape 均可）")}
              value={importCookies}
              disabled={saving}
              onChange={(ev) => setImportCookies(ev.target.value)}
            />
            <button type="button" className="btn sm primary" disabled={saving || !importCookies.trim()} onClick={() => void doImportCookies()}>
              {t("导入并保存")}
            </button>
          </div>
        ) : null}
      </div>
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
      <div className="modal-foot">
        {!isIosPage ? (
          <button type="button" className="btn" onClick={closeModal} disabled={saving}>
            {t("取消")}
          </button>
        ) : null}
        <button type="button" className="btn primary" onClick={() => void save()} disabled={saving}>
          {saving ? t("保存中…") : creating ? t("新增") : t("保存")}
        </button>
      </div>
    </Modal>
  );
}
