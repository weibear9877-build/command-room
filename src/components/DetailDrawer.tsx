import { useCallback, useEffect, useState } from "react";
import type { AccountRecord, GroupChatRecord, ManagerSnapshot } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  confirmAction,
  notifyInlineError,
  setModal,
  toggleDetailDrawer,
} from "../lib/store";
import {
  formatCookieExpiry,
  fpAccountRouteLabel,
  localizeAccountAlias,
  resolveAccountPresence,
  resolveQuotaState,
  supportsLightweightMode,
  usesNativeDirectStage,
} from "../lib/quota";
import { formatLocalDateTime } from "../lib/format";
import { formatAccountLaunchLangLabel } from "../lib/launchLang";
import { forceResyncCurrentFp } from "../lib/fp";
import { kickGroupMember } from "../lib/groupMembers";
import { QuotaCard, PresenceDot } from "./common";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";
import { clearUnread } from "../lib/store";

export function DetailDrawer({
  snapshot,
  account,
  group,
}: {
  snapshot: ManagerSnapshot;
  account?: AccountRecord;
  group?: GroupChatRecord;
}) {
  const [fp, setFp] = useState<{ seed: number; customSeed: boolean; detached: boolean; running: boolean } | null>(null);
  const [notice, setNotice] = useState("");

  const reloadFp = useCallback(() => {
    if (!account || snapshot.platform !== "windows") return;
    void api
      .getFpAccountState(account.uuid)
      .then((st) => setFp({ seed: st.seed, customSeed: st.customSeed, detached: st.detached, running: st.running }))
      .catch(() => {});
  }, [account, snapshot.platform]);

  useEffect(() => {
    setFp(null);
    setNotice("");
    reloadFp();
    const onResync = () => reloadFp();
    window.addEventListener("commandroom:fp-resync", onResync);
    return () => window.removeEventListener("commandroom:fp-resync", onResync);
  }, [reloadFp]);

  const flash = (msg: string) => {
    setNotice(msg);
    window.setTimeout(() => setNotice(""), 2000);
  };

  if (group) {
    const modeLabel =
      group.workflowMode === "commander"
        ? t("指挥官派活")
        : group.workflowMode === "review"
          ? t("串行交叉评审")
          : group.workflowMode === "a2a_relay"
            ? t("接力协同 (A2A)")
            : t("并行广播");
    return (
      <aside className="detail-drawer">
        <div className="drawer-head">
          <span>{t("详情信息")}</span>
          <button type="button" className="drawer-close" onClick={toggleDetailDrawer} title={t("收起详情")}>
            <Icon name="close" size={13} />
          </button>
        </div>
        <div className="drawer-body">
          <div className="drawer-card">
            <div className="drawer-title-row">
              <span className="drawer-name">{group.name}</span>
              <span className="tag group">{modeLabel}</span>
            </div>
            <div className="drawer-kv">
              <span>{t("成员数量")}</span>
              <strong>{t("{0} 个", group.members.length)}</strong>
            </div>
            <div className="drawer-kv">
              <span>{t("消息数量")}</span>
              <strong>{t("{0} 条", group.messages.length + (snapshot.historyStarts?.[`group:${group.id}`] ?? 0))}</strong>
            </div>
            <div className="drawer-kv">
              <span>{t("共享技能")}</span>
              <strong>{t("{0} 启用", group.sharedSkills.filter((s) => s.enabled).length)}</strong>
            </div>
          </div>
          <div className="drawer-section-title">{t("群成员 ({0})", group.members.length)}</div>
          <div className="drawer-member-list">
            {group.members.map((m) => {
              const acc = snapshot.accounts.find((a) => a.providerId === m.providerId && a.uuid === m.uuid);
              const prov = snapshot.providers.find((p) => p.id === m.providerId);
              const offline = acc ? acc.authState !== "authenticated" : false;
              return (
                <div key={`${m.providerId}:${m.uuid}`} className="drawer-member-row">
                  <span className="drawer-member-avatar">{acc ? Array.from(localizeAccountAlias(acc.alias))[0]?.toUpperCase() : "?"}</span>
                  <span className={`drawer-member-name${offline ? " offline" : ""}`}>{acc ? localizeAccountAlias(acc.alias) : m.uuid}</span>
                  {offline ? <span className="drawer-member-tag logout">{t("已退出")}</span> : null}
                  <span className="drawer-member-tag">{prov?.shortName ?? m.providerId}</span>
                  <button
                    type="button"
                    className="drawer-member-kick"
                    title={group.members.length <= 1 ? t("群聊至少需要保留 1 个成员") : t("移出该成员")}
                    aria-label={t("移出该成员")}
                    onClick={() => kickGroupMember(snapshot, group, m)}
                  >
                    ×
                  </button>
                </div>
              );
            })}
          </div>
          <div className="drawer-section-title">{t("群操作")}</div>
          <div className="drawer-actions">
            <button type="button" className="drawer-btn" onClick={() => void setModal({ kind: "group", group })}>
              {t("编辑群名与成员")}
            </button>
            <button
              type="button"
              className="drawer-btn"
              disabled={group.messages.length === 0}
              onClick={() =>
                confirmAction(t("清空群聊记录"), t("确定清空该群聊的全部消息记录吗？此操作不可恢复。"), t("清空"), true, () => {
                  void api.clearGroupMessages(group.id).then(acceptSnapshot).catch(notifyInlineError);
                })
              }
            >
              {t("清空群聊记录")}
            </button>
            <button
              type="button"
              className="drawer-btn danger"
              onClick={() =>
                confirmAction(t("删除群聊"), t("确定删除群聊「{0}」吗？群消息记录将一并删除。", group.name), t("删除"), true, () => {
                  void api
                    .deleteGroupChat(group.id)
                    .then((snap) => {
                      clearUnread("group", "", group.id);
                      acceptSnapshot(snap);
                    })
                    .catch(notifyInlineError);
                })
              }
            >
              {t("删除群聊")}
            </button>
          </div>
        </div>
      </aside>
    );
  }

  if (!account) {
    return (
      <aside className="detail-drawer">
        <div className="drawer-head">
          <span>{t("详情信息")}</span>
          <button type="button" className="drawer-close" onClick={toggleDetailDrawer}>
            <Icon name="close" size={13} />
          </button>
        </div>
        <div className="drawer-body">
          <div className="drawer-empty">{t("当前没有可查看的账号")}</div>
        </div>
      </aside>
    );
  }

  const provider = snapshot.providers.find((p) => p.id === account.providerId);
  const presence = resolveAccountPresence(snapshot, account);
  const quotaState = resolveQuotaState(account);
  const cookieExp = formatCookieExpiry(account, snapshot);
  const native = usesNativeDirectStage(account, snapshot.platform);
  const canSwitchMode = supportsLightweightMode(account, snapshot.platform);
  const routeText = fpAccountRouteLabel(snapshot, account);
  const pool = account.proxyPoolId ? (snapshot.proxyPools ?? []).find((p) => p.id === account.proxyPoolId) : undefined;
  const timezone = account.timezone || (pool?.timezone ?? "") || t("跟随系统");
  const langLabel = formatAccountLaunchLangLabel(
    account.launchLang,
    account.providerId,
    snapshot.settings.providerLaunchLang,
    Boolean(provider?.isCustom) || account.providerId.startsWith("custom-")
  );
  const isWindows = snapshot.platform === "windows";

  return (
    <aside className="detail-drawer">
      <div className="drawer-head">
        <span>{t("详情信息")}</span>
        <button type="button" className="drawer-close" onClick={toggleDetailDrawer} title={t("收起详情")}>
          <Icon name="close" size={13} />
        </button>
      </div>
      <div className="drawer-body">
        <div className="drawer-card">
          <div className="drawer-title-row">
            <span className="drawer-name" title={localizeAccountAlias(account.alias)}>
              {localizeAccountAlias(account.alias)}
            </span>
            <span className="tag">{provider?.shortName ?? account.providerId}</span>
          </div>
          <div className="drawer-kv">
            <span>{t("运行模式")}</span>
            <strong>{native ? t("协议会话") : t("网页隔离")}</strong>
          </div>
          <div className="drawer-kv">
            <span>{t("账号状态")}</span>
            <strong className={presence.state === "offline" || presence.state === "limited" ? "text-warn" : ""}>
              <PresenceDot state={presence.state} /> {presence.label}
              {presence.resetText ? ` · ${presence.resetText}` : ""}
            </strong>
          </div>
          {cookieExp ? (
            <div className="drawer-kv">
              <span>Cookie</span>
              <strong className={cookieExp.tone === "critical" || cookieExp.tone === "expired" ? "text-warn" : ""} title={cookieExp.tooltip}>
                {cookieExp.shortText}
              </strong>
            </div>
          ) : null}
          {account.createdAtMs ? (
            <div className="drawer-kv">
              <span>{t("添加时间")}</span>
              <strong>{formatLocalDateTime(account.createdAtMs)}</strong>
            </div>
          ) : null}
        </div>

        {account.quotaDetail ? (
          <>
            <div className="drawer-section-title">{t("额度与套餐")}</div>
            <div className="drawer-card">
              <QuotaCard detail={account.quotaDetail} status={quotaState.status} extraDepleted={quotaState.extraDepleted} />
            </div>
          </>
        ) : account.quotaText ? (
          <>
            <div className="drawer-section-title">{t("可用额度")}</div>
            <div className="drawer-card">
              <div className="drawer-kv">
                <span>{t("状态")}</span>
                <strong>{tBackend(account.quotaText)}</strong>
              </div>
            </div>
          </>
        ) : null}

        <div className="drawer-section-title">{t("网络与环境隔离")}</div>
        <div className="drawer-card">
          <div className="drawer-kv">
            <span>{t("代理路由")}</span>
            <strong title={routeText}>{routeText}</strong>
          </div>
          <div className="drawer-kv">
            <span>{t("时区")}</span>
            <strong>{timezone}</strong>
          </div>
          <div className="drawer-kv">
            <span>{t("语言")}</span>
            <strong>{langLabel}</strong>
          </div>
          {isWindows ? (
            <div className="drawer-kv">
              <span>{t("指纹种子")}</span>
              <strong>
                FP #{fp ? fp.seed : "…"}
                {fp?.customSeed ? ` · ${t("自定义")}` : ""}
                {fp?.running ? ` · ${t("运行中")}` : ""}
              </strong>
            </div>
          ) : null}
        </div>

        <div className="drawer-section-title">{t("账号操作")}</div>
        {notice ? <div className="drawer-notice">{notice}</div> : null}
        <div className="drawer-actions">
          <button type="button" className="drawer-btn" onClick={() => void setModal({ kind: "account", mode: "rename", providerId: account.providerId, account })}>
            {t("编辑账号（备注 / 代理 / 时区）")}
          </button>
          {canSwitchMode ? (
            <button
              type="button"
              className="drawer-btn"
              onClick={() => {
                const next = !native;
                void (async () => {
                  try {
                    // v33.0：协议 → 网页 由后端拉起一次独立原生窗口；前端不再补 ensure（防双拉）。
                    const snap = await api.setAccountLightweightChat(account.providerId, account.uuid, next);
                    acceptSnapshot(snap);
                    forceResyncCurrentFp();
                    requestAnimationFrame(() => forceResyncCurrentFp());
                  } catch (err) {
                    notifyInlineError(err);
                  }
                })();
              }}
            >
              {native ? t("切回网页模式") : t("切到协议模式")}
            </button>
          ) : null}
          <button
            type="button"
            className="drawer-btn"
            onClick={() =>
              void api
                .copyAccountCookie(account.providerId, account.uuid)
                .then(() => flash(t("已复制 Cookie")))
                .catch(notifyInlineError)
            }
          >
            {t("复制 Cookie")}
          </button>
          <button
            type="button"
            className="drawer-btn"
            onClick={() =>
              void api
                .reloadAccount(account.providerId, account.uuid)
                .then(acceptSnapshot)
                .catch(notifyInlineError)
            }
          >
            {t("刷新网页")}
          </button>
          {account.authState !== "authenticated" || presenceless(account) ? (
            <button
              type="button"
              className="drawer-btn"
              onClick={() => void setModal({ kind: "auth", providerId: account.providerId, uuid: account.uuid })}
            >
              {t("登录 / 重新授权")}
            </button>
          ) : null}
          {isWindows ? (
            <>
              <button
                type="button"
                className="drawer-btn"
                onClick={() =>
                  void api
                    .rotateFpSeed(account.providerId, account.uuid)
                    .then((seed) => {
                      reloadFp();
                      flash(t("已换新指纹：FP #{0}", seed));
                    })
                    .catch(notifyInlineError)
                }
              >
                {t("换新指纹")}
              </button>
              {!native ? (
                <>
                  <button
                    type="button"
                    className="drawer-btn"
                    onClick={() =>
                      void api
                        .ensureFpAccountRunning(account.providerId, account.uuid, true)
                        .then(() => reloadFp())
                        .catch(notifyInlineError)
                    }
                  >
                    {t("打开 / 置顶浏览器窗口")}
                  </button>
                  <button
                    type="button"
                    className="drawer-btn"
                    onClick={() =>
                      void api
                        .sleepFpAccount(account.uuid)
                        .then(() => reloadFp())
                        .catch(() => {})
                    }
                  >
                    {t("休眠释放")}
                  </button>
                </>
              ) : null}
            </>
          ) : null}
          <button
            type="button"
            className="drawer-btn"
            onClick={() =>
              void api
                .rotateAccountProxySession(account.providerId, account.uuid)
                .then(acceptSnapshot)
                .catch(notifyInlineError)
            }
          >
            {t("轮换代理会话")}
          </button>
          <button
            type="button"
            className="drawer-btn danger"
            onClick={() =>
              confirmAction(
                t("清除该账号数据"),
                t("将清除「{0}」在本机的 Cookie 与浏览器数据（保留账号条目、指纹种子与配置），确定继续？", localizeAccountAlias(account.alias)),
                t("清除数据"),
                true,
                () => void api.clearAccountData(account.providerId, account.uuid).then(acceptSnapshot).catch(notifyInlineError)
              )
            }
          >
            {t("清除该账号数据")}
          </button>
        </div>
      </div>
    </aside>
  );
}

function presenceless(acc: AccountRecord): boolean {
  return acc.authState === "logged_out";
}
