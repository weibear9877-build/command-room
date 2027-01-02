import { useCallback, useEffect, useMemo, useState } from "react";
import * as api from "../lib/ipc";
import type { MailAccount, MailSummary } from "../lib/ipc";
import { copyTextToClipboard } from "../lib/replyQuote";
import { IosSheet } from "./common";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";

function providerLabel(provider: string): string {
  if (provider === "outlook") return "Outlook";
  if (provider === "gmail") return "Gmail";
  if (provider === "custom") return "IMAP";
  return provider || "邮箱";
}

function formatMailTime(ms: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const targetStart = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const diffDays = Math.round((todayStart - targetStart) / 86_400_000);
  if (diffDays === 0) return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (diffDays === 1) return t("昨天");
  if (d.getFullYear() === now.getFullYear()) return t("{0}月{1}日", d.getMonth() + 1, d.getDate());
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

function mailSnippet(m: MailSummary): string {
  const body = (m.body ?? "").replace(/\s+/g, " ").trim();
  if (body) return body.slice(0, 80);
  return (m.subject ?? "").trim();
}

/**
 * V1.1.23（第 5 项）：iOS 内置纯协议隔离邮箱 —— 收拢在同一个邮箱会话窗口内（不跳多层页面）：
 * - 顶栏：‹ 返回 + 标题（协议 · Outlook/Gmail/IMAP）+ 同款 ↻ 同步（刷新收件并拉取电脑端同步令牌）+ 写信；
 * - 顶部分段胶囊：验证码 ｜ 收件箱 ｜ 发件箱；
 * - 验证码：大字胶囊 + 一键复制；收件箱 / 发件箱：苹果极简列表，点开在当前窗口内预览正文并支持回复；
 * - 写信：弹窗填写收件人 / 主题 / 正文，纯协议直接发送；零指纹浏览器。
 */
export function IosMailPane({
  account,
  onBack,
  onAccountsUpdated,
}: {
  account: MailAccount;
  onBack: () => void;
  onAccountsUpdated: (accounts: MailAccount[]) => void;
}) {
  const [messages, setMessages] = useState<MailSummary[]>([]);
  const [tab, setTab] = useState<"code" | "inbox" | "sent">("code");
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [openMsg, setOpenMsg] = useState<MailSummary | null>(null);
  const [compose, setCompose] = useState<{ to: string; subject: string; body: string; inReplyTo?: string } | null>(null);
  const [sending, setSending] = useState(false);
  const [pwdOpen, setPwdOpen] = useState(false);
  const [pwd, setPwd] = useState("");
  const [pwdBusy, setPwdBusy] = useState(false);

  const displayName = (account.alias || "").trim() || account.email || providerLabel(account.provider);

  const loadCached = useCallback(async () => {
    try {
      const r = await api.mailListMessages(account.id);
      setMessages(r.messages ?? []);
    } catch (err) {
      setError(String((err as Error)?.message ?? err));
    }
  }, [account.id]);

  useEffect(() => {
    setMessages([]);
    setError("");
    setNotice("");
    setOpenMsg(null);
    void loadCached();
  }, [loadCached]);

  const doRefresh = useCallback(async () => {
    if (refreshing) return;
    setRefreshing(true);
    setError("");
    setNotice("");
    let pullNote = "";
    try {
      const pull = await api.mailPullFromComputer();
      pullNote = pull?.message ?? "";
    } catch (err) {
      pullNote = String((err as Error)?.message ?? err);
    }
    try {
      const r = await api.mailRefresh(account.id, false);
      setMessages(r.messages ?? []);
      if (r.accounts) onAccountsUpdated(r.accounts);
      setNotice(r.newCount > 0 ? t("已刷新收件，新邮件 {0} 封", r.newCount) : t("已刷新收件，暂无新邮件"));
    } catch (err) {
      setError(String((err as Error)?.message ?? err));
      try {
        const list = await api.mailListAccounts();
        onAccountsUpdated(list.accounts ?? []);
      } catch {
        /* ignore */
      }
    } finally {
      if (pullNote) setNotice(pullNote);
      setRefreshing(false);
      setLoading(false);
    }
  }, [refreshing, account.id, onAccountsUpdated]);

  const copyCode = useCallback(async (code: string) => {
    const ok = await copyTextToClipboard(code);
    setNotice(ok ? t("已复制验证码：{0}", code) : t("复制失败，请长按验证码手动复制"));
  }, []);

  const openMessage = useCallback(
    (m: MailSummary) => {
      setOpenMsg(m);
      if (m.unread && (m.folder ?? "") !== "sent") {
        void api
          .mailMarkRead(account.id, m.uid)
          .then((r) => {
            setMessages(r.messages ?? []);
            setOpenMsg((cur) => (cur && cur.uid === m.uid ? { ...cur, unread: false } : cur));
          })
          .catch(() => {});
      }
    },
    [account.id]
  );

  const inbox = useMemo(
    () => messages.filter((m) => (m.folder ?? "") !== "sent").sort((a, b) => (b.dateMs || 0) - (a.dateMs || 0)),
    [messages]
  );
  const sent = useMemo(
    () => messages.filter((m) => (m.folder ?? "") === "sent").sort((a, b) => (b.dateMs || 0) - (a.dateMs || 0)),
    [messages]
  );
  const codeMails = useMemo(
    () => inbox.filter((m) => (m.code ?? "").trim().length > 0).sort((a, b) => (b.dateMs || 0) - (a.dateMs || 0)),
    [inbox]
  );
  const list = tab === "sent" ? sent : inbox;

  const sendCompose = useCallback(async () => {
    if (!compose || sending) return;
    const to = compose.to.trim();
    const body = compose.body.trim();
    if (!to || !to.includes("@")) {
      setError(t("请填写正确的收件人邮箱地址"));
      return;
    }
    if (!body) {
      setError(t("请填写正文"));
      return;
    }
    setSending(true);
    setError("");
    try {
      await api.mailSend({
        id: account.id,
        to,
        subject: compose.subject.trim(),
        body,
        inReplyTo: compose.inReplyTo,
      });
      setCompose(null);
      setNotice(t("邮件已发送"));
      void loadCached();
    } catch (err) {
      setError(String((err as Error)?.message ?? err));
    } finally {
      setSending(false);
    }
  }, [compose, sending, account.id, loadCached]);

  const connectPassword = useCallback(async () => {
    if (pwdBusy) return;
    const value = pwd.replace(/\s+/g, "");
    if (!value) {
      setError(t("请填写应用专用密码 / IMAP 密码"));
      return;
    }
    setPwdBusy(true);
    setError("");
    try {
      const r = await api.mailConnectAppPassword(account.id, value);
      if (r.accounts) onAccountsUpdated(r.accounts);
      setPwd("");
      setPwdOpen(false);
      setNotice(t("连接成功"));
      void doRefresh();
    } catch (err) {
      setError(String((err as Error)?.message ?? err));
    } finally {
      setPwdBusy(false);
    }
  }, [pwd, pwdBusy, account.id, onAccountsUpdated, doRefresh]);

  return (
    <div className="ios-mail-pane">
      <header className="pane-header ios-chat-header ios-mail-header">
        <button type="button" className="ios-chat-back" onClick={onBack} aria-label={t("返回")}>
          <Icon name="chevron-left" size={22} strokeWidth={2.4} />
          <span>{t("返回")}</span>
        </button>
        <div className="ios-chat-title">
          <div className="ios-chat-name">{displayName}</div>
          <div className="ios-chat-sub">
            {providerLabel(account.provider)} · {t("纯协议邮箱")}
            {account.email && account.email !== displayName ? ` · ${account.email}` : ""}
          </div>
        </div>
        <div className="ios-chat-actions">
          <button
            type="button"
            className={`ios-chat-sync${refreshing || loading ? " spinning" : ""}`}
            disabled={refreshing}
            onClick={() => void doRefresh()}
            aria-label={t("同步")}
            title={t("同步")}
          >
            <Icon name="refresh" size={19} strokeWidth={2.1} />
          </button>
          <button
            type="button"
            className="ios-mail-write"
            onClick={() => setCompose({ to: "", subject: "", body: "" })}
          >
            {t("写信")}
          </button>
        </div>
      </header>

      <div className="ios-mail-body">
        {account.lastError ? (
          <div className="ios-mail-banner error">
            <span>{tBackend(account.lastError)}</span>
            {account.provider !== "outlook" ? (
              <button type="button" className="mini-link" onClick={() => setPwdOpen(true)}>
                {t("填写密码 / 凭据")}
              </button>
            ) : null}
          </div>
        ) : null}
        {notice ? <div className="ios-mail-banner ok">{notice}</div> : null}
        {error ? <div className="ios-mail-banner error">{tBackend(error)}</div> : null}

        <div className="ios-mail-seg" role="tablist" aria-label={t("邮箱视图")}>
          {(
            [
              { key: "code", label: t("验证码"), count: codeMails.length },
              { key: "inbox", label: t("收件箱"), count: inbox.filter((m) => m.unread).length },
              { key: "sent", label: t("发件箱"), count: 0 },
            ] as const
          ).map((it) => (
            <button
              key={it.key}
              type="button"
              role="tab"
              aria-selected={tab === it.key}
              className={`ios-mail-seg-btn${tab === it.key ? " active" : ""}`}
              onClick={() => setTab(it.key)}
            >
              {it.label}
              {it.count > 0 ? <span className="ios-mail-seg-badge">{it.count > 99 ? "99+" : it.count}</span> : null}
            </button>
          ))}
        </div>

        {tab === "code" ? (
          codeMails.length === 0 ? (
            <div className="ios-msg-empty">
              <div>{t("暂无验证码邮件")}</div>
              <div className="ios-msg-empty-sub">
                {t("点右上角 ↻ 刷新收件；自动提取到的验证码会以大号胶囊显示在这里。")}
              </div>
            </div>
          ) : (
            <div className="ios-mail-list">
              {codeMails.map((m) => (
                <div key={`c-${m.uid}`} className="ios-mail-code-card">
                  <div className="ios-mail-code-head">
                    <span className="ios-mail-code-from">{m.from || m.fromAddr || t("未知发件人")}</span>
                    <span className="ios-mail-time">{formatMailTime(m.dateMs)}</span>
                  </div>
                  <div className="ios-mail-code-subject">{m.subject || t("（无主题）")}</div>
                  <div className="ios-mail-code-row">
                    <span className="ios-mail-code-big">{m.code}</span>
                    <button type="button" className="ios-mail-copy-btn" onClick={() => void copyCode(m.code)}>
                      {t("一键复制")}
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )
        ) : list.length === 0 ? (
          <div className="ios-msg-empty">
            <div>{loading ? t("正在读取…") : tab === "sent" ? t("发件箱暂无记录") : t("收件箱暂无邮件")}</div>
            <div className="ios-msg-empty-sub">{t("点右上角 ↻ 刷新收件并拉取电脑端同步令牌。")}</div>
          </div>
        ) : (
          <div className="ios-mail-list">
            {list.map((m) => (
              <button key={`${m.folder ?? "inbox"}-${m.uid}`} type="button" className="ios-mail-row" onClick={() => openMessage(m)}>
                {m.unread && (m.folder ?? "") !== "sent" ? <span className="ios-mail-unread" aria-label={t("未读")} /> : null}
                <div className="ios-mail-row-main">
                  <div className="ios-mail-row-top">
                    <span className="ios-mail-from">{tab === "sent" ? m.from || t("我") : m.from || m.fromAddr || t("未知发件人")}</span>
                    <span className="ios-mail-time">{formatMailTime(m.dateMs)}</span>
                  </div>
                  <div className="ios-mail-subject">{m.subject || t("（无主题）")}</div>
                  <div className="ios-mail-snippet">{mailSnippet(m)}</div>
                </div>
              </button>
            ))}
          </div>
        )}
      </div>

      {openMsg ? (
        <div className="ios-mail-drawer-scrim" onClick={() => setOpenMsg(null)}>
          <div className="ios-mail-drawer" role="dialog" aria-modal="true" onClick={(ev) => ev.stopPropagation()}>
            <div className="ios-mail-drawer-head">
              <div className="ios-mail-drawer-title">{openMsg.subject || t("（无主题）")}</div>
              <button type="button" className="ios-mail-drawer-close" onClick={() => setOpenMsg(null)} aria-label={t("关闭")}>
                <Icon name="close" size={16} strokeWidth={2.4} />
              </button>
            </div>
            <div className="ios-mail-drawer-meta">
              <span>{openMsg.from || openMsg.fromAddr || t("未知发件人")}</span>
              <span>{openMsg.dateText || formatMailTime(openMsg.dateMs)}</span>
            </div>
            {openMsg.code ? (
              <div className="ios-mail-drawer-code">
                <span className="ios-mail-code-big">{openMsg.code}</span>
                <button type="button" className="ios-mail-copy-btn" onClick={() => void copyCode(openMsg.code)}>
                  {t("一键复制")}
                </button>
              </div>
            ) : null}
            <div className="ios-mail-drawer-body">{openMsg.body || t("（正文为空）")}</div>
            <div className="ios-mail-drawer-actions">
              <button
                type="button"
                className="ios-mail-copy-btn"
                onClick={() => {
                  const target = openMsg;
                  setOpenMsg(null);
                  const subj = target.subject ?? "";
                  setCompose({
                    to: target.fromAddr || "",
                    subject: /^re:/i.test(subj) ? subj : `Re: ${subj}`,
                    body: "",
                    inReplyTo: target.messageId || undefined,
                  });
                }}
              >
                {t("回复")}
              </button>
              <button type="button" className="ios-mail-copy-btn ghost" onClick={() => setOpenMsg(null)}>
                {t("关闭")}
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {compose ? (
        <IosSheet onClose={() => setCompose(null)} busy={sending}>
          <div className="ios-sheet-title">{t("写信")}</div>
          <div className="ios-mail-form">
            <input
              className="ios-mail-input"
              type="email"
              inputMode="email"
              placeholder={t("收件人邮箱")}
              value={compose.to}
              onChange={(ev) => setCompose({ ...compose, to: ev.target.value })}
            />
            <input
              className="ios-mail-input"
              placeholder={t("主题")}
              value={compose.subject}
              onChange={(ev) => setCompose({ ...compose, subject: ev.target.value })}
            />
            <textarea
              className="ios-mail-textarea"
              rows={6}
              placeholder={t("正文")}
              value={compose.body}
              onChange={(ev) => setCompose({ ...compose, body: ev.target.value })}
            />
          </div>
          <button type="button" className="ios-sheet-btn primary" disabled={sending} onClick={() => void sendCompose()}>
            {sending ? t("发送中…") : t("发送")}
          </button>
          <button type="button" className="ios-sheet-btn cancel" disabled={sending} onClick={() => setCompose(null)}>
            {t("取消")}
          </button>
        </IosSheet>
      ) : null}

      {pwdOpen ? (
        <IosSheet onClose={() => setPwdOpen(false)} busy={pwdBusy}>
          <div className="ios-sheet-title">
            {account.provider === "custom" ? t("填写 IMAP 密码") : t("填写 Gmail 应用专用密码")}
          </div>
          <div className="ios-sheet-desc">
            {account.provider === "custom"
              ? t("纯协议连接 IMAP / SMTP，不打开任何网页或指纹浏览器。")
              : t("在 Google 账号安全设置里生成 16 位应用专用密码，纯协议登录 IMAP / SMTP，不打开任何网页。")}
          </div>
          <input
            className="ios-mail-input"
            type="password"
            autoComplete="off"
            placeholder={account.provider === "custom" ? t("IMAP / SMTP 密码") : t("16 位应用专用密码")}
            value={pwd}
            onChange={(ev) => setPwd(ev.target.value)}
          />
          <button type="button" className="ios-sheet-btn primary" disabled={pwdBusy} onClick={() => void connectPassword()}>
            {pwdBusy ? t("连接中…") : t("连接并测试")}
          </button>
          <button type="button" className="ios-sheet-btn cancel" disabled={pwdBusy} onClick={() => setPwdOpen(false)}>
            {t("取消")}
          </button>
        </IosSheet>
      ) : null}
    </div>
  );
}

/** V1.1.23（第 5 项）：添加纯协议邮箱账号面板（Gmail 应用专用密码 / 自定义 IMAP；Outlook 走电脑端同步令牌）。 */
export function IosMailAddSheet({
  onClose,
  onAdded,
}: {
  onClose: () => void;
  onAdded: (accounts: MailAccount[]) => void;
}) {
  const [provider, setProvider] = useState<"gmail" | "custom" | "outlook">("gmail");
  const [email, setEmail] = useState("");
  const [alias, setAlias] = useState("");
  const [password, setPassword] = useState("");
  const [imapHost, setImapHost] = useState("");
  const [imapPort, setImapPort] = useState("993");
  const [smtpHost, setSmtpHost] = useState("");
  const [smtpPort, setSmtpPort] = useState("465");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const submit = async () => {
    if (busy) return;
    const mail = email.trim();
    if (!mail || !mail.includes("@")) {
      setError(t("请填写完整的邮箱地址"));
      return;
    }
    setBusy(true);
    setError("");
    try {
      if (provider === "custom") {
        if (!imapHost.trim() || !smtpHost.trim()) {
          setError(t("请填写 IMAP 与 SMTP 服务器地址"));
          return;
        }
        const r = await api.mailAddCustomAccount({
          email: mail,
          alias: alias.trim(),
          imapHost: imapHost.trim(),
          imapPort: Number(imapPort) || 993,
          smtpHost: smtpHost.trim(),
          smtpPort: Number(smtpPort) || 465,
        });
        if (password.trim()) {
          try {
            const c = await api.mailConnectAppPassword(r.account.id, password);
            onAdded(c.accounts ?? r.accounts ?? []);
          } catch (err) {
            setError(String((err as Error)?.message ?? err));
            onAdded(r.accounts ?? []);
            return;
          }
        } else {
          onAdded(r.accounts ?? []);
        }
      } else if (provider === "gmail") {
        const pwd = password.replace(/\s+/g, "");
        if (!pwd) {
          setError(t("请填写 Gmail 16 位应用专用密码"));
          return;
        }
        const r = await api.mailAddAccount({
          provider: "gmail",
          email: mail,
          alias: alias.trim(),
          authKind: "password",
        });
        try {
          const c = await api.mailConnectAppPassword(r.account.id, pwd);
          onAdded(c.accounts ?? r.accounts ?? []);
        } catch (err) {
          setError(String((err as Error)?.message ?? err));
          onAdded(r.accounts ?? []);
          return;
        }
      } else {
        const r = await api.mailAddAccount({
          provider: "outlook",
          email: mail,
          alias: alias.trim(),
          authKind: "oauth",
        });
        onAdded(r.accounts ?? []);
      }
      onClose();
    } catch (err) {
      setError(String((err as Error)?.message ?? err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <IosSheet onClose={onClose} busy={busy}>
      <div className="ios-sheet-title">{t("添加邮箱账号")}</div>
      <div className="ios-sheet-desc">
        {t("纯协议读写，零指纹浏览器，不打开任何网页登录窗口。Outlook 请在电脑端登录后，到邮箱窗口点 ↻ 从电脑同步令牌。")}
      </div>
      <div className="ios-mail-form">
        <div className="ios-mail-provider-row">
          {(
            [
              { key: "gmail", label: "Gmail" },
              { key: "outlook", label: "Outlook" },
              { key: "custom", label: t("自定义 IMAP") },
            ] as const
          ).map((it) => (
            <button
              key={it.key}
              type="button"
              className={`ios-mail-provider-btn${provider === it.key ? " active" : ""}`}
              onClick={() => setProvider(it.key)}
            >
              {it.label}
            </button>
          ))}
        </div>
        <input className="ios-mail-input" type="email" inputMode="email" placeholder={t("邮箱地址")} value={email} onChange={(ev) => setEmail(ev.target.value)} />
        <input className="ios-mail-input" placeholder={t("备注名（选填）")} value={alias} onChange={(ev) => setAlias(ev.target.value)} />
        {provider === "custom" ? (
          <>
            <input className="ios-mail-input" placeholder={t("IMAP 服务器（如 imap.example.com）")} value={imapHost} onChange={(ev) => setImapHost(ev.target.value)} />
            <input className="ios-mail-input" inputMode="numeric" placeholder={t("IMAP 端口（默认 993）")} value={imapPort} onChange={(ev) => setImapPort(ev.target.value)} />
            <input className="ios-mail-input" placeholder={t("SMTP 服务器（如 smtp.example.com）")} value={smtpHost} onChange={(ev) => setSmtpHost(ev.target.value)} />
            <input className="ios-mail-input" inputMode="numeric" placeholder={t("SMTP 端口（默认 465）")} value={smtpPort} onChange={(ev) => setSmtpPort(ev.target.value)} />
            <input className="ios-mail-input" type="password" autoComplete="off" placeholder={t("邮箱密码 / 授权码")} value={password} onChange={(ev) => setPassword(ev.target.value)} />
          </>
        ) : null}
        {provider === "gmail" ? (
          <input
            className="ios-mail-input"
            type="password"
            autoComplete="off"
            placeholder={t("16 位应用专用密码")}
            value={password}
            onChange={(ev) => setPassword(ev.target.value)}
          />
        ) : null}
      </div>
      {error ? <div className="ios-mail-banner error">{tBackend(error)}</div> : null}
      <button type="button" className="ios-sheet-btn primary" disabled={busy} onClick={() => void submit()}>
        {busy ? t("处理中…") : provider === "outlook" ? t("保存账号（稍后从电脑同步令牌）") : t("添加并连接")}
      </button>
      <button type="button" className="ios-sheet-btn cancel" disabled={busy} onClick={onClose}>
        {t("取消")}
      </button>
    </IosSheet>
  );
}
