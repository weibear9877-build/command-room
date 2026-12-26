import { useMemo, useState } from "react";
import type { AccountKey, GroupChatRecord } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, closeModal, closeConfirm, useStore } from "../lib/store";
import { localizeAccountAlias } from "../lib/quota";
import { AccountAvatar, Modal } from "./common";
import { t, tBackend } from "../i18n";

function sameKey(a: AccountKey, b: AccountKey): boolean {
  return a.providerId === b.providerId && a.uuid === b.uuid;
}

export function GroupModal({ group }: { group?: GroupChatRecord }) {
  const snapshot = useStore((s) => s.snapshot);
  const modal = useStore((s) => s.modal);
  const [name, setName] = useState(group?.name ?? "");
  const [selected, setSelected] = useState<AccountKey[]>(() => {
    if (group) return group.members.map((m) => ({ ...m }));
    const active = snapshot?.activeAccount;
    return active ? [{ ...active }] : [];
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  const candidates = useMemo(() => {
    if (!snapshot) return [];
    return snapshot.accounts.filter((a) => {
      const prov = snapshot.providers.find((p) => p.id === a.providerId);
      return prov?.enabled && a.authState === "authenticated" && !(snapshot.accountErrors ?? []).some((e) => e.providerId === a.providerId && e.uuid === a.uuid);
    });
  }, [snapshot]);

  if (!snapshot || modal.kind !== "group") return null;
  const editing = Boolean(group);

  const toggle = (acc: AccountKey) => {
    setSelected((cur) => (cur.some((m) => sameKey(m, acc)) ? cur.filter((m) => !sameKey(m, acc)) : [...cur, acc]));
  };

  const save = async () => {
    if (saving) return;
    if (!name.trim()) {
      setError(t("请输入群聊名称"));
      return;
    }
    if (selected.length === 0) {
      setError(t("请至少选择 1 位成员"));
      return;
    }
    setSaving(true);
    setError("");
    try {
      const members = selected.map((m) => ({ providerId: m.providerId, uuid: m.uuid }));
      const snap = editing && group ? await api.updateGroupChat(group.id, name.trim(), members) : await api.createGroupChat(name.trim(), members);
      acceptSnapshot(snap);
      closeModal();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal onClose={closeModal} width={520} dismissable={!saving}>
      <div className="modal-head">
        <div className="modal-title">{editing ? t("编辑群名与成员") : t("发起多 AI 群聊")}</div>
        <button type="button" className="modal-x" onClick={closeModal} disabled={saving} aria-label={t("关闭")}>
          ×
        </button>
      </div>
      <div className="modal-body form-stack">
        <label className="field">
          <span className="field-label">{t("群聊名称")}</span>
          <input className="input" autoFocus maxLength={48} placeholder={t("例如：产品评审群")} value={name} disabled={saving} onChange={(ev) => setName(ev.target.value)} />
        </label>
        <div className="field">
          <span className="field-label">
            {t("选择成员（已选 {0} 个）", selected.length)} · {t("所有协议与网页账号都可以混编入群")}
          </span>
          <div className="member-picker">
            {candidates.length === 0 ? <div className="pick-empty">{t("暂无已登录的可用账号，请先添加并登录账号")}</div> : null}
            {candidates.map((acc) => {
              const prov = snapshot.providers.find((p) => p.id === acc.providerId);
              const on = selected.some((m) => m.providerId === acc.providerId && m.uuid === acc.uuid);
              return (
                <button
                  key={`${acc.providerId}:${acc.uuid}`}
                  type="button"
                  className={`member-pick-row ${on ? "on" : ""}`}
                  onClick={() => toggle({ providerId: acc.providerId, uuid: acc.uuid })}
                >
                  <span className={`sb-check ${on ? "checked" : ""}`}>{on ? "✓" : ""}</span>
                  <AccountAvatar acc={acc} provider={prov} size={24} showLogo={false} />
                  <span className="member-pick-name">{localizeAccountAlias(acc.alias)}</span>
                  <span className="member-pick-tag">{prov?.shortName ?? acc.providerId}</span>
                </button>
              );
            })}
          </div>
        </div>
        {error ? <div className="inline-error">{tBackend(error)}</div> : null}
      </div>
      <div className="modal-foot">
        <button type="button" className="btn" onClick={closeModal} disabled={saving}>
          {t("取消")}
        </button>
        <button type="button" className="btn primary" onClick={() => void save()} disabled={saving || !name.trim() || selected.length === 0}>
          {saving ? t("保存中…") : editing ? t("保存") : t("创建群聊")}
        </button>
      </div>
    </Modal>
  );
}

export function ConfirmModal() {
  const confirm = useStore((s) => s.confirm);
  if (!confirm) return null;
  const m = confirm;
  return (
    <div
      className="modal-scrim helm-confirm-scrim"
      role="presentation"
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget) closeConfirm();
      }}
    >
      <div className="modal-card helm-confirm-card" role="alertdialog" aria-modal="true" aria-label={m.title}>
        <div className="modal-head">
          <div className="modal-title">{m.title}</div>
        </div>
        <div className="modal-body">
          <div className="confirm-msg">{m.message}</div>
        </div>
        <div className="modal-foot">
          <button type="button" className="btn" onClick={closeConfirm}>
            {t("取消")}
          </button>
          <button
            type="button"
            className={`btn ${m.danger ? "danger" : "primary"}`}
            onClick={() => {
              const run = m.onConfirm;
              // 先关闭确认层（底下的设置 / 管理弹窗原样保留），再执行确认后的操作。
              closeConfirm();
              run();
            }}
          >
            {m.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
