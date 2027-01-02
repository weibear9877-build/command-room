import { t, tBackend } from "../i18n";
import type { AccountKey, AccountPageError, AccountRecord, ManagerSnapshot, ProxyPool, QuotaDetail } from "../types";
import { formatLocalDateTime } from "./format";

export type QuotaStatus = "normal" | "extra" | "low" | "critical";
export type AccountPresenceState = "online" | "offline" | "limited" | "low" | "unknown";
export type QuotaCycleUnit = "5h" | "日" | "周" | "月" | "";

export interface AccountPresence {
  state: AccountPresenceState;
  label: string;
  resetText: string;
}

export interface QuotaState {
  status: QuotaStatus;
  label: string;
  extraDepleted: boolean;
}

export type SidebarQuotaTone = "normal" | "extra" | "low" | "limited";

export interface SidebarQuotaSummary {
  tone: SidebarQuotaTone;
  barPct: number | null;
  wideText: string;
  narrowText: string;
  resetText: string;
  title: string;
}

export function localizeAccountAlias(alias: string | null | undefined): string {
  const clean = (alias ?? "").trim();
  return clean === "已登录账号" ? t("已登录账号") : (alias ?? "");
}

export function isCustomProviderId(providerId: string, state?: ManagerSnapshot | null): boolean {
  if (state?.providers.find((p) => p.id === providerId)?.isCustom) return true;
  return !["muse", "hark", "cue", "xiaodou", "dot", "gemini", "pickle", "grok", "instinct", "api", "cli"].includes(
    providerId
  );
}

export function findAccountRecord(state: ManagerSnapshot | null, key: AccountKey | null | undefined): AccountRecord | undefined {
  if (!state || !key) return undefined;
  return state.accounts.find((a) => a.providerId === key.providerId && a.uuid === key.uuid);
}

export function findAccountPageError(state: ManagerSnapshot | null, key: AccountKey): string | null {
  if (!state?.accountErrors) return null;
  const hit: AccountPageError | undefined = state.accountErrors.find(
    (e) => e.providerId === key.providerId && e.uuid === key.uuid
  );
  return hit && hit.message.trim() ? hit.message.trim() : null;
}

/** v35：iOS 端彻底纯协议（前后端双锁）：不提供网页聊天 / 网页弹窗 / 模式切换。 */
export function isProtocolOnlyPlatform(platform?: string): boolean {
  return platform === "ios";
}

export function usesNativeDirectStage(acc: AccountRecord | undefined, platform?: string): boolean {
  if (!acc) return false;
  // v36：Pickle 纯协议、无网页聊天（已登录自动进 DirectChatPane；iOS 未登录另见 Stage 的提示卡）。
  if (acc.providerId === "pickle") return true;
  if (acc.providerId === "cue" || acc.providerId === "dot" || acc.providerId === "gemini") return true;
  if (acc.providerId === "xiaodou") {
    return Boolean(acc.lightweightChat) || platform === "android" || platform === "ios";
  }
  // v37：iOS 纯协议平台判断提前到登录态判断之前 —— iOS 上 Hark / Muse 无论登录态如何都只按「协议」展示
  // （绿色「协议」徽标），绝不再误显蓝色「网页」；未登录 / 待检测的拦截卡由 Stage 的 iOS 分支单独处理。
  if (isProtocolOnlyPlatform(platform)) {
    return acc.providerId === "hark" || acc.providerId === "muse";
  }
  if (acc.authState !== "authenticated") return false;
  return (acc.providerId === "hark" || acc.providerId === "muse") && Boolean(acc.lightweightChat);
}

export function supportsLightweightMode(acc: AccountRecord | undefined, platform?: string): boolean {
  if (!acc) return false;
  // v36：Pickle 仅协议模式，不显示「协议|网页」切换。
  if (acc.providerId === "pickle") return false;
  // v35：iOS 端纯协议锁定——不显示任何「协议 / 网页」模式切换入口。
  if (isProtocolOnlyPlatform(platform)) return false;
  const mobile = platform === "android" || platform === "ios";
  if (acc.providerId === "xiaodou") return !mobile;
  if (acc.providerId === "hark" || acc.providerId === "muse") {
    return acc.authState !== "logged_out" || Boolean(acc.lightweightChat);
  }
  return false;
}

export function resolveAccountPoolSummary(
  state: ManagerSnapshot | null,
  acc: AccountRecord
): { pool: ProxyPool; poolName: string; pinnedNodeName: string | null; pinnedNodeIndex: number | null } | null {
  if (!state || !acc.proxyPoolId) return null;
  const pool = (state.proxyPools ?? []).find((p) => p.id === acc.proxyPoolId);
  if (!pool) return null;
  let pinnedNodeName: string | null = null;
  let pinnedNodeIndex: number | null = null;
  if (acc.proxyPoolNodeId) {
    const sub = (pool.subscriptionNodes ?? []).find((n) => n.id === acc.proxyPoolNodeId);
    if (sub) {
      pinnedNodeName = sub.name;
      const idx = (pool.subscriptionNodes ?? []).indexOf(sub);
      pinnedNodeIndex = idx >= 0 ? idx + 1 : null;
    } else {
      const idx = pool.proxies.findIndex((p) => p === acc.proxyPoolNodeId || p.includes(acc.proxyPoolNodeId!));
      if (idx >= 0) {
        pinnedNodeName = pool.proxies[idx];
        pinnedNodeIndex = idx + 1;
      }
    }
  }
  return { pool, poolName: pool.name, pinnedNodeName, pinnedNodeIndex };
}

export function fpAccountRouteLabel(state: ManagerSnapshot | null, acc: AccountRecord): string {
  const poolSummary = resolveAccountPoolSummary(state, acc);
  if (poolSummary) {
    return poolSummary.pinnedNodeName
      ? t("代理池: {0} · {1}", poolSummary.poolName, poolSummary.pinnedNodeName)
      : t("代理池: {0}", poolSummary.poolName);
  }
  return acc.proxyUrl ? t("独立代理") : t("直连");
}

// ===== v31.16 / v32.0：额度统一展示规则 =====
export function quotaCycleFromText(text: string | null | undefined): QuotaCycleUnit {
  const s = (text ?? "").toLowerCase();
  if (!s) return "";
  if (/5\s*小时|5\s*h\b|5h/.test(s)) return "5h";
  if (/周|week/.test(s)) return "周";
  if (/月|month/.test(s)) return "月";
  if (/日|天|daily|day/.test(s)) return "日";
  return "";
}

export function quotaResetSpanHours(subtext: string | null | undefined): number | null {
  const s = (subtext ?? "").trim();
  if (!s) return null;
  let hours = 0;
  let any = false;
  const d = s.match(/(\d+(?:\.\d+)?)\s*(?:天|day)/i);
  const h = s.match(/(\d+)\s*(?:小时|h\b|hour)/i);
  const m = s.match(/(\d+)\s*(?:分钟|分|min)/i);
  if (d) { hours += parseFloat(d[1]) * 24; any = true; }
  if (h) { hours += parseInt(h[1], 10); any = true; }
  if (m) { hours += parseInt(m[1], 10) / 60; any = true; }
  return any ? hours : null;
}

export function quotaRemainingPercent(usedPercent: number | null | undefined): number | null {
  if (typeof usedPercent !== "number" || !Number.isFinite(usedPercent)) return null;
  return Math.max(0, Math.min(100, Math.round(100 - usedPercent)));
}

export function quotaCyclePrefix(unit: QuotaCycleUnit): string {
  if (unit === "5h") return t("5h剩");
  if (unit === "日") return t("日剩");
  if (unit === "周") return t("周剩");
  if (unit === "月") return t("月剩");
  return "";
}

export function quotaRemainingLabel(
  usedPercent: number | null | undefined,
  label: string | null | undefined,
  subtext: string | null | undefined,
  opts?: { extra?: boolean; fallbackText?: string }
): string {
  const rem = quotaRemainingPercent(usedPercent);
  if (rem === null) {
    const fbRaw = (opts?.fallbackText ?? "").trim();
    const mUsed = fbRaw.match(/已(?:使用|用)\s*(\d+)\s*%/);
    if (mUsed) {
      return quotaRemainingLabel(parseInt(mUsed[1], 10), label, subtext, opts);
    }
    const fb = fbRaw.replace(/^余\s*/, "剩余 ");
    return fb ? tBackend(fb) : "";
  }
  if (opts?.extra && /额外的使用额度|额外额度|额外|additional|top-?up|extra/i.test(label ?? "")) {
    const fb = (opts?.fallbackText ?? "").trim().replace(/^余\s*/, "剩余 ");
    if (/^剩余\s*\d+(?:\.\d+)?%/.test(fb)) {
      return tBackend(fb);
    }
    return t("额外剩余 {0}%", rem);
  }
  let unit = quotaCycleFromText(label);
  if (!unit) {
    const span = quotaResetSpanHours(subtext);
    if (span !== null && span > 24) unit = "周";
  }
  const prefix = quotaCyclePrefix(unit);
  return prefix ? `${prefix} ${rem}%` : t("剩余 {0}%", rem);
}

export function quotaResetLineText(raw: string | null | undefined, kind: "plan" | "extra"): string {
  const clean = (raw ?? "").trim();
  if (!clean) return "";
  const short = kind === "plan" ? formatShortResetText(clean) : tBackend(clean);
  if (!short) return "";
  if (/重置|reset/i.test(short)) return t("重置：{0}", short);
  if (/^\d{1,2}\s*月\s*\d{1,2}\s*日/.test(short)) return t("重置：{0}", short);
  if (/有效期至/.test(short)) return short;
  if (/过期|有效|expire|valid/i.test(short)) return t("有效期：{0}", short);
  return short;
}

export function isMuseQuotaPlanLabel(label: string | null | undefined): boolean {
  const s = (label ?? "").trim();
  if (!s) return false;
  return /^(免费版|专业版|高级版|基础版|标准版|团队版|旗舰版|订阅版|赠送版|基础额度)\s*·\s*(每周|每月|每日)$/.test(s);
}

export function quotaValueNumbers(raw: string | null | undefined): string {
  const m = (raw ?? "").match(/^剩?余\s*\d+(?:\.\d+)?%\s*[（(]([^）)]+)[）)]/);
  return m ? ` (${m[1].trim()})` : "";
}

export function splitQuotaValue(raw: string): { main: string; note: string | null } {
  const m = raw.trim().match(/^(.*?)\s*[（(]([^）)]+)[）)]\s*$/);
  if (m && m[1].trim()) {
    return { main: m[1].trim(), note: m[2].trim() };
  }
  return { main: raw.trim(), note: null };
}

export function formatShortResetText(raw: string | null): string {
  const clean = (raw ?? "").trim();
  if (!clean) return "";
  const m = clean.match(/^(?:每周限额将在|周限额重置时间[:：]?|将在)\s*(.+?)\s*$/);
  if (m && m[1]) {
    const inner = m[1].trim();
    const zhReset = inner.endsWith("重置") ? inner : t("{0}重置", inner);
    return tBackend(zhReset);
  }
  return tBackend(clean);
}

export function formatCompactSidebarReset(raw: string | null): string {
  const short = formatShortResetText(raw);
  if (!short) return "";
  if (!/(重置|有效|后|天|小时|分|秒|reset|expire|valid|\d)/i.test(short)) return "";
  if (/即将重置/.test(short)) return t("即将");
  const cnDate = short.match(/(\d{1,2})\s*月\s*(\d{1,2})\s*日(?:\s*(\d{1,2}:\d{2}))?/);
  if (cnDate) {
    const month = parseInt(cnDate[1], 10);
    const day = parseInt(cnDate[2], 10);
    return cnDate[3] ? `${month}/${day} ${cnDate[3]}` : `${month}月${day}日`;
  }
  const day = short.match(/(\d+)\s*天/);
  const hour = short.match(/(\d+)\s*(?:小时|h\b)/i);
  const min = short.match(/(\d+)\s*(?:分钟|分|m\b)/i);
  const parts: string[] = [];
  if (day) parts.push(`${day[1]}天`);
  if (hour) parts.push(`${hour[1]}h`);
  if (min) parts.push(`${min[1]}m`);
  if (parts.length > 0) return parts.join("");
  return short.replace(/^约\s*/, "").replace(/(后)?重置$/, "").trim();
}

export function resolveQuotaState(acc: AccountRecord): QuotaState {
  if (acc.quotaDetail) {
    const d = acc.quotaDetail;
    const planUsed = d.planUsedPercent;
    const planVal = d.planValue || "";
    const planDepleted =
      (planUsed !== null && planUsed >= 100) || planVal.includes("用尽") || planVal.includes("DEPLETED");
    const planLow =
      !planDepleted &&
      ((planUsed !== null && planUsed >= 85) || planVal.includes("偏低") || planVal.includes("LOW"));
    const hasExtra = Boolean(d.extraLabel || d.extraValue || d.extraUsedPercent !== null);
    const extraUsed = d.extraUsedPercent;
    const extraVal = d.extraValue || "";
    const extraDepleted =
      hasExtra &&
      ((extraUsed !== null && extraUsed >= 100) ||
        extraVal.includes("用尽") ||
        extraVal.includes("耗尽") ||
        extraVal.includes("DEPLETED") ||
        /剩余\s*0(\s|个|口|$)/.test(extraVal));
    const extraLow =
      hasExtra &&
      !extraDepleted &&
      ((extraUsed !== null && extraUsed >= 85) || extraVal.includes("偏低") || extraVal.includes("LOW"));
    const extraIsCap = Boolean(d.extraLabel && /月|周|monthly|weekly/i.test(d.extraLabel));

    if (extraIsCap) {
      if (planDepleted) {
        return {
          status: "critical",
          label: /5小时|5h/i.test(d.planLabel) ? t("已限额") : t("日满"),
          extraDepleted,
        };
      }
      if (extraDepleted) {
        return {
          status: "critical",
          label: d.extraLabel && /周|weekly/i.test(d.extraLabel) ? t("周满") : t("月满"),
          extraDepleted,
        };
      }
      if (planLow || extraLow) return { status: "low", label: t("偏低"), extraDepleted };
      return { status: "normal", label: "", extraDepleted };
    }

    if (planDepleted) {
      if (!hasExtra || extraDepleted) return { status: "critical", label: t("用尽"), extraDepleted };
      if (extraLow) return { status: "low", label: t("偏低"), extraDepleted };
      return { status: "extra", label: t("用额外"), extraDepleted };
    }
    if (planLow) {
      if (!hasExtra || extraDepleted) return { status: "low", label: t("偏低"), extraDepleted };
      return { status: "normal", label: "", extraDepleted };
    }
    return { status: "normal", label: "", extraDepleted };
  }

  if (acc.quotaPercent === 0 || Boolean(acc.quotaText?.includes("用尽"))) {
    return { status: "critical", label: t("用尽"), extraDepleted: false };
  }
  if (
    (typeof acc.quotaPercent === "number" && acc.quotaPercent <= 15) ||
    Boolean(acc.quotaText?.includes("偏低"))
  ) {
    return { status: "low", label: t("偏低"), extraDepleted: false };
  }
  return { status: "normal", label: "", extraDepleted: false };
}

export function resolveAccountPresence(state: ManagerSnapshot, acc: AccountRecord): AccountPresence {
  const pageError = findAccountPageError(state, acc);
  if (isCustomProviderId(acc.providerId, state)) {
    if (pageError) return { state: "offline", label: t("异常"), resetText: "" };
    return { state: "online", label: t("已就绪"), resetText: "" };
  }
  if (acc.authState === "logged_out" || Boolean(pageError)) {
    return { state: "offline", label: pageError ? t("异常") : t("需重登"), resetText: "" };
  }
  const quotaState = resolveQuotaState(acc);
  const resetText = formatShortResetText(acc.quotaDetail?.planSubtext ?? null);
  if (quotaState.status === "critical") {
    return { state: "limited", label: quotaState.label || t("已限额"), resetText };
  }
  if (quotaState.status === "low") {
    return { state: "low", label: quotaState.label || t("偏低"), resetText };
  }
  if (acc.authState === "authenticated") {
    return { state: "online", label: t("在线可聊"), resetText };
  }
  return { state: "unknown", label: t("待检测"), resetText };
}

export function buildSidebarQuotaSummary(
  acc: AccountRecord,
  presence: AccountPresence,
  quotaState: QuotaState
): SidebarQuotaSummary | null {
  if (presence.state === "offline") return null;
  const d = acc.quotaDetail;
  const hasAnyQuota = Boolean(d || (acc.quotaText && acc.quotaText.trim()) || typeof acc.quotaPercent === "number");
  if (!hasAnyQuota) return null;

  const tone: SidebarQuotaTone =
    presence.state === "limited"
      ? "limited"
      : quotaState.status === "extra"
        ? "extra"
        : quotaState.status === "low" || presence.state === "low"
          ? "low"
          : "normal";

  const resetText = formatCompactSidebarReset(d?.planSubtext ?? null);

  if (d) {
    const planRem = quotaRemainingPercent(d.planUsedPercent);
    const extraRem = quotaRemainingPercent(d.extraUsedPercent);
    const hasExtra = Boolean(d.extraLabel || d.extraValue || d.extraUsedPercent !== null || d.extraSubtext);
    const accPct = typeof acc.quotaPercent === "number" ? Math.max(0, Math.min(100, Math.round(acc.quotaPercent))) : null;
    const mainRem = planRem !== null ? planRem : accPct;
    const planLabelText = quotaRemainingLabel(
      d.planUsedPercent !== null ? d.planUsedPercent : accPct !== null ? 100 - accPct : null,
      d.planLabel,
      d.planSubtext,
      { fallbackText: splitQuotaValue(d.planValue).main || acc.quotaText || "" }
    );
    const extraLabelText = hasExtra
      ? quotaRemainingLabel(d.extraUsedPercent, d.extraLabel, d.extraSubtext, {
          extra: true,
          fallbackText: d.extraValue ?? "",
        })
      : "";
    const titleParts = [
      acc.quotaText ? tBackend(acc.quotaText) : "",
      d.planSubtext ? tBackend(d.planSubtext) : "",
      d.extraLabel ? tBackend(d.extraLabel) : "",
      d.extraSubtext ? tBackend(d.extraSubtext) : "",
    ].filter(Boolean);

    if (tone === "limited") {
      let limitedText = quotaState.label && quotaState.label !== t("用尽") ? quotaState.label : t("已限额");
      if (planRem === 0) limitedText = planLabelText || limitedText;
      else if (hasExtra && extraRem === 0) limitedText = extraLabelText || limitedText;
      const limitedBar = planRem === 0 ? 0 : hasExtra && extraRem === 0 ? 0 : (mainRem ?? 0);
      return {
        tone: "limited",
        barPct: limitedBar,
        wideText: limitedText,
        narrowText: limitedText,
        resetText,
        title: titleParts.join(" · ") || limitedText,
      };
    }

    if (quotaState.status === "extra") {
      const wideText = extraLabelText || t("额外");
      return {
        tone: "extra",
        barPct: extraRem,
        wideText,
        narrowText: wideText,
        resetText: formatCompactSidebarReset(d.extraSubtext ?? d.planSubtext ?? null),
        title: titleParts.join(" · ") || wideText,
      };
    }

    const extraIsCap = Boolean(d.extraLabel && /月|周|monthly|weekly/i.test(d.extraLabel));
    const parts: string[] = [];
    if (planLabelText) parts.push(planLabelText);
    if (extraIsCap && extraLabelText) parts.push(extraLabelText);
    const wideText = parts.length > 0 ? parts.join(" ") : planLabelText;
    return {
      tone,
      barPct: mainRem,
      wideText,
      narrowText: planLabelText || wideText,
      resetText,
      title: titleParts.join(" · ") || wideText,
    };
  }

  const remPct = typeof acc.quotaPercent === "number" ? Math.max(0, Math.min(100, Math.round(acc.quotaPercent))) : null;
  let text = acc.quotaText ? tBackend(acc.quotaText.trim().replace(/^余\s*/, "剩余 ")) : "";
  if (remPct !== null && (!text || /已用|已使用|^余\s/.test(text))) text = t("剩余 {0}%", remPct);
  if (!text && remPct !== null) text = t("剩余 {0}%", remPct);
  if (!text) return null;
  return {
    tone,
    barPct: remPct,
    wideText: text,
    narrowText: remPct !== null ? t("剩余 {0}%", remPct) : text,
    resetText: "",
    title: text,
  };
}

export interface QuotaBlockModel {
  showLabel: boolean;
  label: string;
  barPct: number | null;
  value: string;
  resetLine: string;
  tone: QuotaStatus;
  title: string;
}

export function buildQuotaBlocks(detail: QuotaDetail, status: QuotaStatus, extraDepleted: boolean): {
  plan: QuotaBlockModel;
  extra: QuotaBlockModel | null;
} {
  const planRem = quotaRemainingPercent(detail.planUsedPercent);
  const planText = quotaRemainingLabel(detail.planUsedPercent, detail.planLabel, detail.planSubtext, {
    fallbackText: splitQuotaValue(detail.planValue).main,
  });
  const planRight =
    planRem !== null && quotaValueNumbers(detail.planValue) ? `${planText}${quotaValueNumbers(detail.planValue)}` : planText;
  const hideMusePlanLabel = isMuseQuotaPlanLabel(detail.planLabel);
  const hasExtra = Boolean(detail.extraLabel || detail.extraValue || detail.extraUsedPercent !== null || detail.extraSubtext);
  const extraRem = quotaRemainingPercent(detail.extraUsedPercent);
  const extraTone: QuotaStatus = extraDepleted ? "critical" : extraRem !== null && extraRem <= 15 ? "low" : "normal";
  const extraText = hasExtra
    ? quotaRemainingLabel(detail.extraUsedPercent, detail.extraLabel, detail.extraSubtext, {
        extra: true,
        fallbackText: detail.extraValue ?? "",
      })
    : "";
  return {
    plan: {
      showLabel: !hideMusePlanLabel && Boolean(detail.planLabel),
      label: tBackend(detail.planLabel),
      barPct: planRem,
      value: planRight,
      resetLine: quotaResetLineText(detail.planSubtext, "plan"),
      tone: status,
      title: tBackend(detail.planSubtext ?? ""),
    },
    extra: hasExtra
      ? {
          showLabel: true,
          label: tBackend(detail.extraLabel || t("额外额度")),
          barPct: extraRem,
          value: extraText,
          resetLine: quotaResetLineText(detail.extraSubtext, "extra"),
          tone: extraTone,
          title: [detail.extraLabel, detail.extraValue, detail.extraSubtext].filter(Boolean).map((x) => tBackend(x!)).join(" · "),
        }
      : null,
  };
}

export function scoreAccountAvailability(acc: AccountRecord, pageError?: string | null): { tier: number; score: number; available: boolean } {
  if (acc.authState === "logged_out" || pageError) return { tier: 0, score: -1, available: false };
  const q = resolveQuotaState(acc);
  if (q.status === "critical") return { tier: 1, score: 0, available: false };
  const d = acc.quotaDetail;
  if (d) {
    if (d.planUsedPercent === null && /无限|UNLIMITED/i.test(d.planValue)) {
      return { tier: 6, score: 100, available: true };
    }
    const extraIsCap = Boolean(d.extraLabel && /月|周|monthly|weekly/i.test(d.extraLabel));
    if (q.status === "extra") {
      const extraRem = typeof d.extraUsedPercent === "number" ? Math.max(0, 100 - d.extraUsedPercent) : 50;
      return { tier: 2, score: 200 + extraRem, available: true };
    }
    let rem =
      typeof d.planUsedPercent === "number"
        ? Math.max(0, 100 - d.planUsedPercent)
        : typeof acc.quotaPercent === "number"
          ? acc.quotaPercent
          : 50;
    if (extraIsCap && typeof d.extraUsedPercent === "number") {
      rem = Math.min(rem, Math.max(0, 100 - d.extraUsedPercent));
    }
    return { tier: q.status === "low" ? 3 : 5, score: rem, available: true };
  }
  if (typeof acc.quotaPercent === "number") return { tier: q.status === "low" ? 3 : 5, score: acc.quotaPercent, available: true };
  if (acc.authState === "authenticated") return { tier: 4, score: 50, available: true };
  return { tier: 2, score: 50, available: true };
}

export function findBestAvailableAccount(state: ManagerSnapshot, providerId: string, excludeUuid?: string | null): AccountRecord | null {
  const list = state.accounts.filter((a) => a.providerId === providerId && a.uuid !== excludeUuid);
  let best: { acc: AccountRecord; score: number; tier: number } | null = null;
  for (const acc of list) {
    const s = scoreAccountAvailability(acc, findAccountPageError(state, acc));
    if (!s.available) continue;
    if (!best || s.tier > best.tier || (s.tier === best.tier && s.score > best.score)) {
      best = { acc, score: s.score, tier: s.tier };
    }
  }
  return best?.acc ?? null;
}

export function formatCookieExpiry(acc: AccountRecord, state?: ManagerSnapshot | null): { tone: string; shortText: string; detailText: string; tooltip: string } | null {
  if (isCustomProviderId(acc.providerId, state) || acc.authState === "logged_out" || acc.providerId === "pickle") return null;
  if (typeof acc.cookieExpiresAtMs === "number") {
    const diffMs = acc.cookieExpiresAtMs - Date.now();
    const absStr = formatLocalDateTime(acc.cookieExpiresAtMs);
    if (diffMs <= 0) {
      return {
        tone: "expired",
        shortText: t("Cookie 已过期"),
        detailText: t("Cookie 已于 {0} 过期（需重新登录或刷新）", absStr),
        tooltip: t("Cookie 过期时间：{0}", absStr),
      };
    }
    const days = Math.floor(diffMs / 86_400_000);
    const hours = Math.floor((diffMs % 86_400_000) / 3_600_000);
    const mins = Math.max(1, Math.floor((diffMs % 3_600_000) / 60_000));
    const shortText =
      days >= 365
        ? t("Cookie 约 {0} 年", (days / 365).toFixed(1).replace(/\.0$/, ""))
        : days >= 1
          ? t("Cookie 剩 {0} 天", days)
          : hours >= 1
            ? t("Cookie 剩 {0} 小时", hours)
            : t("Cookie 剩 {0} 分钟", mins);
    const fullRem =
      days >= 1 && hours > 0
        ? t("{0} 天 {1} 小时", days, hours)
        : days >= 1
          ? t("{0} 天", days)
          : hours >= 1
            ? t("{0} 小时 {1} 分钟", hours, mins)
            : t("{0} 分钟", mins);
    const tone = diffMs <= 24 * 3_600_000 ? "critical" : diffMs <= 7 * 86_400_000 ? "warn" : "normal";
    return {
      tone,
      shortText,
      detailText: t("Cookie 有效期至 {0}（剩余 {1}）", absStr, fullRem),
      tooltip: t("Cookie 有效期至 {0}", absStr),
    };
  }
  if (acc.cookieSessionOnly) {
    return {
      tone: "session",
      shortText: t("仅本次会话有效"),
      detailText: t("会话级 Cookie（关闭应用后可能需重新登录）"),
      tooltip: t("浏览器会话级 Cookie，未设置固定过期时间"),
    };
  }
  return null;
}

export function resolveAccountAvatarUrl(acc?: { providerId?: string; avatarUrl?: string | null } | null): string | undefined {
  if (acc?.avatarUrl) {
    const av = acc.avatarUrl.trim();
    // V1.1.23（第 3 项）：只认 data:image/ 或 http(s) 链接；本机磁盘路径（例如另一端同步过来的本地路径）
    // 在 iPhone WKWebView 里读不到会变成蓝「?」破图 → 直接返回空，回退成首字母圆圈。
    if (av.startsWith("data:image/") || av.startsWith("http://") || av.startsWith("https://")) return av;
  }
  if (acc?.providerId === "dot") return "/logos/dot.png";
  return undefined;
}
