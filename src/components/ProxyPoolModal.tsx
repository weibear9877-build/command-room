import { useEffect, useMemo, useState } from "react";
import type { AccountKey, ProxyPool, ProxyPoolNodeTestResult, SubscriptionNode } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, confirmAction, notifyInlineError, useStore } from "../lib/store";
import { localizeAccountAlias } from "../lib/quota";
import { t, tBackend } from "../i18n";
import { Switch } from "./common";
import { Icon } from "./Icons";

interface PoolDraft {
  id: string | null;
  name: string;
  proxiesText: string;
  timezone: string;
  subUrl: string;
  subFilter: string;
  subNodes: SubscriptionNode[];
  selectedKeys: AccountKey[];
  bypassTun: boolean;
  dynamicRotating: boolean;
  enableIpv6: boolean;
}

function emptyDraft(): PoolDraft {
  return {
    id: null,
    name: "",
    proxiesText: "",
    timezone: "",
    subUrl: "",
    subFilter: "",
    subNodes: [],
    selectedKeys: [],
    bypassTun: true,
    dynamicRotating: false,
    enableIpv6: false,
  };
}

function draftFromPool(pool: ProxyPool, boundKeys: AccountKey[]): PoolDraft {
  return {
    id: pool.id,
    name: pool.name,
    proxiesText: pool.proxies.join("\n"),
    timezone: pool.timezone ?? "",
    subUrl: pool.subscriptionUrl ?? "",
    subFilter: pool.nodeFilter ?? "",
    subNodes: pool.subscriptionNodes ?? [],
    selectedKeys: boundKeys,
    bypassTun: pool.bypassTun !== false,
    dynamicRotating: Boolean(pool.dynamicRotating),
    enableIpv6: false,
  };
}

function parseFilterTerms(subFilter: string): string[] {
  return subFilter
    .split(/[|,，\s]+/)
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean);
}

export function ProxyPoolModal() {
  const snapshot = useStore((s) => s.snapshot);
  const pools = snapshot?.proxyPools ?? [];
  const [draft, setDraft] = useState<PoolDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [loadingSub, setLoadingSub] = useState(false);
  const [testing, setTesting] = useState<"raw" | "sub" | null>(null);
  const [testResults, setTestResults] = useState<ProxyPoolNodeTestResult[] | null>(null);
  const [subTestMap, setSubTestMap] = useState<Record<string, { ok: boolean; latencyMs: number; message: string }> | null>(null);
  const [error, setError] = useState("");
  const [subError, setSubError] = useState("");

  useEffect(() => {
    setDraft(null);
    setTestResults(null);
    setSubTestMap(null);
    setError("");
    setSubError("");
  }, [snapshot?.proxyPools?.length]);

  if (!snapshot) return null;

  const boundKeysByPool = (poolId: string): AccountKey[] =>
    snapshot.accounts.filter((a) => a.proxyPoolId === poolId).map((a) => ({ providerId: a.providerId, uuid: a.uuid }));

  const startEdit = (pool: ProxyPool | null) => {
    setError("");
    setSubError("");
    setTestResults(null);
    setSubTestMap(null);
    setDraft(pool ? draftFromPool(pool, boundKeysByPool(pool.id)) : emptyDraft());
  };

  const patch = (p: Partial<PoolDraft>) => setDraft((cur) => (cur ? { ...cur, ...p } : cur));

  const providerForTest = (keys: AccountKey[]): string => {
    const first = keys[0];
    if (first) return first.providerId;
    return snapshot.accounts[0]?.providerId ?? snapshot.providers[0]?.id ?? "cue";
  };

  const rawLines = (d: PoolDraft) =>
    d.proxiesText
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);

  const fetchSub = async () => {
    if (!draft || loadingSub) return;
    const source = draft.subUrl.trim();
    if (!source) {
      setSubError(t("请先输入订阅链接或分享节点内容"));
      return;
    }
    setLoadingSub(true);
    setSubError("");
    setError("");
    try {
      const fetched = await api.fetchSubscriptionNodes(source);
      const terms = parseFilterTerms(draft.subFilter);
      // v35.3：过滤词留空时默认全部勾选（去掉原先只勾前 40 个的截断）。
      const mapped = fetched.map((n) => ({
        ...n,
        enabled: terms.length > 0 ? terms.some((term) => n.name.toLowerCase().includes(term)) : true,
      }));
      patch({ subNodes: mapped });
      setSubTestMap(null);
    } catch (err) {
      setSubError(String(err));
    } finally {
      setLoadingSub(false);
    }
  };

  const importFile = async () => {
    if (!draft) return;
    try {
      const imported = await api.importProxyPoolNodesFile();
      if (!imported || imported.length === 0) return;
      const terms = parseFilterTerms(draft.subFilter);
      // v35.3：过滤词留空时默认全部勾选（去掉原先只勾前 40 个的截断）。
      const mapped = imported.map((n) => ({
        ...n,
        enabled: terms.length > 0 ? terms.some((term) => n.name.toLowerCase().includes(term)) : true,
      }));
      patch({ subNodes: mapped });
      setSubTestMap(null);
    } catch (err) {
      setSubError(String(err));
    }
  };

  const testNodes = async (tab: "raw" | "sub") => {
    if (!draft || testing) return;
    setError("");
    setSubError("");
    if (tab === "raw" && rawLines(draft).length === 0) {
      setError(t("请先输入至少一条代理地址"));
      return;
    }
    if (tab === "sub" && draft.subNodes.length === 0) {
      setSubError(t("请先拉取或导入订阅节点"));
      return;
    }
    setTesting(tab);
    try {
      if (tab === "sub") {
        setSubTestMap(null);
        const res = await api.testProxyPool({
          providerId: providerForTest(draft.selectedKeys),
          rawProxies: [],
          subscriptionNodes: draft.subNodes,
          bypassTun: draft.bypassTun,
          enableIpv6: draft.enableIpv6,
        });
        const map: Record<string, { ok: boolean; latencyMs: number; message: string }> = {};
        for (const r of res) {
          if (r.nodeId) map[r.nodeId] = { ok: r.ok, latencyMs: r.latencyMs, message: r.message };
        }
        setSubTestMap(map);
      } else {
        setTestResults(null);
        const res = await api.testProxyPool({
          providerId: providerForTest(draft.selectedKeys),
          rawProxies: rawLines(draft),
          subscriptionNodes: null,
          bypassTun: draft.bypassTun,
          enableIpv6: draft.enableIpv6,
        });
        setTestResults(res);
      }
    } catch (err) {
      if (tab === "sub") setSubError(String(err));
      else setError(String(err));
    } finally {
      setTesting(null);
    }
  };

  const save = async () => {
    if (!draft || saving) return;
    if (!draft.name.trim()) {
      setError(t("请输入代理池名称"));
      return;
    }
    setSaving(true);
    setError("");
    try {
      const snap = await api.saveProxyPool({
        id: draft.id,
        name: draft.name.trim(),
        rawProxies: rawLines(draft),
        timezone: draft.timezone.trim() || null,
        accountKeys: draft.selectedKeys,
        subscriptionUrl: draft.subUrl.trim() || null,
        nodeFilter: draft.subFilter.trim() || null,
        subscriptionNodes: draft.subNodes.length > 0 ? draft.subNodes : null,
        bypassTun: draft.bypassTun,
        dynamicRotating: draft.dynamicRotating,
        enableIpv6: draft.enableIpv6,
      });
      acceptSnapshot(snap);
      setDraft(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  const removePool = (poolId: string, name: string) => {
    confirmAction(t("删除代理池"), t("确定删除代理池「{0}」吗？绑定该代理池的账号会保留，但不再走该池的线路。", name), t("删除"), true, () => {
      void api
        .deleteProxyPool(poolId)
        .then((snap) => {
          acceptSnapshot(snap);
          setDraft(null);
        })
        .catch(notifyInlineError);
    });
  };

  // ---------- editor ----------
  if (draft) {
    const subEnabled = draft.subNodes.filter((n) => n.enabled).length;
    return (
      <div className="settings-pane pool-pane">
        <div className="pane-top-row">
          <button type="button" className="btn sm" onClick={() => setDraft(null)}>
            <Icon name="back" size={13} /> {t("返回代理池列表")}
          </button>
          <div className="pane-top-title">{draft.id ? t("编辑代理池") : t("新建代理池")}</div>
        </div>
        <div className="form-stack">
          <label className="field">
            <span className="field-label">{t("代理池名称")}</span>
            <input className="input" maxLength={48} placeholder={t("例如：日本住宅池")} value={draft.name} disabled={saving} onChange={(ev) => patch({ name: ev.target.value })} />
          </label>

          <div className="field">
            <span className="field-label">{t("手动节点（每行一条，支持 anytls:// socks5:// http:// 等）")}</span>
            <textarea
              className="textarea mono"
              rows={5}
              placeholder="anytls://user:pass@host:port#节点名"
              value={draft.proxiesText}
              disabled={saving}
              onChange={(ev) => patch({ proxiesText: ev.target.value })}
            />
            <div className="row-actions">
              <button type="button" className="btn sm" disabled={saving || testing !== null} onClick={() => void testNodes("raw")}>
                {testing === "raw" ? t("测速中…") : t("测试手动节点")}
              </button>
              <span className="field-hint">{t("多节点并发测速（并发 8、单节点 6 秒超时）")}</span>
            </div>
            {testResults && testResults.length > 0 ? (
              <div className="test-list">
                {testResults.map((r, i) => (
                  <div key={i} className={`test-item ${r.ok ? "ok" : "err"}`}>
                    <span className="test-item-name mono" title={r.proxy}>
                      {r.proxy.replace(/^[a-z0-9+]+:\/\//i, "").slice(0, 42)}
                    </span>
                    <span className="test-item-val">{r.ok ? `${r.latencyMs} ms` : r.message || t("超时")}</span>
                  </div>
                ))}
              </div>
            ) : null}
          </div>

          <div className="field">
            <span className="field-label">{t("订阅（订阅链接或分享节点内容）")}</span>
            <div className="row-input">
              <input className="input grow" placeholder="https://... 或 vless://... 订阅内容" value={draft.subUrl} disabled={saving} onChange={(ev) => patch({ subUrl: ev.target.value })} />
              <button type="button" className="btn sm" disabled={saving || loadingSub} onClick={() => void fetchSub()}>
                {loadingSub ? t("拉取中…") : t("拉取订阅")}
              </button>
            </div>
            <div className="row-input">
              <input className="input grow" placeholder={t("节点过滤关键词（空格或 | 分隔，留空默认全选）")} value={draft.subFilter} disabled={saving} onChange={(ev) => patch({ subFilter: ev.target.value })} />
              {snapshot.platform !== "ios" ? (
                <button type="button" className="btn sm" disabled={saving || loadingSub} onClick={() => void importFile()}>
                  {t("导入文件")}
                </button>
              ) : null}
            </div>
            {subError ? <div className="inline-error">{tBackend(subError)}</div> : null}
            {draft.subNodes.length > 0 ? (
              <>
                <div className="row-actions">
                  <span className="field-hint">{t("共 {0} 个节点，已启用 {1} 个", draft.subNodes.length, subEnabled)}</span>
                  {/* v35.4（M10）：明确提示运行时上限，避免用户误以为启用数量不受限 */}
                  <span className="field-hint pool-cap-hint">{t("单池运行时最多同时启用前 64 个节点")}</span>
                  {/* v35.3：统计文字紧右边新增「全选 / 全不选」一键按钮 */}
                  <button
                    type="button"
                    className="btn sm"
                    disabled={saving || testing !== null}
                    onClick={() => patch({ subNodes: draft.subNodes.map((n) => ({ ...n, enabled: true })) })}
                  >
                    {t("全选")}
                  </button>
                  <button
                    type="button"
                    className="btn sm"
                    disabled={saving || testing !== null}
                    onClick={() => patch({ subNodes: draft.subNodes.map((n) => ({ ...n, enabled: false })) })}
                  >
                    {t("全不选")}
                  </button>
                  <button
                    type="button"
                    className="btn sm"
                    disabled={saving || testing !== null}
                    onClick={() => {
                      const terms = parseFilterTerms(draft.subFilter);
                      patch({
                        subNodes: draft.subNodes.map((n) => ({
                          ...n,
                          enabled: terms.length > 0 ? terms.some((term) => n.name.toLowerCase().includes(term)) : true,
                        })),
                      });
                    }}
                  >
                    {t("按过滤词重选")}
                  </button>
                  <button type="button" className="btn sm" disabled={saving || testing !== null} onClick={() => void testNodes("sub")}>
                    {testing === "sub" ? t("测速中…") : t("测试订阅节点")}
                  </button>
                </div>
                <div className="sub-node-list">
                  {draft.subNodes.map((n) => {
                    const tr = subTestMap?.[n.id];
                    return (
                      <label key={n.id} className={`sub-node-row ${n.enabled ? "on" : ""}`}>
                        <input
                          type="checkbox"
                          checked={n.enabled}
                          disabled={saving}
                          onChange={(ev) =>
                            patch({ subNodes: draft.subNodes.map((x) => (x.id === n.id ? { ...x, enabled: ev.target.checked } : x)) })
                          }
                        />
                        <span className="sub-node-name" title={n.name}>
                          {n.name}
                        </span>
                        <span className="sub-node-meta">{n.protocol}</span>
                        {tr ? <span className={`test-item-val ${tr.ok ? "ok" : "err"}`}>{tr.ok ? `${tr.latencyMs} ms` : tr.message || t("超时")}</span> : null}
                      </label>
                    );
                  })}
                </div>
              </>
            ) : null}
          </div>

          <div className="field-row">
            <label className="field grow">
              <span className="field-label">{t("时区（选填）")}</span>
              <input className="input" placeholder={t("跟随系统，如 Asia/Tokyo")} value={draft.timezone} disabled={saving} onChange={(ev) => patch({ timezone: ev.target.value })} />
            </label>
          </div>

          <div className="field">
            <span className="field-label">{t("绑定账号（选中账号将使用该代理池线路）")}</span>
            <div className="member-picker">
              {snapshot.accounts.length === 0 ? <div className="pick-empty">{t("暂无账号")}</div> : null}
              {snapshot.accounts.map((acc) => {
                const on = draft.selectedKeys.some((k) => k.providerId === acc.providerId && k.uuid === acc.uuid);
                const prov = snapshot.providers.find((p) => p.id === acc.providerId);
                return (
                  <button
                    key={`${acc.providerId}:${acc.uuid}`}
                    type="button"
                    className={`member-pick-row ${on ? "on" : ""}`}
                    onClick={() =>
                      patch({
                        selectedKeys: on
                          ? draft.selectedKeys.filter((k) => !(k.providerId === acc.providerId && k.uuid === acc.uuid))
                          : [...draft.selectedKeys, { providerId: acc.providerId, uuid: acc.uuid }],
                      })
                    }
                  >
                    <span className={`sb-check ${on ? "checked" : ""}`}>{on ? "✓" : ""}</span>
                    <span className="member-pick-name">{localizeAccountAlias(acc.alias)}</span>
                    <span className="member-pick-tag">{prov?.shortName ?? acc.providerId}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="switch-rows">
            <label className="switch-row">
              <span>{t("绕过 TUN 直连（国内/本地流量不走代理）")}</span>
              <Switch checked={draft.bypassTun} onChange={(v) => patch({ bypassTun: v })} disabled={saving} />
            </label>
            <label className="switch-row">
              <span>{t("动态轮换出口（每次请求随机节点）")}</span>
              <Switch checked={draft.dynamicRotating} onChange={(v) => patch({ dynamicRotating: v })} disabled={saving} />
            </label>
            <label className="switch-row">
              <span>{t("启用 IPv6")}</span>
              <Switch checked={draft.enableIpv6} onChange={(v) => patch({ enableIpv6: v })} disabled={saving} />
            </label>
          </div>
        </div>
        {error ? <div className="inline-error">{tBackend(error)}</div> : null}
        <div className="pane-foot">
          {draft.id ? (
            <button type="button" className="btn danger-outline" disabled={saving} onClick={() => removePool(draft.id!, draft.name)}>
              {t("删除此代理池")}
            </button>
          ) : (
            <span />
          )}
          <div className="pane-foot-right">
            <button type="button" className="btn" disabled={saving} onClick={() => setDraft(null)}>
              {t("取消")}
            </button>
            <button type="button" className="btn primary" disabled={saving} onClick={() => void save()}>
              {saving ? t("保存中…") : t("保存")}
            </button>
          </div>
        </div>
      </div>
    );
  }

  // ---------- list ----------
  const boundCount = (poolId: string) => snapshot.accounts.filter((a) => a.proxyPoolId === poolId).length;
  const standalone = snapshot.accounts.filter((a) => !a.proxyPoolId && a.proxyUrl);

  return (
    <div className="settings-pane pool-pane">
      <div className="pane-top-row">
        <div>
          <div className="pane-top-title">{snapshot.platform === "ios" ? t("代理池") : t("全局代理池")}</div>
          <div className="pane-desc">{t("共 {0} 个代理池 · 自动健康检查与轮询隔离", pools.length)}</div>
        </div>
        <button type="button" className="btn primary" onClick={() => startEdit(null)}>
          {t("＋ 新建代理池")}
        </button>
      </div>
      {pools.length === 0 ? (
        <div className="card card-empty">{t("尚未创建代理池，点「新建代理池」添加订阅或手动节点。")}</div>
      ) : (
        <div className="pool-list">
          {pools.map((pool) => {
            const subCount = (pool.subscriptionNodes ?? []).filter((n) => n.enabled !== false).length;
            const total = pool.proxies.length + subCount;
            return (
              <div key={pool.id} className="pool-card">
                <div className="pool-card-main">
                  <div className="pool-card-top">
                    <span className="pool-name">{pool.name}</span>
                    <span className="badge">{t("{0} 节点", total)}{subCount > 0 ? t(" · 含订阅") : ""}</span>
                  </div>
                  <div className="pool-meta">
                    <span>{t("时区：{0}", pool.timezone || t("跟随系统"))}</span>
                    <span>{t("已绑 {0} 账号", boundCount(pool.id))}</span>
                    {pool.dynamicRotating ? <span>{t("动态轮换")}</span> : null}
                  </div>
                </div>
                <div className="pool-card-actions">
                  <button type="button" className="btn sm" onClick={() => startEdit(pool)}>
                    {t("编辑")}
                  </button>
                  <button type="button" className="btn sm danger-outline" onClick={() => removePool(pool.id, pool.name)}>
                    {t("删除")}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
      {standalone.length > 0 ? (
        <>
          <div className="section-title">{t("独立代理账号 ({0})", standalone.length)}</div>
          <div className="card">
            {standalone.map((a) => (
              <div key={`${a.providerId}:${a.uuid}`} className="standalone-row">
                <span className="standalone-name">{localizeAccountAlias(a.alias)}</span>
                <span className="standalone-proxy mono">{a.proxyUrl}</span>
              </div>
            ))}
          </div>
        </>
      ) : null}
    </div>
  );
}

export { useMemo };
