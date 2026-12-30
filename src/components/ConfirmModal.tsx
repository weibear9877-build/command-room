import { closeConfirm, useStore } from "../lib/store";
import { t } from "../i18n";

/**
 * v39.7.5：全局确认框单独成模块并保持同步加载（体积很小），保证「删除 / 清空 / 踢人」等确认框点击后立即弹出，
 * 不受其它弹窗（设置 / 管理页）按需懒加载影响。
 */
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
