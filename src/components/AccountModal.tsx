import { useEffect, useMemo, useState } from "react";
import type { AccountRecord, ProxyTestResult } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, closeModal, confirmAction, useStore } from "../lib/store";
import { Modal, Segmented } from "./common";
import { t, tBackend } from "../i18n";

type ProxyMode = "direct" | "manual" | "pool";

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
  const [timezone, setTimezone] = useState(account?.timezone ?? "");
  const [rawCookies, setRawCookies] = useState("");
  const [importCookies, setImportCookies] = useState("");
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testRes, setTestRes] = useState<ProxyTestResult | null>(null);
  const [error, setError] = useState("");
  const [showCookieImport, setShowCookieImport] = useState(false);

  useEffect(() => {
    if (modal.kind !== "account") return;
    // refresh from latest snapshot when opening
    const acc = account ? snapshot?.accounts.find((a) => a.providerId === account.providerId && a.uuid === account.uuid) : undefined;
    if (acc) {
      setAlias(acc.alias);
      setProxyMode(acc.proxyPoolId ? "pool" : acc.proxyUrl ? "manual" : "direct");
      setProxyUrl(acc.proxyUrl ?? "");
      setPoolId(acc.proxyPoolId ?? "");
      setPoolNodeId(acc.proxyPoolNodeId ?? "");
      setTimezone(acc.timezone ?? "");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [modal.kind]);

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
      const common = {
        alias: alias.trim(),
        proxyUrl: proxyMode === "manual" ? proxyUrl.trim() : "",
        timezone: timezone.trim(),
        proxyPoolId: proxyMode === "pool" ? poolId || undefined : undefined,
        proxyPoolNodeId: proxyMode === "pool" ? poolNodeId || undefined : undefined,
      };
      if (creating) {
        const snap = await api.addAccount({
          providerId,
          alias: common.alias,
          proxyUrl: common.proxyUrl,
          timezone: common.timezone,
          rawCookies: rawCookies.trim() || undefined,
          proxyPoolId: common.proxyPoolId,
          proxyPoolNodeId: common.proxyPoolNodeId,
        });
        acceptSnapshot(snap);
      } else if (account) {
        const snap = await api.renameAccount({
          providerId: account.providerId,
          uuid: account.uuid,
          alias: common.alias,
          proxyUrl: common.proxyUrl,
          timezone: common.timezone,
          proxyPoolId: proxyMode === "pool" ? poolId ?? "" : "",
          proxyPoolNodeId: proxyMode === "pool" ? poolNodeId ?? "" : "",
        });
        acceptSnapshot(snap);
      }
      closeModal();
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

  return (
    <Modal onClose={closeModal} width={520} dismissable={!saving}>
      <div className="modal-head">
        <div className="modal-title">{creating ? t("新增 {0} 账号", provShort) : t("账号设置")}</div>
        <button type="button" className="modal-x" onClick={closeModal} disabled={saving} aria-label={t("关闭")}>
          ×
        </button>
      </div>
      {!creating && account ? <div className="modal-sub">{account.alias}</div> : null}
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
              onChange={(ev) => setProxyUrl(ev.target.value)}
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
              <select className="input select" value={poolNodeId} disabled={saving || !selectedPool} onChange={(ev) => setPoolNodeId(ev.target.value)}>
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

        <label className="field">
          <span className="field-label">{t("时区（选填，如 Asia/Shanghai）")}</span>
          <input className="input" placeholder={t("跟随代理或系统时区")} value={timezone} disabled={saving} onChange={(ev) => setTimezone(ev.target.value)} />
        </label>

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
        <button type="button" className="btn" onClick={closeModal} disabled={saving}>
          {t("取消")}
        </button>
        <button type="button" className="btn primary" onClick={() => void save()} disabled={saving}>
          {saving ? t("保存中…") : creating ? t("新增") : t("保存")}
        </button>
      </div>
    </Modal>
  );
}
