import React, { useCallback, useEffect, useRef, useState } from "react";
import type { AccountRecord, ProviderInfo } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, closeModal, setModal, useStore } from "../lib/store";
import { openExternalUrl } from "../lib/ipc";
import { Modal, Segmented, Spinner } from "./common";
import { PickleLogin } from "./PickleLogin";
import { t, tBackend } from "../i18n";

type XdTab = "qr" | "sms" | "cookie";

function XiaodouLogin({ acc, onError, isIos }: { acc: AccountRecord; onError: (msg: string) => void; isIos?: boolean }) {
  const [tab, setTab] = useState<XdTab>("qr");
  const [qr, setQr] = useState<{ token: string; qrDataUrl: string } | null>(null);
  const [qrState, setQrState] = useState<string>("");
  const [qrLoading, setQrLoading] = useState(false);
  const [mobile, setMobile] = useState("");
  const [code, setCode] = useState("");
  const [smsSent, setSmsSent] = useState(false);
  const [busy, setBusy] = useState(false);
  const [cookieDraft, setCookieDraft] = useState("");
  const pollRef = useRef<number | null>(null);
  const accUuid = acc.uuid;

  const stopPoll = useCallback(() => {
    if (pollRef.current) {
      window.clearInterval(pollRef.current);
      pollRef.current = null;
    }
  }, []);

  const startQr = useCallback(async () => {
    stopPoll();
    setQrLoading(true);
    setQrState("");
    try {
      const res = await api.startXiaodouQrLogin(accUuid);
      setQr({ token: res.token, qrDataUrl: res.qrDataUrl });
      pollRef.current = window.setInterval(async () => {
        try {
          const poll = await api.pollXiaodouQrLogin(accUuid, res.token);
          if (poll.status === "confirmed") {
            stopPoll();
            if (poll.snapshot) acceptSnapshot(poll.snapshot);
            closeModal();
            return;
          }
          setQrState(
            poll.status === "scanned"
              ? t("已扫码，请在手机上确认")
              : poll.status === "expired"
                ? t("二维码已过期，请刷新")
                : poll.status === "refused"
                  ? t("已取消登录")
                  : poll.status === "error"
                    ? poll.message || t("登录失败")
                    : t("请使用小豆 App 扫码登录")
          );
          if (poll.status === "expired" || poll.status === "error" || poll.status === "refused") stopPoll();
        } catch (err) {
          onError(String(err));
          stopPoll();
        }
      }, 2000);
    } catch (err) {
      onError(String(err));
    } finally {
      setQrLoading(false);
    }
  }, [accUuid, onError, stopPoll]);

  useEffect(() => {
    if (tab === "qr") void startQr();
    else stopPoll();
    return () => stopPoll();
  }, [tab, startQr, stopPoll]);

  return (
    <div className="auth-body">
      <Segmented
        ariaLabel={t("小豆登录方式")}
        value={tab}
        onChange={setTab}
        options={[
          { value: "qr", label: t("扫码登录") },
          { value: "sms", label: t("短信验证码") },
          { value: "cookie", label: t("导入 Cookie") },
        ]}
      />
      {tab === "qr" ? (
        <div className="xd-qr-box">
          {qr?.qrDataUrl ? <img src={qr.qrDataUrl} alt="" className="xd-qr-img" decoding="async" /> : <div className="xd-qr-ph">{qrLoading ? <Spinner /> : null}</div>}
          <div className="auth-hint">{qrState || t("请使用小豆 App 扫码登录")}</div>
          <button type="button" className="btn sm" onClick={() => void startQr()}>
            {t("刷新二维码")}
          </button>
        </div>
      ) : null}
      {tab === "sms" ? (
        <div className="auth-form">
          <input className="input" placeholder={t("手机号")} value={mobile} onChange={(ev) => setMobile(ev.target.value)} />
          <div className="auth-row">
            <input className="input" placeholder={t("短信验证码")} value={code} onChange={(ev) => setCode(ev.target.value)} />
            <button
              type="button"
              className="btn sm"
              disabled={busy || !mobile.trim()}
              onClick={() => {
                setBusy(true);
                void api
                  .sendXiaodouSmsCode(accUuid, mobile.trim())
                  .then((res) => {
                    setSmsSent(true);
                    if (res?.message) onError(String(res.message));
                  })
                  .catch((err) => onError(String(err)))
                  .finally(() => setBusy(false));
              }}
            >
              {smsSent ? t("重新发送") : t("发送验证码")}
            </button>
          </div>
          <button
            type="button"
            className="btn primary"
            disabled={busy || !mobile.trim() || !code.trim()}
            onClick={() => {
              setBusy(true);
              void api
                .loginXiaodouSmsCode(accUuid, mobile.trim(), code.trim())
                .then((snap) => {
                  acceptSnapshot(snap);
                  closeModal();
                })
                .catch((err) => onError(String(err)))
                .finally(() => setBusy(false));
            }}
          >
            {t("登录")}
          </button>
          {!isIos ? (
            <button
              type="button"
              className="btn sm"
              onClick={() => {
                void api
                  .openXiaodouSsoLogin(accUuid)
                  .then(acceptSnapshot)
                  .catch((err) => onError(String(err)));
              }}
            >
              {t("打开小豆官方认证窗口")}
            </button>
          ) : null}
        </div>
      ) : null}
      {tab === "cookie" ? (
        <div className="auth-form">
          <textarea
            className="textarea"
            rows={4}
            placeholder={t("粘贴小豆 Cookie（Header / JSON / Netscape 均可）")}
            value={cookieDraft}
            onChange={(ev) => setCookieDraft(ev.target.value)}
          />
          <button
            type="button"
            className="btn primary"
            disabled={busy || !cookieDraft.trim()}
            onClick={() => {
              setBusy(true);
              void api
                .importAccountCookies("xiaodou", accUuid, cookieDraft.trim())
                .then((snap) => {
                  acceptSnapshot(snap);
                  setCookieDraft("");
                  closeModal();
                })
                .catch((err) => onError(String(err)))
                .finally(() => setBusy(false));
            }}
          >
            {t("导入并登录")}
          </button>
        </div>
      ) : null}
    </div>
  );
}

export function AuthModal() {
  const modal = useStore((s) => s.modal);
  const snapshot = useStore((s) => s.snapshot);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [tokenDraft, setTokenDraft] = useState("");
  const [callbackDraft, setCallbackDraft] = useState("");
  const [cookieDraft, setCookieDraft] = useState("");

  useEffect(() => {
    setError("");
    setBusy(false);
    setTokenDraft("");
    setCallbackDraft("");
    setCookieDraft("");
  }, [modal.kind]);

  if (modal.kind !== "auth" || !snapshot) return null;
  const providerId = modal.providerId;
  const uuid = modal.uuid;
  const acc = snapshot.accounts.find((a) => a.providerId === providerId && a.uuid === uuid);
  const provider: ProviderInfo | undefined = snapshot.providers.find((p) => p.id === providerId);
  if (!acc) return null;
  const provShort = provider?.shortName ?? providerId;
  // v35：iOS 端纯协议单锁——不显示任何网页 / 浏览器授权入口。
  const isIos = snapshot.platform === "ios";
  const iosHint = isIos ? (
    <div className="auth-hint ios-protocol-hint">
      {t("iOS 版仅支持纯协议模式，请在电脑端指纹浏览器登录后同步；本页仅保留协议登录方式。")}
    </div>
  ) : null;
  const waiting =
    (providerId === "cue" && snapshot.cueBrowserWaitingUuid === uuid) ||
    (providerId === "hark" && snapshot.harkBrowserWaitingUuid === uuid) ||
    (providerId === "dot" && snapshot.dotBrowserWaitingUuid === uuid) ||
    (providerId === "gemini" && snapshot.geminiBrowserWaitingUuid === uuid) ||
    (providerId === "pickle" && snapshot.pickleBrowserWaitingUuid === uuid);

  const run = async (fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await fn();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const title = t("{0} 授权登录", provShort);

  let content: React.ReactNode = null;
  if (providerId === "cue") {
    content = (
      <div className="auth-body">
        {iosHint}
        <div className="auth-actions">
          {!isIos ? (
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.startCueBrowserLogin(uuid));
                })
              }
            >
              {t("打开独立指纹浏览器登录 Cue")}
            </button>
          ) : null}
          {waiting ? (
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.cancelCueBrowserWaiting(uuid));
                })
              }
            >
              {t("取消等待")}
            </button>
          ) : null}
          {!isIos ? (
            <button type="button" className="btn" onClick={() => void openExternalUrl("https://cue.im/login").catch(() => {})}>
              {t("系统浏览器打开登录页")}
            </button>
          ) : null}
        </div>
        <div className="auth-form">
          <div className="auth-label">{t("粘贴 Cue Token / 回调 URL / Cookie")}</div>
          <textarea
            className="textarea"
            rows={3}
            placeholder={t("粘贴 cue://...token=...、cue_session_id 或 Cookie JSON")}
            value={tokenDraft}
            disabled={busy}
            onChange={(ev) => setTokenDraft(ev.target.value)}
          />
          <button
            type="button"
            className="btn primary"
            disabled={busy || !tokenDraft.trim()}
            onClick={() =>
              void run(async () => {
                acceptSnapshot(await api.importCueTokenOrCookies(uuid, tokenDraft.trim()));
                setTokenDraft("");
                closeModal();
              })
            }
          >
            {t("验证并写入")}
          </button>
        </div>
        {acc.authState === "authenticated" ? (
          <div className="auth-footer-row">
            <button
              type="button"
              className="btn danger-outline"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.logoutCueAccount(uuid));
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
  } else if (providerId === "hark") {
    content = (
      <div className="auth-body">
        <div className="auth-actions">
          {!isIos ? (
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.reopenHarkBrowserLogin(uuid));
                })
              }
            >
              {t("打开独立指纹浏览器登录 Hark")}
            </button>
          ) : null}
          {waiting ? (
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.cancelHarkBrowserWaiting(uuid));
                })
              }
            >
              {t("取消等待")}
            </button>
          ) : null}
        </div>
        <div className="auth-hint">
          {isIos
            ? t("iOS 版仅支持纯协议模式，请在电脑端指纹浏览器登录 Hark 后通过同步导入登录态。")
            : t("登录完成后会自动回传 Cookie；若内核浏览器已弹出，请直接在其中完成登录。")}
        </div>
      </div>
    );
  } else if (providerId === "dot") {
    content = (
      <div className="auth-body">
        {iosHint}
        <div className="auth-actions">
          {!isIos ? (
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.startDotBrowserLogin(uuid));
                })
              }
            >
              {t("打开浏览器授权 Dot")}
            </button>
          ) : null}
          {waiting ? (
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.cancelDotBrowserLogin(uuid));
                })
              }
            >
              {t("取消等待")}
            </button>
          ) : null}
        </div>
        <div className="auth-form">
          <div className="auth-label">{t("粘贴回调 URL / OpenAI Token")}</div>
          <textarea
            className="textarea"
            rows={3}
            placeholder={t("粘贴 http://localhost:1455/auth/callback?code=... 或 Access Token")}
            value={callbackDraft}
            disabled={busy}
            onChange={(ev) => setCallbackDraft(ev.target.value)}
          />
          <button
            type="button"
            className="btn primary"
            disabled={busy || !callbackDraft.trim()}
            onClick={() =>
              void run(async () => {
                acceptSnapshot(await api.completeDotOauthCallback(uuid, callbackDraft.trim()));
                setCallbackDraft("");
                closeModal();
              })
            }
          >
            {t("验证并写入")}
          </button>
        </div>
        {acc.authState === "authenticated" ? (
          <div className="auth-footer-row">
            <button
              type="button"
              className="btn danger-outline"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.logoutDotAccount(uuid));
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
  } else if (providerId === "gemini") {
    content = (
      <div className="auth-body">
        {iosHint}
        <div className="auth-actions">
          {!isIos ? (
            <button
              type="button"
              className="btn primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.startGeminiBrowserLogin(uuid));
                })
              }
            >
              {t("打开浏览器登录 Gemini")}
            </button>
          ) : null}
          {waiting ? (
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  acceptSnapshot(await api.cancelGeminiBrowserLogin(uuid));
                })
              }
            >
              {t("取消等待")}
            </button>
          ) : null}
          {!isIos ? (
            <button type="button" className="btn" onClick={() => void openExternalUrl("https://gemini.google.com/app").catch(() => {})}>
              {t("系统浏览器打开 Gemini")}
            </button>
          ) : null}
        </div>
        <div className="auth-form">
          <div className="auth-label">{t("导入 Cookie（需含 __Secure-1PSID / __Secure-1PSIDTS）")}</div>
          <textarea
            className="textarea"
            rows={3}
            placeholder={t("粘贴包含 __Secure-1PSID / __Secure-1PSIDTS 的 Cookie（Header / Netscape / JSON）")}
            value={cookieDraft}
            disabled={busy}
            onChange={(ev) => setCookieDraft(ev.target.value)}
          />
          <button
            type="button"
            className="btn primary"
            disabled={busy || !cookieDraft.trim()}
            onClick={() =>
              void run(async () => {
                acceptSnapshot(await api.importAccountCookies("gemini", uuid, cookieDraft.trim()));
                setCookieDraft("");
                closeModal();
              })
            }
          >
            {t("验证并更新")}
          </button>
        </div>
      </div>
    );
  } else if (providerId === "xiaodou") {
    content = <XiaodouLogin acc={acc} onError={setError} isIos={isIos} />;
  } else if (providerId === "pickle") {
    content = <PickleLogin acc={acc} onError={setError} isIos={isIos} />;
  } else {
    content = (
      <div className="auth-body">
        <div className="auth-hint">
          {isIos
            ? t("iOS 版仅支持纯协议模式，请在电脑端指纹浏览器登录后同步。")
            : t("该平台请在右侧网页中直接登录，登录状态会自动同步。")}
        </div>
      </div>
    );
  }

  return (
    <Modal onClose={closeModal} width={480} className="auth-modal">
      <div className="modal-head">
        <div className="modal-title">
          <span className="modal-title-avatar">
            {acc.avatarUrl ? <img src={acc.avatarUrl} alt="" loading="lazy" decoding="async" /> : <span>{Array.from(acc.alias || "A")[0]?.toUpperCase()}</span>}
          </span>
          <span>{title}</span>
        </div>
        <button type="button" className="modal-x" onClick={closeModal} aria-label={t("关闭")}>
          ×
        </button>
      </div>
      <div className="modal-sub">{acc.alias}</div>
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
      {content}
      <div className="modal-foot">
        <button type="button" className="btn" onClick={closeModal}>
          {t("关闭")}
        </button>
        {providerId !== "xiaodou" && providerId !== "cue" && providerId !== "dot" && providerId !== "gemini" && providerId !== "hark" && providerId !== "pickle" ? (
          <button type="button" className="btn primary" onClick={() => void setModal({ kind: "none" })}>
            {t("完成")}
          </button>
        ) : null}
      </div>
    </Modal>
  );
}
