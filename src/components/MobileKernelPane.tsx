import { useCallback, useEffect, useState } from "react";
import type {
  MobileKernelConfig,
  MobileKernelPreset,
  MobileScreenVariant,
  OfficialPresetFetchResult,
} from "../types";
import * as api from "../lib/ipc";
import { t, tBackend } from "../i18n";
import { CollapseCard, Segmented, Spinner } from "./common";

/** v36.1：把 `412x915x24@2.625|412x915` 显示成紧凑的 `412×915 @2.625`。 */
function variantLabel(v: MobileScreenVariant): string {
  const m = /^(\d+)x(\d+)x\d+@([^|]+)/.exec(v.screenMetrics || "");
  return m ? `${m[1]}×${m[2]} @${m[3]}` : v.screenMetrics;
}

/** 预览用：与 Moltskin 官方 `chromium.py::_webgl_profile_family()` 相同的 WebGL 后端画像推导。 */
function webglProfileOf(platform: string, renderer: string): string {
  const family = (platform || "").split(":")[0].trim().toLowerCase();
  const r = (renderer || "").toLowerCase();
  if (family === "ios" || r.includes("apple gpu")) return "ios-apple";
  if (r.includes("adreno")) return "android-adreno";
  if (r.includes("mali")) return "android-mali";
  if (family === "android") return "android-adreno";
  return "";
}

function isIosPreset(p: MobileKernelPreset): boolean {
  return (p.platform || "").trim().toLowerCase().startsWith("ios");
}

/** 正确格式的参数预览（与后端 append_mobile_env_args 下发的参数一一对应）。 */
function previewLines(p: MobileKernelPreset): string[] {
  const lines = [
    `--moltskin-platform=${p.platform}`,
    `--moltskin-webgl-vendor=${p.webglVendor}`,
    `--moltskin-webgl-renderer=${p.webglRenderer}`,
  ];
  if (p.webgpuVendor.trim()) lines.push(`--moltskin-webgpu-vendor=${p.webgpuVendor}`);
  if (p.webgpuArchitecture.trim()) lines.push(`--moltskin-webgpu-architecture=${p.webgpuArchitecture}`);
  lines.push(`--moltskin-screen-metrics=${p.screenMetrics}`);
  lines.push(`--window-size=${p.windowSize}`);
  lines.push(`--moltskin-hardware-concurrency=${p.concurrency}`);
  lines.push(`--moltskin-device-memory=${p.memory}`);
  const prof = webglProfileOf(p.platform, p.webglRenderer);
  if (prof) lines.push(`--moltskin-webgl-profile=${prof}${t("（内核支持时自动追加）")}`);
  if (p.userAgent.trim()) lines.push(`--user-agent=${p.userAgent.trim()}`);
  else lines.push(t("--user-agent=（留空自动生成官方缩减 UA）"));
  return lines;
}

const MEMORY_OPTIONS = [4, 8];

/**
 * v36.1：设置 → 手机指纹内核。
 * 全软件唯一集中管理手机型号、预设与参数的地方（fp_mobile_kernel.json）：
 * - 内置 5 套：4 套 Moltskin-Browser 官方原生预设（「官方」徽标）+ 1 套最常用安卓机型（「常用」）；
 * - 官方屏幕尺寸变体切换、设为当前默认、折叠的高级编辑参数；
 * - 纯手动「获取官方推荐」（点击才联网一次）与「恢复内置默认预设」。
 */
export function MobileKernelPane() {
  const [config, setConfig] = useState<MobileKernelConfig | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  // v39.1：具体手机预设列表默认折叠为一行摘要（点整行才展开编辑/切换/详细参数）。
  const [presetsOpen, setPresetsOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState<MobileKernelPreset | null>(null);
  // v37：每张手机预设卡片默认折叠 9 行命令行参数预览，点「详细参数」才展开/收起（与「高级编辑参数」互不干扰）。
  const [detailOpen, setDetailOpen] = useState<Set<string>>(() => new Set());
  const toggleDetail = useCallback((id: string) => {
    setDetailOpen((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);
  const [official, setOfficial] = useState<OfficialPresetFetchResult | null>(null);
  const [fetching, setFetching] = useState(false);
  const [officialError, setOfficialError] = useState("");

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const cfg = await api.getMobileKernelConfig();
      setConfig(cfg);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const persist = useCallback(
    async (next: MobileKernelConfig, okMsg?: string): Promise<boolean> => {
      setBusy(true);
      setError("");
      setNotice("");
      try {
        const saved = await api.saveMobileKernelConfig(next);
        setConfig(saved);
        if (okMsg) setNotice(okMsg);
        return true;
      } catch (err) {
        setError(String(err));
        return false;
      } finally {
        setBusy(false);
      }
    },
    []
  );

  if (loading || !config) {
    return (
      <div className="settings-pane mobile-kernel-pane">
        <div className="card">
          <div className="card-empty">
            {loading ? <Spinner size={14} /> : null} {t("正在读取手机指纹内核设置…")}
          </div>
          {error ? <div className="inline-error">{tBackend(error)}</div> : null}
        </div>
      </div>
    );
  }

  const current = config.presets.find((p) => p.id === config.defaultPresetId) ?? config.presets[0];

  const setDefault = async (id: string) => {
    if (busy || id === config.defaultPresetId) return;
    const target = config.presets.find((p) => p.id === id);
    await persist({ ...config, defaultPresetId: id }, t("已将「{0}」设为当前默认手机预设", target?.label ?? id));
  };

  const pickVariant = async (preset: MobileKernelPreset, idx: number) => {
    if (busy) return;
    const v = preset.variants[idx];
    if (!v) return;
    const presets = config.presets.map((p) =>
      p.id === preset.id ? { ...p, screenMetrics: v.screenMetrics, windowSize: v.windowSize } : p
    );
    await persist({ ...config, presets }, t("已切换「{0}」屏幕变体为 {1}", preset.label, variantLabel(v)));
  };

  const startEdit = (preset: MobileKernelPreset) => {
    setError("");
    setEditingId(preset.id);
    setDraft({ ...preset, variants: [...(preset.variants ?? [])] });
  };
  const cancelEdit = () => {
    setEditingId(null);
    setDraft(null);
  };

  const saveDraft = async () => {
    if (!draft || busy) return;
    const presets = config.presets.map((p) =>
      p.id === draft.id
        ? {
            ...draft,
            platform: draft.platform.trim(),
            webglVendor: draft.webglVendor.trim(),
            webglRenderer: draft.webglRenderer.trim(),
            webgpuVendor: draft.webgpuVendor.trim(),
            webgpuArchitecture: draft.webgpuArchitecture.trim(),
            screenMetrics: draft.screenMetrics.trim(),
            windowSize: draft.windowSize.trim(),
            userAgent: draft.userAgent.trim(),
          }
        : p
    );
    const ok = await persist({ ...config, presets }, t("已保存「{0}」的参数", draft.label));
    if (ok) {
      setEditingId(null);
      setDraft(null);
    }
  };

  const removePreset = async (id: string) => {
    if (busy) return;
    const target = config.presets.find((p) => p.id === id);
    if (!target || target.builtin) return;
    const presets = config.presets.filter((p) => p.id !== id);
    if (presets.length === 0) return;
    const defaultPresetId = config.defaultPresetId === id ? presets[0].id : config.defaultPresetId;
    await persist({ ...config, defaultPresetId, presets }, t("已删除手机预设「{0}」", target.label));
    if (editingId === id) cancelEdit();
  };

  const resetBuiltin = async () => {
    if (busy) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const saved = await api.resetMobileKernelConfig();
      setConfig(saved);
      cancelEdit();
      setNotice(t("已恢复内置默认预设（4 套官方 + 1 套常用），当前默认：{0}", saved.presets.find((p) => p.id === saved.defaultPresetId)?.label ?? "—"));
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const fetchOfficial = async () => {
    if (fetching) return;
    setFetching(true);
    setOfficialError("");
    try {
      const res = await api.fetchMoltskinOfficialPresets();
      setOfficial(res);
    } catch (err) {
      setOfficialError(String(err));
    } finally {
      setFetching(false);
    }
  };

  const existingFor = (op: MobileKernelPreset) =>
    config.presets.find((p) => p.platform === op.platform && p.webglRenderer === op.webglRenderer);

  const addOfficial = async (op: MobileKernelPreset) => {
    if (busy) return;
    const existing = existingFor(op);
    if (existing) {
      await setDefault(existing.id);
      return;
    }
    let id = op.id || "official";
    let n = 2;
    while (config.presets.some((p) => p.id === id)) {
      id = `${op.id}-${n}`;
      n += 1;
    }
    const added: MobileKernelPreset = { ...op, id, official: true, builtin: false, source: "official" };
    await persist(
      { defaultPresetId: added.id, presets: [...config.presets, added] },
      t("已加入「{0}」并设为当前默认手机预设", added.label)
    );
  };

  const variantIdxOf = (p: MobileKernelPreset) =>
    p.variants.findIndex((v) => v.screenMetrics === p.screenMetrics && v.windowSize === p.windowSize);

  const memoryOptions =
    draft && !MEMORY_OPTIONS.includes(draft.memory)
      ? [...MEMORY_OPTIONS, draft.memory].sort((a, b) => a - b)
      : MEMORY_OPTIONS;

  return (
    <div className="settings-pane mobile-kernel-pane">
      <div className="pane-desc">
        {t("全软件唯一集中管理手机型号、预设与参数的地方：所有设为「手机」的平台或账号，打开网页时都套用这里「当前默认手机预设」的参数。桌面指纹参数零改动，绝不追加任何新参数。")}
      </div>

      <div className="card">
        <div className="card-row">
          <div>
            <div className="card-title">{t("当前默认手机预设：{0}", current?.label ?? "—")}</div>
            <div className="card-sub mono">{current ? `--moltskin-platform=${current.platform}` : ""}</div>
          </div>
          <span className="mk-badge current">{t("当前默认")}</span>
        </div>
      </div>

      {/* v39.1：具体手机预设列表默认折叠为一行摘要，顶部「当前默认手机预设」概览卡保持可见。 */}
      <CollapseCard
        title={t("手机预设（共 {0} 套）", config.presets.length)}
        summary={<span>{t("当前默认：{0}", current?.label ?? "—")}</span>}
        open={presetsOpen}
        onToggle={() => setPresetsOpen((v) => !v)}
      >
        <div className="card-row">
          <div className="card-sub">
            {t("内置 4 套来自 Moltskin-Browser 官方 chromium_presets.py（标「官方」），另附 1 套最常用安卓机型（标「常用」）。可切换官方屏幕尺寸变体、折叠编辑高级参数，或设为当前默认手机预设。")}
          </div>
          <button type="button" className="btn sm" disabled={busy} onClick={() => void resetBuiltin()}>
            {t("恢复内置默认预设")}
          </button>
        </div>

        <div className="mk-list">
          {config.presets.map((p) => {
            const isDefault = p.id === config.defaultPresetId;
            const isEditing = editingId === p.id && draft !== null;
            const vIdx = variantIdxOf(p);
            return (
              <div key={p.id} className={`mk-preset ${isDefault ? "is-default" : ""}`}>
                <div className="mk-preset-head">
                  <div className="mk-preset-title">
                    <span className="mk-preset-name">{p.label}</span>
                    {p.official ? (
                      <span className="mk-badge official">{t("官方")}</span>
                    ) : p.builtin ? (
                      <span className="mk-badge common">{t("常用")}</span>
                    ) : (
                      <span className="mk-badge custom">{t("自定义")}</span>
                    )}
                    {isDefault ? <span className="mk-badge current">{t("当前默认")}</span> : null}
                  </div>
                  <div className="mk-preset-ops">
                    <button
                      type="button"
                      className={`btn sm ${isDefault ? "" : "primary"}`}
                      disabled={busy || isDefault}
                      onClick={() => void setDefault(p.id)}
                    >
                      {isDefault ? t("当前默认") : t("设为默认")}
                    </button>
                    <button
                      type="button"
                      className={`btn sm ${detailOpen.has(p.id) ? "primary" : ""}`}
                      aria-expanded={detailOpen.has(p.id)}
                      onClick={() => toggleDetail(p.id)}
                    >
                      {detailOpen.has(p.id) ? t("收起参数") : t("详细参数")}
                    </button>
                    <button
                      type="button"
                      className="btn sm"
                      disabled={busy}
                      onClick={() => (isEditing ? cancelEdit() : startEdit(p))}
                    >
                      {isEditing ? t("收起") : t("高级编辑参数")}
                    </button>
                    {!p.builtin ? (
                      <button
                        type="button"
                        className="btn sm danger-outline"
                        disabled={busy || config.presets.length <= 1}
                        onClick={() => void removePreset(p.id)}
                      >
                        {t("删除")}
                      </button>
                    ) : null}
                  </div>
                </div>

                {p.variants.length > 1 ? (
                  <div className="mk-row">
                    <span className="mk-label">{t("官方屏幕尺寸变体")}</span>
                    <Segmented
                      ariaLabel={t("官方屏幕尺寸变体")}
                      value={String(vIdx >= 0 ? vIdx : 0)}
                      onChange={(v) => void pickVariant(p, Number(v))}
                      options={p.variants.map((v, i) => ({ value: String(i), label: variantLabel(v) }))}
                    />
                  </div>
                ) : null}

                {detailOpen.has(p.id) ? (
                  <div className="mk-preview mono">
                    {previewLines(p).map((line) => (
                      <div key={line}>{line}</div>
                    ))}
                  </div>
                ) : null}

                {isIosPreset(p) ? (
                  <div className="mk-ios-hint">
                    {t("iOS 提示：底层网络仍为 Chromium BoringSSL，高风控站点建议优先选用 Android 预设。")}
                  </div>
                ) : null}

                {isEditing && draft ? (
                  <div className="mk-adv">
                    <div className="mk-adv-grid">
                      <label className="field mk-adv-full">
                        <span className="field-label">platform</span>
                        <input
                          className="input mono"
                          placeholder="android:15.0.0:arm64:Pixel 9"
                          value={draft.platform}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, platform: ev.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">webglVendor</span>
                        <input
                          className="input mono"
                          placeholder="ARM / Qualcomm / Apple Inc."
                          value={draft.webglVendor}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, webglVendor: ev.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">webglRenderer</span>
                        <input
                          className="input mono"
                          placeholder="Mali-G715 / Adreno (TM) 740 / Apple GPU"
                          value={draft.webglRenderer}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, webglRenderer: ev.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">webgpuVendor</span>
                        <input
                          className="input mono"
                          placeholder="arm / qualcomm / apple"
                          value={draft.webgpuVendor}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, webgpuVendor: ev.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">webgpuArchitecture</span>
                        <input
                          className="input mono"
                          placeholder="valhall / adreno-7xx / metal-3"
                          value={draft.webgpuArchitecture}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, webgpuArchitecture: ev.target.value })}
                        />
                      </label>
                      <label className="field mk-adv-full">
                        <span className="field-label">screenMetrics</span>
                        <input
                          className="input mono"
                          placeholder="412x915x24@2.625|412x915"
                          value={draft.screenMetrics}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, screenMetrics: ev.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">windowSize</span>
                        <input
                          className="input mono"
                          placeholder="412,915"
                          value={draft.windowSize}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, windowSize: ev.target.value })}
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">{t("CPU 核数（concurrency）")}</span>
                        <input
                          className="input"
                          type="number"
                          min={1}
                          max={64}
                          value={draft.concurrency}
                          disabled={busy}
                          onChange={(ev) =>
                            setDraft({ ...draft, concurrency: Math.max(0, Math.min(64, Number(ev.target.value) || 0)) })
                          }
                        />
                      </label>
                      <label className="field">
                        <span className="field-label">{t("内存 GB（memory）")}</span>
                        <select
                          className="input select"
                          value={String(draft.memory)}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, memory: Number(ev.target.value) || 8 })}
                        >
                          {memoryOptions.map((m) => (
                            <option key={m} value={String(m)}>
                              {m}G
                            </option>
                          ))}
                        </select>
                      </label>
                      <label className="field mk-adv-full">
                        <span className="field-label">userAgent</span>
                        <input
                          className="input mono"
                          placeholder={t("留空 = 自动按 platform 生成官方缩减 UA")}
                          value={draft.userAgent}
                          disabled={busy}
                          onChange={(ev) => setDraft({ ...draft, userAgent: ev.target.value })}
                        />
                      </label>
                    </div>
                    <div className="mk-adv-foot">
                      <span className="field-hint">
                        {t("screenMetrics 格式：宽x高x色深@DPR|可用宽x可用高（如 412x915x24@2.625|412x915）；windowSize 如 412,915。值不得包含 moltskin 或换行。")}
                      </span>
                      <div className="mk-adv-actions">
                        <button type="button" className="btn sm" disabled={busy} onClick={cancelEdit}>
                          {t("取消")}
                        </button>
                        <button type="button" className="btn sm primary" disabled={busy} onClick={() => void saveDraft()}>
                          {busy ? t("保存中…") : t("保存参数")}
                        </button>
                      </div>
                    </div>
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      </CollapseCard>

      <div className="card">
        <div className="card-row">
          <div>
            <div className="card-title">{t("获取官方推荐")}</div>
            <div className="card-sub">
              {t("仅在点击时联网读取一次 yushui2022/Moltskin-Browser 官方仓库的 chromium_presets.py（及 config.py），解析最新的 Android / iOS 预设；平时绝不后台联网、绝不定时搜索。")}
            </div>
          </div>
          <button type="button" className="btn sm" disabled={fetching || busy} onClick={() => void fetchOfficial()}>
            {fetching ? t("读取中…") : t("获取官方推荐")}
          </button>
        </div>
        {officialError ? <div className="inline-error">{tBackend(officialError)}</div> : null}
        {official ? (
          <>
            <div className="card-sub">
              {t("更新于 {0} · {1}", new Date(official.fetchedAtMs).toLocaleString(), official.note)}
            </div>
            <div className="mk-official-list">
              {official.presets.map((op) => {
                const existing = existingFor(op);
                const isDefault = existing ? existing.id === config.defaultPresetId : false;
                const alreadyDefault = !existing && config.presets.some((p) => p.label === op.label && p.platform === op.platform);
                return (
                  <div key={op.id} className="mk-official-row">
                    <div className="mk-official-main">
                      <div className="mk-preset-title">
                        <span className="mk-preset-name">{op.label}</span>
                        <span className="mk-badge official">{t("官方")}</span>
                        {isDefault || alreadyDefault ? <span className="mk-badge current">{t("当前默认")}</span> : null}
                      </div>
                      <div className="mk-official-sub mono">
                        {`${op.platform} · ${op.webglVendor} / ${op.webglRenderer} · ${op.variants
                          .map(variantLabel)
                          .join(" / ")}`}
                      </div>
                    </div>
                    {existing ? (
                      <button
                        type="button"
                        className="btn sm"
                        disabled={busy || isDefault}
                        onClick={() => void addOfficial(op)}
                      >
                        {isDefault ? t("已加入 · 当前默认") : t("已加入 · 设为默认")}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="mk-add-btn"
                        disabled={busy}
                        title={t("加入我的预设并设为当前默认")}
                        aria-label={t("加入我的预设并设为当前默认")}
                        onClick={() => void addOfficial(op)}
                      >
                        ＋
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          </>
        ) : null}
      </div>

      {notice ? <div className="result-box">{notice}</div> : null}
      {error ? <div className="inline-error">{tBackend(error)}</div> : null}
    </div>
  );
}
