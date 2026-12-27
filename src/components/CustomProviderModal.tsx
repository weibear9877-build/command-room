import { useState } from "react";
import * as api from "../lib/ipc";
import { acceptSnapshot, closeModal, getState } from "../lib/store";
import { Modal, Segmented } from "./common";
import { LaunchLangField } from "./LaunchLangField";
import { t, tBackend } from "../i18n";

function splitHosts(raw: string): string[] {
  return raw
    .split(/[\s,，;；]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/**
 * v35.2：新增自定义平台（共用表单 / 弹窗）。
 * 入口有三处：左侧「+」号下拉菜单、底部 Dock 的快捷操作菜单、「管理账号与平台」顶部工具栏。
 * 填写站点名称、短名称、HTTPS 入口地址（可选允许域名）→ 调用后端 add_custom_provider，
 * acceptSnapshot 后左栏 / Dock / 管理弹窗的列表立即刷新出现新平台。
 */
export function CustomProviderModal() {
  const [name, setName] = useState("");
  const [shortName, setShortName] = useState("");
  const [entryUrl, setEntryUrl] = useState("");
  const [allowedHosts, setAllowedHosts] = useState("");
  // v35.5：「新增自定义平台」同样提供统一五档「语言」控件（默认跟随系统）。
  const [launchLang, setLaunchLang] = useState("system");
  // v36.1：语言下方补上「浏览器环境」（桌面（默认）| 手机）开关，新建时一并保存。
  const [browserEnv, setBrowserEnv] = useState<"desktop" | "mobile">("desktop");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const canSave = !busy && name.trim().length > 0 && entryUrl.trim().length > 0;

  const save = async () => {
    if (!canSave) return;
    setBusy(true);
    setError("");
    try {
      const beforeIds = new Set((getState().snapshot?.customProviders ?? []).map((c) => c.id));
      const snap = await api.addCustomProvider({
        name: name.trim(),
        shortName: shortName.trim() || null,
        entryUrl: entryUrl.trim(),
        allowedHosts: splitHosts(allowedHosts),
        launchLang,
      });
      acceptSnapshot(snap);
      if (browserEnv === "mobile") {
        const created = (snap.customProviders ?? []).find((c) => !beforeIds.has(c.id));
        if (created) acceptSnapshot(await api.setProviderBrowserEnv(created.id, { mode: "mobile" }));
      }
      closeModal();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={() => (busy ? undefined : closeModal())} width={520} dismissable={!busy}>
      <div className="modal-head">
        <div className="modal-title">{t("新增自定义平台")}</div>
        <button type="button" className="modal-x" onClick={closeModal} disabled={busy} aria-label={t("关闭")}>
          ×
        </button>
      </div>
      <div className="modal-body">
        {error ? <div className="inline-error">{tBackend(error)}</div> : null}
        <div className="manage-note">
          {t("自定义平台用于登录/使用没有内置支持的其他 AI 网站（仅 HTTPS）。添加后会出现在左栏、Dock 与「+」号新增菜单里。")}
        </div>
        <label className="field">
          <span className="field-label">{t("站点名称")}</span>
          <input
            className="input"
            placeholder={t("例如：Momo")}
            value={name}
            disabled={busy}
            autoFocus
            onChange={(ev) => setName(ev.target.value)}
          />
        </label>
        <label className="field">
          <span className="field-label">{t("短名称")}</span>
          <input
            className="input"
            placeholder={t("左侧胶囊显示的极简短名（可留空，默认取站点名称前几个字）")}
            value={shortName}
            disabled={busy}
            onChange={(ev) => setShortName(ev.target.value)}
          />
        </label>
        <label className="field">
          <span className="field-label">{t("入口地址（HTTPS）")}</span>
          <input
            className="input"
            placeholder="https://chat.example.com/"
            value={entryUrl}
            disabled={busy}
            onChange={(ev) => setEntryUrl(ev.target.value)}
          />
        </label>
        <label className="field">
          <span className="field-label">{t("允许域名（可选，逗号分隔）")}</span>
          <input
            className="input"
            placeholder="example.com, api.example.com"
            value={allowedHosts}
            disabled={busy}
            onChange={(ev) => setAllowedHosts(ev.target.value)}
          />
        </label>
        <div className="field">
          <span className="field-label">{t("语言")}</span>
          <LaunchLangField
            ariaLabel={t("语言")}
            value={launchLang}
            disabled={busy}
            onChange={setLaunchLang}
          />
        </div>
        <div className="field">
          <span className="field-label">{t("浏览器环境")}</span>
          <Segmented<"desktop" | "mobile">
            ariaLabel={t("浏览器环境")}
            value={browserEnv}
            onChange={setBrowserEnv}
            options={[
              { value: "desktop", label: t("桌面（默认）") },
              { value: "mobile", label: t("手机") },
            ]}
          />
          <span className="field-hint">
            {browserEnv === "mobile"
              ? t("手机：套用「设置 → 手机指纹内核」的当前默认手机预设。")
              : t("桌面（默认）：指纹参数与原来完全一致。")}
          </span>
        </div>
      </div>
      <div className="modal-foot">
        <button type="button" className="btn" disabled={busy} onClick={closeModal}>
          {t("取消")}
        </button>
        <button type="button" className="btn primary" disabled={!canSave} onClick={() => void save()}>
          {busy ? t("保存中…") : t("添加自定义平台")}
        </button>
      </div>
    </Modal>
  );
}
