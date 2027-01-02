import { useState } from "react";
import { IosSheet } from "./common";
import { t } from "../i18n";

/**
 * V1.1.23（第 1 项）：iOS 顶栏 ↻ 单点弹出的苹果风圆角毛玻璃同步菜单（精简 6 项，双端完全对称）。
 * - 分组 1：从电脑同步（立即同步 / 最近 3 天 / 红字强制覆盖同步）
 * - 分组 2：从网页同步（立即同步 / 最近 3 天 / 红字强制覆盖同步）
 * 只有红字「强制覆盖同步」（二次确认后）才放行删除墓碑与突破 3 天硬限制。
 */
export function IosSyncMenu({
  busy,
  onComputerSync,
  onWebSync,
  onClose,
}: {
  busy: boolean;
  onComputerSync: (windowMs: number | null, force: boolean) => void;
  onWebSync: (windowMs: number | null, force: boolean) => void;
  onClose: () => void;
}) {
  const THREE_DAYS = 3 * 24 * 3600 * 1000;
  const [pendingForce, setPendingForce] = useState<null | "computer" | "web">(null);
  const pick = (source: "computer" | "web", windowMs: number | null, force: boolean) => {
    if (busy) return;
    if (force) {
      setPendingForce(source);
      return;
    }
    onClose();
    if (source === "computer") onComputerSync(windowMs, false);
    else onWebSync(windowMs, false);
  };
  const confirmForce = () => {
    const source = pendingForce;
    setPendingForce(null);
    if (!source || busy) return;
    onClose();
    if (source === "computer") onComputerSync(null, true);
    else onWebSync(null, true);
  };
  return (
    <>
      <div className="ios-sync-menu-scrim" onClick={onClose} />
      <div className="ios-sync-menu" role="menu" aria-label={t("同步")}>
        <div className="ios-sync-menu-group">{t("从电脑同步")}</div>
        <button type="button" role="menuitem" className="ios-sync-menu-item" disabled={busy} onClick={() => pick("computer", null, false)}>
          {t("立即同步（只补新增，不复活已删）")}
        </button>
        <button type="button" role="menuitem" className="ios-sync-menu-item" disabled={busy} onClick={() => pick("computer", THREE_DAYS, false)}>
          {t("最近 3 天（只补新增，不复活已删）")}
        </button>
        <button
          type="button"
          role="menuitem"
          className="ios-sync-menu-item danger"
          disabled={busy}
          onClick={() => pick("computer", null, true)}
        >
          {t("强制覆盖同步（以当前时点电脑记录恢复全部历史记录）")}
        </button>
        <div className="ios-sync-menu-sep" />
        <div className="ios-sync-menu-group">{t("从网页同步")}</div>
        <button type="button" role="menuitem" className="ios-sync-menu-item" disabled={busy} onClick={() => pick("web", null, false)}>
          {t("立即同步（只补新增，不复活已删）")}
        </button>
        <button type="button" role="menuitem" className="ios-sync-menu-item" disabled={busy} onClick={() => pick("web", THREE_DAYS, false)}>
          {t("最近 3 天（只补新增，不复活已删）")}
        </button>
        <button
          type="button"
          role="menuitem"
          className="ios-sync-menu-item danger"
          disabled={busy}
          onClick={() => pick("web", null, true)}
        >
          {t("强制覆盖同步（以当前时点网页记录恢复全部历史记录）")}
        </button>
      </div>
      {pendingForce ? (
        <IosSheet onClose={() => setPendingForce(null)} busy={busy}>
          <div className="ios-sheet-title">{t("强制覆盖同步")}</div>
          <div className="ios-sheet-desc">
            {pendingForce === "computer"
              ? t(
                  "将忽略本机已清空 / 已删除的记录，以当前时点电脑记录恢复全部历史记录（会突破 3 天限制，已清理的图片也可能重新下载）。确定继续？"
                )
              : t(
                  "将忽略本机已清空 / 已删除的记录，以当前时点网页记录恢复全部历史记录（会突破 3 天限制，已清理的图片也可能重新下载）。确定继续？"
                )}
          </div>
          <button type="button" className="ios-sheet-btn danger" disabled={busy} onClick={confirmForce}>
            {busy ? t("同步中…") : t("确认强制覆盖同步")}
          </button>
          <button type="button" className="ios-sheet-btn cancel" disabled={busy} onClick={() => setPendingForce(null)}>
            {t("取消")}
          </button>
        </IosSheet>
      ) : null}
    </>
  );
}
