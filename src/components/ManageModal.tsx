import { useMemo, useState } from "react";
import type { CustomProviderRecord, ProviderInfo } from "../types";
import * as api from "../lib/ipc";
import {
  acceptSnapshot,
  closeModal,
  notifyInlineError,
  restoreAllHiddenProviders,
  setModal,
  setProviderHidden,
  useStore,
} from "../lib/store";
import { localizeAccountAlias } from "../lib/quota";
import { Modal, ProviderLogo, Segmented } from "./common";
import { LaunchLangField } from "./LaunchLangField";
import { effectiveProviderLaunchLang } from "../lib/launchLang";
import { Icon } from "./Icons";
import { t, tBackend } from "../i18n";

type EditingDraft = {
  providerId: string;
  /** v35.4：内置平台只能只读查看站点信息，仅「浏览器启动语言」可改；自定义平台保持可编辑。 */
  builtin: boolean;
  name: string;
  shortName: string;
  entryUrl: string;
  allowedHosts: string;
  /** v35.5：统一五档语言（system / proxy / en-US / ja-JP / 手填 BCP-47 语言码）。 */
  launchLang: string;
  /** v36.1：平台级「浏览器环境」只保留 desktop（默认，指纹参数零改动）/ mobile 开关；
   *  手机型号、预设与参数统一在「设置 → 手机指纹内核」集中管理。 */
  envMode: "desktop" | "mobile";
};

/** v36.1：平台级「浏览器环境」只读开关本身（手机参数在「设置 → 手机指纹内核」）。 */
function envDraftFromSnapshot(
  providerId: string,
  map: Record<string, import("../types").BrowserEnvConfig> | undefined
): Pick<EditingDraft, "envMode"> {
  const cfg = map?.[providerId] ?? map?.[providerId.toLowerCase()];
  return { envMode: cfg?.mode === "mobile" ? "mobile" : "desktop" };
}

// v35.5：每平台「语言」五档（跟随系统 / 跟随代理 / 英文 / 日文 / 手填）——默认：AI 协议平台
// （cue/hark/muse/dot/gemini）英文 en-US，其他平台（outlook / 自定义平台 / xiaodou 等）跟随系统；
// 手动切换的结果保存在 snapshot.settings.providerLaunchLang（见 lib/launchLang.ts）。
function effectiveLaunchLang(
  providerId: string,
  isCustom: boolean,
  map: Record<string, string> | undefined
): string {
  return effectiveProviderLaunchLang(providerId, isCustom, map);
}

function isCustomProvider(p: ProviderInfo): boolean {
  return Boolean(p.isCustom) || p.id.startsWith("custom-");
}

function splitHosts(raw: string): string[] {
  return raw
    .split(/[\s,，;；]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/**
 * v35.1：「+」号菜单 →「管理账号与平台」。
 * - 按平台 / 批量勾选删除账号（复用后端 remove_account，逐个确认防误删）；
 * - 编辑 / 删除自定义平台（例如清理重复添加的自定义网站 momo）；
 * - 勾选隐藏 / 恢复不常用的内置平台（持久化到 localStorage hiddenProviders，左栏列表与 + 号新增菜单过滤隐藏）。
 */
export function ManageModal() {
  const snapshot = useStore((s) => s.snapshot);
  const hiddenProviders = useStore((s) => s.hiddenProviders);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [editing, setEditing] = useState<EditingDraft | null>(null);
  const [editBusy, setEditBusy] = useState(false);
  // 弹窗内确认条（替代全局 confirmAction：确认后仍留在「管理账号与平台」里，方便连续清理多个账号 / 平台）
  const [confirm, setConfirm] = useState<{
    title: string;
    message: string;
    confirmLabel: string;
    danger?: boolean;
    run: () => void;
  } | null>(null);

  const providers = useMemo(() => {
    if (!snapshot) return [] as ProviderInfo[];
    const list = snapshot.providers.filter((p) => p.enabled !== false);
    const have = new Set(list.map((p) => p.id));
    for (const rec of snapshot.customProviders ?? []) {
      if (have.has(rec.id)) continue;
      list.push({
        id: rec.id,
        name: rec.name,
        shortName: rec.shortName || rec.name,
        enabled: true,
        statusText: "自定义站点",
        entryUrl: rec.entryUrl,
        homepageUrl: rec.entryUrl,
        callbackOrigins: [],
        verifiedMethods: ["email", "cookie"],
        isCustom: true,
      });
    }
    return list;
  }, [snapshot]);

  if (!snapshot) return null;

  const accountsOf = (providerId: string) => snapshot.accounts.filter((a) => a.providerId === providerId);
  const keyOf = (providerId: string, uuid: string) => `${providerId}:${uuid}`;
  const allCheckedKeys = Array.from(checked);
  const checkedAccounts = allCheckedKeys
    .map((k) => {
      const idx = k.indexOf(":");
      if (idx <= 0) return null;
      const providerId = k.slice(0, idx);
      const uuid = k.slice(idx + 1);
      return snapshot.accounts.find((a) => a.providerId === providerId && a.uuid === uuid) ?? null;
    })
    .filter((a): a is NonNullable<typeof a> => Boolean(a));

  const toggleOne = (providerId: string, uuid: string) => {
    const key = keyOf(providerId, uuid);
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const togglePlatform = (providerId: string) => {
    const keys = accountsOf(providerId).map((a) => keyOf(providerId, a.uuid));
    setChecked((prev) => {
      const next = new Set(prev);
      const allOn = keys.length > 0 && keys.every((k) => next.has(k));
      for (const k of keys) {
        if (allOn) next.delete(k);
        else next.add(k);
      }
      return next;
    });
  };

  const removeOne = (providerId: string, uuid: string, alias: string) => {
    if (busy) return;
    setConfirm({
      title: t("移除账号"),
      message: t("确定移除「{0}」吗？只会从 Helm 移除该账号，不会删除远端平台账号，且无法撤销。", alias),
      confirmLabel: t("移除"),
      danger: true,
      run: () => {
        void (async () => {
          setBusy(true);
          setError("");
          try {
            acceptSnapshot(await api.removeAccount(providerId, uuid));
            setChecked((prev) => {
              const next = new Set(prev);
              next.delete(keyOf(providerId, uuid));
              return next;
            });
          } catch (err) {
            setError(String(err));
            notifyInlineError(err);
          } finally {
            setBusy(false);
          }
        })();
      },
    });
  };

  const removeSelected = () => {
    if (busy || checkedAccounts.length === 0) return;
    const targets = checkedAccounts.map((a) => ({ providerId: a.providerId, uuid: a.uuid }));
    setConfirm({
      title: t("批量删除账号"),
      message: t(
        "确定移除选中的 {0} 个账号吗？只会从 Helm 移除，不会删除远端平台账号，且无法撤销。",
        targets.length
      ),
      confirmLabel: t("移除 {0} 个账号", targets.length),
      danger: true,
      run: () => {
        void (async () => {
          setBusy(true);
          setError("");
          try {
            for (const target of targets) {
              const snap = await api.removeAccount(target.providerId, target.uuid);
              acceptSnapshot(snap);
              setChecked((prev) => {
                const next = new Set(prev);
                next.delete(keyOf(target.providerId, target.uuid));
                return next;
              });
            }
          } catch (err) {
            setError(String(err));
            notifyInlineError(err);
          } finally {
            setBusy(false);
          }
        })();
      },
    });
  };

  const startEdit = (rec: CustomProviderRecord) => {
    setError("");
    setEditing({
      providerId: rec.id,
      builtin: false,
      name: rec.name,
      shortName: rec.shortName ?? "",
      entryUrl: rec.entryUrl,
      allowedHosts: (rec.allowedHosts ?? []).join(", "),
      launchLang: effectiveLaunchLang(rec.id, true, snapshot?.settings.providerLaunchLang),
      ...envDraftFromSnapshot(rec.id, snapshot?.settings.providerBrowserEnv),
    });
  };

  // v35.4：内置平台也提供「编辑」——站点名称 / 短名称 / 入口地址 / 允许域名只读展示，仅可改「浏览器启动语言」。
  const startEditBuiltin = (p: ProviderInfo) => {
    setError("");
    setEditing({
      providerId: p.id,
      builtin: true,
      name: p.name,
      shortName: p.shortName ?? "",
      entryUrl: p.entryUrl ?? "",
      allowedHosts: (p.allowedHosts ?? []).join(", "),
      launchLang: effectiveLaunchLang(p.id, false, snapshot?.settings.providerLaunchLang),
      ...envDraftFromSnapshot(p.id, snapshot?.settings.providerBrowserEnv),
    });
  };

  const saveEdit = async () => {
    if (!editing || editBusy) return;
    setEditBusy(true);
    setError("");
    try {
      const envConfig = () => ({ mode: editing.envMode === "mobile" ? ("mobile" as const) : ("desktop" as const) });
      if (editing.builtin) {
        // 内置平台只保存「浏览器启动语言」与「浏览器环境」，站点信息只读不改。
        const snap = await api.setProviderLaunchLang(editing.providerId, editing.launchLang);
        acceptSnapshot(snap);
        acceptSnapshot(await api.setProviderBrowserEnv(editing.providerId, envConfig()));
      } else {
        const snap = await api.updateCustomProvider({
          providerId: editing.providerId,
          name: editing.name.trim(),
          shortName: editing.shortName.trim() || null,
          entryUrl: editing.entryUrl.trim(),
          allowedHosts: splitHosts(editing.allowedHosts),
          launchLang: editing.launchLang,
        });
        acceptSnapshot(snap);
        acceptSnapshot(await api.setProviderBrowserEnv(editing.providerId, envConfig()));
      }
      setEditing(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setEditBusy(false);
    }
  };

  const deleteCustom = (rec: CustomProviderRecord) => {
    if (busy) return;
    const count = accountsOf(rec.id).length;
    setConfirm({
      title: t("删除自定义平台"),
      message: t(
        "确定删除自定义平台「{0}」吗？会同时移除该平台下的 {1} 个账号条目（仅从 Helm 本机移除，不会删除远端网站账号），且无法撤销。",
        rec.name,
        count
      ),
      confirmLabel: t("删除平台"),
      danger: true,
      run: () => {
        void (async () => {
          setBusy(true);
          setError("");
          try {
            const snap = await api.deleteCustomProvider(rec.id);
            acceptSnapshot(snap);
            setEditing((cur) => (cur && cur.providerId === rec.id ? null : cur));
            setChecked((prev) => {
              const next = new Set<string>();
              for (const k of prev) if (!k.startsWith(`${rec.id}:`)) next.add(k);
              return next;
            });
          } catch (err) {
            setError(String(err));
            notifyInlineError(err);
          } finally {
            setBusy(false);
          }
        })();
      },
    });
  };

  const customRecs: CustomProviderRecord[] = snapshot.customProviders ?? [];
  const customById = new Map(customRecs.map((r) => [r.id, r]));
  const anyHidden = Object.keys(hiddenProviders).length > 0;

  return (
    <Modal
      onClose={() => {
        if (!busy && !editBusy) closeModal();
      }}
      width={640}
      dismissable={!busy && !editBusy}
    >
      <div className="modal-head">
        <div className="modal-title">{t("管理账号与平台")}</div>
        <button type="button" className="modal-x" onClick={closeModal} disabled={busy || editBusy} aria-label={t("关闭")}>
          ×
        </button>
      </div>
      <div className="modal-body manage-body">
        {error ? <div className="inline-error">{tBackend(error)}</div> : null}
        <div className="manage-note">
          {t("隐藏平台只会从左侧列表与「+」新增菜单里收起（账号与数据完整保留），随时可在这里点「恢复显示」。")}
        </div>

        <div className="manage-toolbar">
          <span className="manage-count">{t("已选 {0} 个账号", checkedAccounts.length)}</span>
          <div className="manage-toolbar-links">
            <button
              type="button"
              className="link-btn"
              onClick={() => setChecked(new Set(snapshot.accounts.map((a) => keyOf(a.providerId, a.uuid))))}
            >
              {t("全选全部账号")}
            </button>
            <button type="button" className="link-btn" onClick={() => setChecked(new Set())}>
              {t("取消选择")}
            </button>
            {/* v35.2：顶部工具栏「新增自定义平台」——打开统一的新增表单弹窗（CustomProviderModal） */}
            <button
              type="button"
              className="btn sm"
              disabled={busy || editBusy}
              onClick={() => setModal({ kind: "customProvider" })}
            >
              <Icon name="plus" size={12} /> {t("新增自定义平台")}
            </button>
            <button
              type="button"
              className="btn sm danger"
              disabled={busy || checkedAccounts.length === 0}
              onClick={removeSelected}
            >
              {t("删除所选账号")}
            </button>
          </div>
        </div>

        <div className="manage-list">
          {providers.map((p) => {
            const accs = accountsOf(p.id);
            const custom = isCustomProvider(p);
            const rec = custom ? customById.get(p.id) : undefined;
            const hidden = Boolean(hiddenProviders[p.id]);
            const keys = accs.map((a) => keyOf(p.id, a.uuid));
            const platformAllOn = keys.length > 0 && keys.every((k) => checked.has(k));
            const platformSomeOn = keys.some((k) => checked.has(k));
            const isEditing = editing?.providerId === p.id;
            return (
              <div key={p.id} className={`manage-platform ${hidden ? "is-hidden" : ""}`}>
                <div className="manage-platform-head">
                  <label className="manage-check-all" title={t("全选本平台账号")}>
                    <input
                      type="checkbox"
                      checked={platformAllOn}
                      ref={(el) => {
                        if (el) el.indeterminate = platformSomeOn && !platformAllOn;
                      }}
                      disabled={accs.length === 0 || busy}
                      onChange={() => togglePlatform(p.id)}
                    />
                  </label>
                  <ProviderLogo provider={p} size={18} />
                  <span className="manage-platform-name" title={p.name}>
                    {p.name}
                  </span>
                  <span className="manage-platform-short">{p.shortName}</span>
                  {custom ? <span className="tag">{t("自定义平台")}</span> : null}
                  {hidden ? <span className="pill-pill warn">{t("已隐藏")}</span> : null}
                  <span className="manage-platform-count">{t("{0} 个账号", accs.length)}</span>
                  <span className="manage-platform-ops">
                    {custom ? (
                      <>
                        <button
                          type="button"
                          className="btn sm"
                          disabled={busy || editBusy}
                          onClick={() => (isEditing ? setEditing(null) : rec ? startEdit(rec) : undefined)}
                        >
                          <Icon name="edit" size={12} /> {t("编辑")}
                        </button>
                        <button
                          type="button"
                          className="btn sm danger-outline"
                          disabled={busy || editBusy}
                          onClick={() => (rec ? deleteCustom(rec) : undefined)}
                        >
                          <Icon name="trash" size={12} /> {t("删除平台")}
                        </button>
                      </>
                    ) : (
                      <>
                        <button
                          type="button"
                          className="btn sm"
                          disabled={busy || editBusy}
                          onClick={() => (isEditing ? setEditing(null) : startEditBuiltin(p))}
                        >
                          <Icon name="edit" size={12} /> {t("编辑")}
                        </button>
                        <button
                          type="button"
                          className="btn sm"
                          disabled={busy}
                          onClick={() => setProviderHidden(p.id, !hidden)}
                        >
                          {hidden ? t("恢复显示") : t("隐藏平台")}
                        </button>
                      </>
                    )}
                  </span>
                </div>

                {isEditing && editing ? (
                  <div className={`manage-edit ${editing.builtin ? "is-readonly" : ""}`}>
                    {editing.builtin ? (
                      <div className="manage-edit-hint">
                        <span className="tag">{t("内置只读")}</span>
                        <span>
                          {t("内置平台的站点名称、短名称、入口地址与允许域名仅只读展示，不能修改（避免误改协议接口与 Cookie 规则）；可修改下方的浏览器启动语言。")}
                        </span>
                      </div>
                    ) : null}
                    <label className="field">
                      <span className="field-label">{t("站点名称")}</span>
                      <input
                        className="input"
                        value={editing.name}
                        readOnly={editing.builtin}
                        disabled={editBusy}
                        onChange={(ev) => setEditing({ ...editing, name: ev.target.value })}
                      />
                    </label>
                    <div className="field-row">
                      <label className="field grow">
                        <span className="field-label">{t("短名称")}</span>
                        <input
                          className="input"
                          value={editing.shortName}
                          readOnly={editing.builtin}
                          disabled={editBusy}
                          onChange={(ev) => setEditing({ ...editing, shortName: ev.target.value })}
                        />
                      </label>
                      <label className="field grow">
                        <span className="field-label">{t("入口地址（HTTPS）")}</span>
                        <input
                          className="input"
                          value={editing.entryUrl}
                          readOnly={editing.builtin}
                          disabled={editBusy}
                          onChange={(ev) => setEditing({ ...editing, entryUrl: ev.target.value })}
                        />
                      </label>
                    </div>
                    <label className="field">
                      <span className="field-label">{t("允许域名（可选，逗号分隔）")}</span>
                      <input
                        className="input"
                        value={editing.allowedHosts}
                        readOnly={editing.builtin}
                        disabled={editBusy}
                        onChange={(ev) => setEditing({ ...editing, allowedHosts: ev.target.value })}
                      />
                    </label>
                    {/* v35.5：紧接「允许域名」下面一行 —— 统一五档「语言」控件（跟随系统 | 跟随代理 | 英文 | 日文 | 手填） */}
                    <div className="field">
                      <span className="field-label">{t("语言")}</span>
                      <LaunchLangField
                        ariaLabel={t("语言")}
                        value={editing.launchLang}
                        disabled={editBusy}
                        onChange={(v) => setEditing({ ...editing, launchLang: v })}
                      />
                    </div>
                    {/* v36.1：全平台（含自定义平台）「浏览器环境」：只保留干净的 桌面（默认）| 手机 开关；
                        具体手机型号与参数在「设置 → 手机指纹内核」统一管理 */}
                    <div className="field">
                      <span className="field-label">{t("浏览器环境")}</span>
                      <Segmented<"desktop" | "mobile">
                        ariaLabel={t("浏览器环境")}
                        value={editing.envMode}
                        onChange={(v) => setEditing({ ...editing, envMode: v })}
                        options={[
                          { value: "desktop", label: t("桌面（默认）") },
                          { value: "mobile", label: t("手机") },
                        ]}
                      />
                      <span className="field-hint">
                        {editing.envMode === "mobile"
                          ? t("手机环境：套用「设置 → 手机指纹内核」的当前默认手机预设；账号在「账号设置」里可单独覆盖。")
                          : t("桌面（默认）：指纹参数与原来完全一致，绝不追加任何新参数。具体手机型号与参数在『设置 → 手机指纹内核』统一管理。")
                        }
                      </span>
                    </div>
                    <div className="manage-edit-actions">
                      <button type="button" className="btn sm" disabled={editBusy} onClick={() => setEditing(null)}>
                        {t("取消")}
                      </button>
                      <button
                        type="button"
                        className="btn sm primary"
                        disabled={editBusy || (!editing.builtin && (!editing.name.trim() || !editing.entryUrl.trim()))}
                        onClick={() => void saveEdit()}
                      >
                        {editBusy ? t("保存中…") : t("保存修改")}
                      </button>
                    </div>
                  </div>
                ) : null}

                {accs.length > 0 ? (
                  <div className="manage-accounts">
                    {accs.map((acc) => {
                      const key = keyOf(acc.providerId, acc.uuid);
                      return (
                        <div key={key} className="manage-account-row">
                          <label className="manage-account-check">
                            <input
                              type="checkbox"
                              checked={checked.has(key)}
                              disabled={busy}
                              onChange={() => toggleOne(acc.providerId, acc.uuid)}
                            />
                          </label>
                          <span className="manage-account-name" title={acc.alias}>
                            {localizeAccountAlias(acc.alias)}
                          </span>
                          <span className="manage-account-uuid">#{acc.uuid.slice(0, 6)}</span>
                          <button
                            type="button"
                            className="mini-link danger manage-account-del"
                            disabled={busy}
                            onClick={() => removeOne(acc.providerId, acc.uuid, localizeAccountAlias(acc.alias))}
                          >
                            {t("移除")}
                          </button>
                        </div>
                      );
                    })}
                  </div>
                ) : (
                  <div className="manage-empty-accounts">{t("该平台下暂无账号")}</div>
                )}
              </div>
            );
          })}
        </div>
      </div>
      {confirm ? (
        <div className="manage-confirm-overlay" role="presentation">
          <div className="manage-confirm" role="alertdialog" aria-modal="true" aria-label={confirm.title}>
            <div className="manage-confirm-title">{confirm.title}</div>
            <div className="manage-confirm-msg">{confirm.message}</div>
            <div className="manage-confirm-actions">
              <button type="button" className="btn sm" disabled={busy} onClick={() => setConfirm(null)}>
                {t("取消")}
              </button>
              <button
                type="button"
                className={`btn sm ${confirm.danger ? "danger" : "primary"}`}
                disabled={busy}
                onClick={() => {
                  const c = confirm;
                  setConfirm(null);
                  c.run();
                }}
              >
                {confirm.confirmLabel}
              </button>
            </div>
          </div>
        </div>
      ) : null}
      <div className="modal-foot">
        {anyHidden ? (
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={() => restoreAllHiddenProviders()}
          >
            {t("恢复显示全部隐藏平台")}
          </button>
        ) : null}
        <button type="button" className="btn primary" disabled={busy || editBusy} onClick={closeModal}>
          {t("完成")}
        </button>
      </div>
    </Modal>
  );
}
