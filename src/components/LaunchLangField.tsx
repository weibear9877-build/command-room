import { useEffect, useState } from "react";
import { Segmented } from "./common";
import { t } from "../i18n";
import {
  LAUNCH_LANG_QUICK_OPTIONS,
  launchLangKind,
  normalizeLaunchLangCode,
  normalizeLaunchLangSetting,
  type LaunchLangKind,
} from "../lib/launchLang";

/**
 * v35.5：三处统一「语言」五档控件（跟随系统 | 跟随代理 | 英文 | 日文 | 手填）：
 *  - 新增自定义平台（CustomProviderModal）、管理账号与平台 → 编辑（ManageModal）、新增/编辑账号（AccountModal）。
 * value 为规范存储值（system / proxy / en-US / ja-JP / 其他 BCP-47 语言码）；onChange 只回传合法规范值。
 */
export function LaunchLangField({
  value,
  onChange,
  disabled,
  ariaLabel,
  hint,
}: {
  value: string;
  onChange: (next: string) => void;
  disabled?: boolean;
  ariaLabel?: string;
  hint?: string;
}) {
  const kind = launchLangKind(value);
  const [lastCustom, setLastCustom] = useState<string>(() =>
    kind === "custom" ? normalizeLaunchLangSetting(value) : "zh-CN"
  );
  const [customDraft, setCustomDraft] = useState<string>(() =>
    kind === "custom" ? normalizeLaunchLangSetting(value) : "zh-CN"
  );

  useEffect(() => {
    if (kind === "custom") {
      const norm = normalizeLaunchLangSetting(value);
      setLastCustom(norm);
      setCustomDraft(norm);
    }
  }, [value, kind]);

  const selectKind = (next: LaunchLangKind) => {
    if (next === "system") onChange("system");
    else if (next === "proxy") onChange("proxy");
    else if (next === "en") onChange("en-US");
    else if (next === "ja") onChange("ja-JP");
    else onChange(lastCustom || "zh-CN");
  };

  const onCustomInput = (raw: string) => {
    setCustomDraft(raw);
    const norm = normalizeLaunchLangCode(raw);
    if (norm) {
      setLastCustom(norm);
      onChange(norm);
    }
  };

  const pickQuick = (code: string) => {
    setLastCustom(code);
    setCustomDraft(code);
    onChange(code);
  };

  const invalidDraft = kind === "custom" && !normalizeLaunchLangCode(customDraft);

  return (
    <div className="field launch-lang-field">
      <Segmented<LaunchLangKind>
        ariaLabel={ariaLabel ?? t("语言")}
        value={kind}
        onChange={(k) => selectKind(k)}
        options={[
          { value: "system", label: t("跟随系统") },
          { value: "proxy", label: t("跟随代理") },
          { value: "en", label: t("英文") },
          { value: "ja", label: t("日文") },
          { value: "custom", label: t("手填") },
        ]}
      />
      {kind === "custom" ? (
        <div className="tz-manual">
          <input
            className="input"
            placeholder="zh-CN"
            value={customDraft}
            disabled={disabled}
            spellCheck={false}
            onChange={(ev) => onCustomInput(ev.target.value)}
          />
          <div className="tz-presets">
            {LAUNCH_LANG_QUICK_OPTIONS.map((opt) => (
              <button
                key={opt.code}
                type="button"
                className={`tz-chip ${normalizeLaunchLangSetting(value) === opt.code ? "active" : ""}`}
                disabled={disabled}
                title={opt.code}
                onClick={() => pickQuick(opt.code)}
              >
                {t(opt.label)} {opt.code}
              </button>
            ))}
          </div>
          <span className="field-hint">
            {invalidDraft
              ? t("标准语言码格式如 zh-CN、ko-KR（当前输入无效，将保留上一个有效值）")
              : t("标准语言码（BCP-47，如 zh-CN、pt-BR、zh-Hans-CN）")}
          </span>
        </div>
      ) : null}
      <span className="field-hint">
        {hint ??
          t("跟随系统：不传 --lang；跟随代理：按代理出口国家/时区自动选择语言（直连或未识别时跟随系统）；英文/日文：固定 --lang=en-US / --lang=ja-JP。下次打开或重启浏览器窗口生效。")}
      </span>
    </div>
  );
}
