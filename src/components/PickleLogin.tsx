import { useCallback, useEffect, useRef, useState } from "react";
import type { AccountRecord, PickleEffectiveHeadersResp, PickleHeaderAdvanced, PickleInviteCheck } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, closeModal, useStore } from "../lib/store";
import { Segmented, Spinner } from "./common";
import { t } from "../i18n";

const IOS_NO_LOGIN_HINT = "手机端不支持 Pickle 登录，请在电脑端登录后同步（保持电脑端 Helm 在线自动续票）";

export type PickleHeaderDraft = {
  xClientVersion: string;
  xClientBuild: string;
  userAgent: string;
  acceptLanguage: string;
  extras: { name: string; value: string }[];
};

const EMPTY_DRAFT: PickleHeaderDraft = {
  xClientVersion: "",
  xClientBuild: "",
  userAgent: "",
  acceptLanguage: "",
  extras: [],
};

function draftFromAdvanced(adv: PickleHeaderAdvanced | null | undefined): PickleHeaderDraft {
  if (!adv) return { ...EMPTY_DRAFT, extras: [] };
  return {
    xClientVersion: adv.xClientVersion ?? "",
    xClientBuild: adv.xClientBuild ?? "",
    userAgent: adv.userAgent ?? "",
    acceptLanguage: adv.acceptLanguage ?? "",
    extras: (adv.extraHeaders ?? []).map((p) => ({ name: p.name, value: p.value })),
  };
}

function draftToJson(d: PickleHeaderDraft): string {
  const payload: PickleHeaderAdvanced = {
    xClientVersion: d.xClientVersion.trim() || null,
    xClientBuild: d.xClientBuild.trim() || null,
    userAgent: d.userAgent.trim() || null,
    acceptLanguage: d.acceptLanguage.trim() || null,
    extraHeaders: d.extras
      .map((p) => ({ name: p.name.trim(), value: p.value.trim() }))
      .filter((p) => p.name || p.value),
  };
  return JSON.stringify(payload);
}

type PickleTemplate = {
  id: string;
  label: string;
  draft: PickleHeaderDraft;
  tip: string;
};

/** 三套参考模板（一键套用）：大白话说明见下方文案。 */
export const PICKLE_HEADER_TEMPLATES: PickleTemplate[] = [
  {
    id: "us-ios",
    label: "美区 iOS（自动联动官网最新 Build）",
    draft: {
      xClientVersion: "1.1.23",
      xClientBuild: "",
      userAgent: "",
      acceptLanguage: "en-US,en;q=0.9",
      extras: [
        { name: "X-Pickle-Language", value: "en" },
        { name: "X-Pickle-Device-Region", value: "US" },
        { name: "X-Pickle-Storefront-Country", value: "us" },
      ],
    },
    tip: "推荐默认：X-Client-Platform = ios；X-Client-Version = 1.1.23；X-Client-Build 与 UA 留空 → 自动使用官网最新 released_build；Accept-Language = en-US,en;q=0.9；X-Pickle-Language = en；X-Pickle-Device-Region = US；X-Pickle-Storefront-Country = us。",
  },
  {
    id: "us-android",
    label: "美区 Android（备选）",
    draft: {
      xClientVersion: "1.1.23",
      xClientBuild: "",
      userAgent: "okhttp/4.12.0",
      acceptLanguage: "en-US,en;q=0.9",
      extras: [
        { name: "X-Pickle-Language", value: "en" },
        { name: "X-Pickle-Device-Region", value: "US" },
        { name: "X-Pickle-Storefront-Country", value: "us" },
      ],
    },
    tip: "备选画像：X-Client-Platform = android；User-Agent = okhttp/4.12.0；X-Client-Build 留空 → 自动使用官网最新 released_android_build；其余同美区 iOS。",
  },
  {
    id: "jp-kr",
    label: "日 / 韩区对照（日区 JP）",
    draft: {
      xClientVersion: "1.1.23",
      xClientBuild: "",
      userAgent: "",
      acceptLanguage: "ja-JP,ja;q=0.9",
      extras: [
        { name: "X-Pickle-Language", value: "ja" },
        { name: "X-Pickle-Device-Region", value: "JP" },
        { name: "X-Pickle-Storefront-Country", value: "jp" },
      ],
    },
    tip: "日区对照：X-Pickle-Device-Region = JP、X-Pickle-Storefront-Country = jp、X-Pickle-Language = ja、Accept-Language = ja-JP,ja;q=0.9；韩区把三处改成 KR / kr / ko、Accept-Language = ko-KR,ko;q=0.9。账号时区是 Asia/Tokyo / Asia/Seoul 时默认就会自动推导成 JP/jp、KR/kr，一般无需手填。",
  },
];

function formatCountdown(secs: number): string {
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${s.toString().padStart(2, "0")}`;
}

/** 可复用的「协议请求头高级设置」面板（AuthModal 登录弹窗 + AccountModal 账号设置共用）。 */
export function PickleSettingsPanel({ acc, onError }: { acc: AccountRecord; onError: (msg: string) => void }) {
  const snapshot = useStore((s) => s.snapshot);
  const uuid = acc.uuid;
  const [draft, setDraft] = useState<PickleHeaderDraft>(() => draftFromAdvanced(acc.pickleHeaders));
  const [profile, setProfile] = useState<string>(acc.pickleProfile === "android" ? "android" : "ios");
  const [preview, setPreview] = useState<PickleEffectiveHeadersResp | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const dirtyRef = useRef(false);

  const loadPreview = useCallback(async () => {
    try {
      const res = await api.getPickleEffectiveHeaders(uuid);
      setPreview(res);
    } catch (err) {
      onError(String(err));
    }
  }, [uuid, onError]);

  useEffect(() => {
    void loadPreview();
  }, [loadPreview, acc.pickleProfile, acc.pickleHeaders, acc.pickleBuildLock?.lockedAtMs]);

  useEffect(() => {
    if (!dirtyRef.current) setDraft(draftFromAdvanced(acc.pickleHeaders));
  }, [acc.pickleHeaders]);

  const run = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setNote("");
    try {
      await fn();
    } catch (err) {
      onError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const saveHeaders = (d: PickleHeaderDraft) =>
    run(async () => {
      const snap = await api.setPickleAccountSettings({ uuid, headersJson: draftToJson(d) });
      acceptSnapshot(snap);
      dirtyRef.current = false;
      setNote(t("已保存，预览已刷新"));
      await loadPreview();
    });

  const patch = (p: Partial<PickleHeaderDraft>) => {
    dirtyRef.current = true;
    setDraft((d) => ({ ...d, ...p }));
  };

  return (
    <div className="pickle-panel">
      <div className="auth-label">{t("Pickle 客户端画像（按账号独立绑定）")}</div>
      <Segmented
        ariaLabel={t("Pickle 客户端画像")}
        value={profile}
        onChange={(v) => {
          setProfile(v);
          if (v === (acc.pickleProfile === "android" ? "android" : "ios")) return;
          void run(async () => {
            const snap = await api.setPickleAccountSettings({ uuid, profile: v });
            acceptSnapshot(snap);
            setNote(t("画像已保存"));
            await loadPreview();
          });
        }}
        options={[
          { value: "ios", label: t("iOS App（默认）") },
          { value: "android", label: t("Android App") },
        ]}
      />
      <div className="pickle-small">{t("建议固定使用，频繁切换设备画像易触发风控。")}</div>

      <details className="pickle-dd">
        <summary>{t("高级版本覆盖（X-Client-Version / X-Client-Build 手填覆盖）")}</summary>
        <div className="pickle-small">
          {t("默认已自动联动官网最新 Build，日常无需手填；只有官网强卡新版号时才需要手动覆盖。留空 = 使用账号锁定的官网最新 Build。")}
        </div>
        <div className="auth-form">
          <input
            className="input"
            placeholder={t("X-Client-Version（留空 = 1.1.23）")}
            value={draft.xClientVersion}
            onChange={(e) => patch({ xClientVersion: e.target.value })}
          />
          <input
            className="input"
            placeholder={t("X-Client-Build（留空 = 账号锁定的官网最新 Build）")}
            value={draft.xClientBuild}
            onChange={(e) => patch({ xClientBuild: e.target.value })}
          />
          <button type="button" className="btn sm" disabled={busy} onClick={() => void saveHeaders(draft)}>
            {t("保存版本覆盖")}
          </button>
        </div>
      </details>

      <details className="pickle-dd" open>
        <summary>{t("协议请求头高级设置（实时预览当前生效请求头）")}</summary>
        <div className="pickle-small">
          {t("当前生效 Build：{0}（账号锁定；官网最新 iOS = {1}，Android = {2}）", preview?.effectiveBuild ?? acc.pickleBuildLock?.iosBuild ?? "—", preview?.latestIosBuild ?? "—", preview?.latestAndroidBuild ?? "—")}
        </div>
        {preview ? (
          <div className="pickle-preview-wrap">
            <table className="pickle-preview-table">
              <thead>
                <tr>
                  <th>{t("请求头")}</th>
                  <th>{t("值")}</th>
                  <th>{t("来源")}</th>
                </tr>
              </thead>
              <tbody>
                {preview.headers.map((h) => (
                  <tr key={h.name}>
                    <td>{h.name}</td>
                    <td title={h.value}>{h.value}</td>
                    <td>{h.source}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <div className="pickle-small">
            <Spinner />
          </div>
        )}
        <div className="auth-form">
          <input
            className="input"
            placeholder={t("User-Agent（留空 = 按画像自动生成）")}
            value={draft.userAgent}
            onChange={(e) => patch({ userAgent: e.target.value })}
          />
          <input
            className="input"
            placeholder={t("X-Client-Version（留空 = 1.1.23）")}
            value={draft.xClientVersion}
            onChange={(e) => patch({ xClientVersion: e.target.value })}
          />
          <input
            className="input"
            placeholder={t("X-Client-Build（留空 = 账号锁定的官网最新 Build）")}
            value={draft.xClientBuild}
            onChange={(e) => patch({ xClientBuild: e.target.value })}
          />
          <input
            className="input"
            placeholder={t("Accept-Language（留空 = en-US,en;q=0.9）")}
            value={draft.acceptLanguage}
            onChange={(e) => patch({ acceptLanguage: e.target.value })}
          />
          <div className="auth-label">{t("自定义额外请求头（会覆盖同名默认头；值不得包含 moltskin）")}</div>
          {draft.extras.map((row, idx) => (
            <div className="auth-row" key={idx}>
              <input
                className="input"
                placeholder={t("名称，如 X-Pickle-Storefront-Country")}
                value={row.name}
                onChange={(e) => {
                  const extras = draft.extras.slice();
                  extras[idx] = { ...row, name: e.target.value };
                  patch({ extras });
                }}
              />
              <input
                className="input"
                placeholder={t("值")}
                value={row.value}
                onChange={(e) => {
                  const extras = draft.extras.slice();
                  extras[idx] = { ...row, value: e.target.value };
                  patch({ extras });
                }}
              />
              <button
                type="button"
                className="btn sm"
                onClick={() => {
                  const extras = draft.extras.slice();
                  extras.splice(idx, 1);
                  patch({ extras });
                }}
              >
                ×
              </button>
            </div>
          ))}
          <button type="button" className="btn sm" onClick={() => patch({ extras: [...draft.extras, { name: "", value: "" }] })}>
            {t("+ 添加自定义请求头")}
          </button>
          <div className="auth-row pickle-btn-row">
            <button type="button" className="btn primary sm" disabled={busy} onClick={() => void saveHeaders(draft)}>
              {t("保存请求头设置")}
            </button>
            <button
              type="button"
              className="btn sm"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  const snap = await api.setPickleAccountSettings({ uuid, headersJson: "" });
                  acceptSnapshot(snap);
                  dirtyRef.current = false;
                  setDraft({ ...EMPTY_DRAFT, extras: [] });
                  setNote(t("已恢复默认请求头"));
                  await loadPreview();
                })
              }
            >
              {t("恢复默认")}
            </button>
            <button
              type="button"
              className="btn sm"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  const snap = await api.syncPickleLatestBuild(uuid);
                  acceptSnapshot(snap);
                  dirtyRef.current = false;
                  setDraft((d) => ({ ...d, xClientBuild: "" }));
                  setNote(t("已同步官网最新 Build 并重新锁定"));
                  await loadPreview();
                })
              }
            >
              {t("同步官网最新 Build")}
            </button>
          </div>
        </div>

        <div className="auth-label">{t("一键模板（参考，点一下自动填好）")}</div>
        <div className="pickle-template-grid">
          {PICKLE_HEADER_TEMPLATES.map((tpl) => (
            <button
              key={tpl.id}
              type="button"
              className="btn sm"
              disabled={busy}
              onClick={() => {
                dirtyRef.current = true;
                setDraft({ ...tpl.draft, extras: tpl.draft.extras.map((p) => ({ ...p })) });
                if (tpl.id === "us-android") setProfile("android");
                if (tpl.id === "us-ios") setProfile("ios");
                setNote(t("已套用模板：{0}（记得点「保存请求头设置」）", tpl.label));
              }}
            >
              {t(tpl.label)}
            </button>
          ))}
        </div>

        <details className="pickle-dd">
          <summary>{t("大白话说明（每个字段一句话）")}</summary>
          <ul className="pickle-explain">
            <li><b>X-Client-Platform</b>：告诉 Pickle 服务器你是 iPhone App（ios）还是安卓 App（android）；跟着上面的「客户端画像」走，不用手填。</li>
            <li><b>X-Client-Version</b>：App 版本号，默认 1.1.23，一般不用改。</li>
            <li><b>X-Client-Build</b>：App 安装包构建号（一串数字）；首次登录自动从官网接口拉最新值并按账号锁定，之后不变；只有官网强卡新版号时才需要手填覆盖，或点「同步官网最新 Build」。</li>
            <li><b>User-Agent</b>：设备与 App 自报家门；iOS 默认自动拼成 Pickle/&lt;Build&gt; CFNetwork/3860.700.1 Darwin/25.6.0，Android 默认 okhttp/4.12.0；留空即自动生成，避免与机型冲突。</li>
            <li><b>X-Client-Launch-Id</b>：每个账号独立的启动 ID（每个进程随机一次），绝不跨号共用，不用填。</li>
            <li><b>X-Client-Timezone / X-Pickle-Device-Region / X-Pickle-Storefront-Country</b>：账号时区（例如 America/Los_Angeles → US/us；Asia/Tokyo → JP/jp；Asia/Seoul → KR/kr）；留空/直连默认美区 US/us。</li>
            <li><b>Accept-Language</b>：语言偏好，美区默认 en-US,en;q=0.9。</li>
            <li><b>X-Pickle-Language</b>：App 界面语言，默认 en；X-Pickle-Sign-In-Flow / Onboarding-Flow 是登录与引导流程标记，默认值即可。</li>
            <li><b>自定义额外请求头</b>：里面写什么就按什么发（同名覆盖默认头）；铁律拦截：任何值含 moltskin（不分大小写）都会被拒绝保存。</li>
            <li><b>三套模板</b>：① 美区 iOS（推荐默认，Build/UA 留空自动联动官网最新）；② 美区 Android（okhttp UA，Build 留空自动用安卓官网最新）；③ 日/韩区对照（日区 JP/jp/ja，韩区改 KR/kr/ko）。</li>
          </ul>
        </details>
      </details>
      {note ? <div className="auth-hint pickle-ok">{note}</div> : null}
      {snapshot?.platform === "ios" ? <div className="pickle-small">{t(IOS_NO_LOGIN_HINT)}</div> : null}
    </div>
  );
}

/** 登录弹窗里的 Pickle 登录面板：手机短信（纯协议）+ 谷歌授权（Stytch PKCE）+ 邀请链接联动 + 等待队列。 */
export function PickleLogin({ acc, onError, isIos }: { acc: AccountRecord; onError: (msg: string) => void; isIos?: boolean }) {
  const snapshot = useStore((s) => s.snapshot);
  const uuid = acc.uuid;
  const [tab, setTab] = useState<"sms" | "google">("sms");
  const [phone, setPhone] = useState(acc.picklePhone ?? "");
  const [code, setCode] = useState("");
  const [sent, setSent] = useState(false);
  const [countdown, setCountdown] = useState(0);
  const [busy, setBusy] = useState(false);
  const [callbackDraft, setCallbackDraft] = useState("");
  const [inviteDraft, setInviteDraft] = useState(acc.pickleInvite ?? "");
  const [inviteCheck, setInviteCheck] = useState<PickleInviteCheck | null>(null);
  const [note, setNote] = useState("");
  const timerRef = useRef<number | null>(null);
  const waitingBrowser = snapshot?.pickleBrowserWaitingUuid === uuid;

  useEffect(() => {
    return () => {
      if (timerRef.current) window.clearInterval(timerRef.current);
    };
  }, []);

  const startCountdown = useCallback((secs: number) => {
    if (timerRef.current) window.clearInterval(timerRef.current);
    setCountdown(Math.max(0, Math.floor(secs)));
    timerRef.current = window.setInterval(() => {
      setCountdown((c) => {
        if (c <= 1) {
          if (timerRef.current) window.clearInterval(timerRef.current);
          timerRef.current = null;
          return 0;
        }
        return c - 1;
      });
    }, 1000);
  }, []);

  const run = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setNote("");
    try {
      await fn();
    } catch (err) {
      onError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const waitState = acc.pickleWaitState ?? "";
  const isAuthed = acc.authState === "authenticated" && !waitState;

  if (isIos) {
    return (
      <div className="auth-body">
        <div className="auth-hint ios-protocol-hint">{t(IOS_NO_LOGIN_HINT)}</div>
        {waitState ? (
          <div className="auth-hint">{t("当前状态：等待队列（{0}）。请保持电脑端 Helm 在线自动续票。", waitState)}</div>
        ) : null}
      </div>
    );
  }

  const sendCode = () =>
    run(async () => {
      const res = await api.sendPickleSmsCode(uuid, phone.trim());
      setSent(true);
      startCountdown(res.expiresIn || 600);
      setNote(t("验证码已发送（{0} 分钟内有效），请查收短信；美区默认 +1，国际号码请带 + 国家码", Math.round((res.expiresIn || 600) / 60)));
    });

  const submitSms = () =>
    run(async () => {
      const snap = await api.loginPickleSmsCode(uuid, phone.trim(), code.trim());
      acceptSnapshot(snap);
      setCode("");
      const updated = snap.accounts.find((a) => a.providerId === "pickle" && a.uuid === uuid);
      if (updated?.pickleWaitState) {
        setNote(t("登录成功，但账号处于等待队列：请看下面的「邀请链接 / 邀请码」完成激活。验证码不会再要第二次。"));
      } else if (updated?.authState === "authenticated") {
        closeModal();
      }
    });

  return (
    <div className="auth-body">
      {
        <>
          {waitState ? (
            <div className="auth-hint pickle-wait-banner">
              {t("账号处于等待队列（{0}）：本地登录会话已保存，不用重新收验证码。请在邀请链接里用手机号接受邀请，系统每 6–8 秒自动复查，激活后自动进入 Pickle 协议聊天。", waitState)}
            </div>
          ) : (
            <div className="auth-hint">
              {t("邀请链接 / 邀请码：登录后若处于等待队列（waitlist），在这里验证并接受邀请即可激活。")}
            </div>
          )}
          <div className="auth-form">
            <div className="auth-label">{t("邀请链接 / 邀请码")}</div>
            <input
              className="input"
              placeholder={t("粘贴邀请链接（如 https://pickle.com/invite/XXXX）或裸邀请码")}
              value={inviteDraft}
              disabled={busy}
              onChange={(e) => setInviteDraft(e.target.value)}
            />
            <div className="auth-actions">
              <button
                type="button"
                className="btn sm"
                disabled={busy || !inviteDraft.trim()}
                onClick={() =>
                  void run(async () => {
                    const res = await api.verifyPickleInvite(uuid, inviteDraft.trim());
                    setInviteCheck(res);
                    setNote(res.message);
                  })
                }
              >
                {t("验证有效性")}
              </button>
              <button
                type="button"
                className="btn sm"
                onClick={() =>
                  void run(async () => {
                    acceptSnapshot(await api.openPickleInviteWindow(uuid, inviteDraft.trim() || null, false));
                    setNote(t("已在指纹浏览器打开邀请链接：用对应手机号登录并接受邀请。"));
                  })
                }
              >
                {t("指纹浏览器打开邀请链接")}
              </button>
              <button
                type="button"
                className="btn sm"
                onClick={() =>
                  void run(async () => {
                    acceptSnapshot(await api.openPickleInviteWindow(uuid, inviteDraft.trim() || null, true));
                    setNote(t("已用「📱 手机环境」打开邀请链接（临时手机指纹，不改平台设置）。"));
                  })
                }
              >
                {t("📱 手机环境打开")}
              </button>
            </div>
            {inviteCheck ? (
              <div className={`auth-hint ${inviteCheck.ok ? "pickle-ok" : ""}`}>
                {inviteCheck.ok ? "✓ " : "✗ "}
                {inviteCheck.message}
              </div>
            ) : null}
            <div className="auth-hint pickle-warn">
              {t("如无效或仍处于等待队列，请在手机端用对应手机号打开邀请链接接受邀请后，再点刷新/重试")}
            </div>
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  const snap = await api.refreshPickleAccountStatus(uuid);
                  acceptSnapshot(snap);
                  const updated = snap.accounts.find((a) => a.providerId === "pickle" && a.uuid === uuid);
                  if (updated?.authState === "authenticated" && !updated.pickleWaitState) {
                    setNote(t("邀请已接受，账号已激活并进入 Pickle 协议聊天"));
                    closeModal();
                  } else {
                    setNote(t("仍在等待激活，系统会继续每 6–8 秒自动复查。"));
                  }
                })
              }
            >
              {t("我已接受邀请，立即检测")}
            </button>
          </div>
          <hr className="pickle-hr" />
        </>
      }

      <Segmented
        ariaLabel={t("Pickle 登录方式")}
        value={tab}
        onChange={setTab}
        options={[
          { value: "sms", label: t("手机短信（纯协议）") },
          { value: "google", label: t("谷歌授权登录") },
        ]}
      />

      {tab === "sms" ? (
        <div className="auth-form">
          <div className="auth-label">{t("手机号（美区默认 +1，E.164 国际格式）")}</div>
          <input
            className="input"
            placeholder="+1 4155550123"
            value={phone}
            disabled={busy}
            onChange={(e) => setPhone(e.target.value)}
          />
          <div className="auth-row">
            <input
              className="input"
              placeholder={t("6 位短信验证码")}
              value={code}
              disabled={busy}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 8))}
            />
            <button
              type="button"
              className="btn sm"
              disabled={busy || !phone.trim() || (sent && countdown > 0)}
              onClick={() => void sendCode()}
            >
              {sent ? (countdown > 0 ? `${t("重新发送")} ${formatCountdown(countdown)}` : t("重新发送")) : t("发送验证码")}
            </button>
          </div>
          {sent ? (
            <div className="pickle-small">
              {countdown > 0
                ? t("验证码 10 分钟有效（剩余 {0}）；输错可重试，过期请点「重新发送」。", formatCountdown(countdown))
                : t("验证码已过期，请点「重新发送验证码」。")}
            </div>
          ) : null}
          <button type="button" className="btn primary" disabled={busy || !phone.trim() || !code.trim()} onClick={() => void submitSms()}>
            {t("验证码登录")}
          </button>
          <div className="pickle-small">{t("Windows 与 iOS 均可用此纯协议短信登录（iOS 端不执行登录，请用电脑端）。")}</div>
        </div>
      ) : null}

      {tab === "google" ? (
        <>
          <div className="auth-actions">
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.startPickleBrowserLogin(uuid));
                  setNote(t("已拉起带代理 / 时区 / FP# / 启动语言的 Moltskin 指纹授权窗，请在其中完成 Google 授权。"));
                })
              }
            >
              {waitingBrowser ? t("等待浏览器授权…（可重新打开）") : t("打开独立指纹浏览器登录 Pickle")}
            </button>
            {waitingBrowser ? (
              <button
                type="button"
                className="btn"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    acceptSnapshot(await api.cancelPickleBrowserWaiting(uuid));
                  })
                }
              >
                {t("取消等待")}
              </button>
            ) : null}
            <button
              type="button"
              className="btn sm"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.openPickleInviteWindow(uuid, "https://pickle.com/", true));
                  setNote(t("已用「📱 手机环境」临时打开 pickle.com（不改平台设置）。"));
                })
              }
            >
              {t("📱 手机环境打开")}
            </button>
          </div>
          <div className="auth-hint">
            {t("默认不抢注系统协议 com.pickle.client.auth（避免截断官方客户端）：会尽力自动捕获回调；若没有自动完成，请把浏览器地址栏里的 com.pickle.client.auth://google?token=… 整条粘贴到下面。")}
          </div>
          <div className="auth-form">
            <div className="auth-label">{t("粘贴回调 URL / Token（兜底）")}</div>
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
              onClick={() =>
                void run(async () => {
                  const snap = await api.importPickleCallbackOrToken(uuid, callbackDraft.trim());
                  acceptSnapshot(snap);
                  setCallbackDraft("");
                  const updated = snap.accounts.find((a) => a.providerId === "pickle" && a.uuid === uuid);
                  if (updated?.pickleWaitState) {
                    setNote(t("谷歌授权成功，但账号处于等待队列：请看上面的「邀请链接 / 邀请码」完成激活。"));
                  } else if (updated?.authState === "authenticated") {
                    closeModal();
                  }
                })
              }
            >
              {t("验证并写入")}
            </button>
          </div>
        </>
      ) : null}

      <PickleSettingsPanel acc={acc} onError={onError} />

      {note ? <div className="auth-hint pickle-ok">{note}</div> : null}
      {isAuthed ? (
        <div className="auth-footer-row">
          <button
            type="button"
            className="btn danger-outline"
            disabled={busy}
            onClick={() =>
              void run(async () => {
                acceptSnapshot(await api.logoutPickleAccount(uuid));
                closeModal();
              })
            }
          >
            {t("退出登录")}
          </button>
        </div>
      ) : null}
    </div>
  );
}
