import React, { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import type { AccountRecord, GroupChatRecord, ManagerSnapshot, ProviderInfo, QuotaDetail } from "../types";
import { Icon, type IconName } from "./Icons";
import {
  buildQuotaBlocks,
  localizeAccountAlias,
  resolveAccountAvatarUrl,
  type AccountPresenceState,
  type QuotaStatus,
} from "../lib/quota";
import { t } from "../i18n";

/**
 * v39.7：弹层 portal 挂载点 —— 挂在 .app 直接子级（保留 .platform-ios 后代选择器生效，
 * 且 z-index 与底部 TabBar 同处 .app 堆叠上下文，不会像 .ios-tab-content 内的弹层那样被 Tab 栏盖住）。
 */
export function appPortalTarget(): HTMLElement | null {
  if (typeof document === "undefined") return null;
  return (document.querySelector(".app") as HTMLElement | null) || document.body;
}

/**
 * v39.7：iOS 顶层底部操作表（portal 到 .app 直接子级 → z-index 4200 高于底部 Tab 栏 40，
 * 适配 env(safe-area-inset-bottom)，所有按钮含「取消」完整可见可点）。桌面端消息气泡确认也用同一组件。
 */
export function IosSheet({
  children,
  onClose,
  busy,
}: {
  children: React.ReactNode;
  onClose: () => void;
  busy?: boolean;
}) {
  const target = appPortalTarget();
  if (!target) return null;
  return createPortal(
    <div
      className="ios-sheet-scrim"
      onClick={() => {
        if (!busy) onClose();
      }}
    >
      <div className="ios-sheet" role="dialog" aria-modal="true" onClick={(ev) => ev.stopPropagation()}>
        {children}
      </div>
    </div>,
    target
  );
}

// ---------- modal ----------
export function Modal({
  children,
  onClose,
  width = 560,
  className = "",
  dismissable = true,
  page = false,
}: {
  children: React.ReactNode;
  onClose: () => void;
  width?: number | string;
  className?: string;
  dismissable?: boolean;
  /** v37：iOS 全宽全屏页面式弹窗（贴顶、不裁边、无灰白留白）。 */
  page?: boolean;
}) {
  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && dismissable) {
        ev.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, dismissable]);
  return (
    <div
      className={`modal-scrim ${page ? "modal-page-scrim" : ""}`}
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget && dismissable) onClose();
      }}
    >
      <div className={`modal-card ${className} ${page ? "modal-page-card" : ""}`} style={{ width }} role="dialog" aria-modal="true">
        {children}
      </div>
    </div>
  );
}

export function Switch({
  checked,
  onChange,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      className={`mac-switch ${checked ? "on" : ""}`}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className="mac-switch-knob" />
    </button>
  );
}

export function Segmented<T extends string | number>({
  options,
  value,
  onChange,
  ariaLabel,
}: {
  options: Array<{ value: T; label: React.ReactNode; title?: string; tone?: "proto" | "web" }>;
  value: T;
  onChange: (v: T) => void;
  ariaLabel?: string;
}) {
  return (
    <div className="mac-seg" role="group" aria-label={ariaLabel}>
      {options.map((o) => (
        <button
          key={String(o.value)}
          type="button"
          title={o.title}
          className={`mac-seg-btn ${value === o.value ? "active" : ""} ${o.tone ? `tone-${o.tone}` : ""}`}
          onClick={() => {
            if (value !== o.value) onChange(o.value);
          }}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

// ---------- icons/buttons ----------
export function IconButton({
  name,
  title,
  onClick,
  active,
  danger,
  disabled,
  size = 16,
  className = "",
}: {
  name: IconName;
  title?: string;
  onClick?: (ev: React.MouseEvent) => void;
  active?: boolean;
  danger?: boolean;
  disabled?: boolean;
  size?: number;
  className?: string;
}) {
  return (
    <button
      type="button"
      className={`icon-btn ${active ? "active" : ""} ${danger ? "danger" : ""} ${className}`}
      title={title}
      aria-label={title}
      disabled={disabled}
      onClick={onClick}
    >
      <Icon name={name} size={size} />
    </button>
  );
}

// ---------- provider logos ----------
const PROVIDER_LOGOS: Record<string, { src: string; fullBleed?: boolean }> = {
  muse: { src: "/logos/muse.png", fullBleed: true },
  hark: { src: "/logos/hark.svg" },
  cue: { src: "/logos/cue.png", fullBleed: true },
  xiaodou: { src: "/logos/xiaodou.png", fullBleed: true },
  dot: { src: "/logos/dot.png" },
  gemini: { src: "/logos/gemini.svg", fullBleed: true },
};

export function ProviderLogo({ provider, size = 18, className = "" }: { provider?: ProviderInfo | null; size?: number; className?: string }) {
  if (!provider) return <span className={`provider-logo-fallback ${className}`} style={{ width: size, height: size }}>?</span>;
  const cfg = PROVIDER_LOGOS[provider.id];
  if (cfg) {
    return (
      <img
        src={cfg.src}
        alt={provider.shortName}
        className={`provider-logo ${cfg.fullBleed ? "full-bleed" : ""} ${className}`}
        style={{ width: size, height: size }}
        loading="lazy"
        decoding="async"
        draggable={false}
      />
    );
  }
  const initial = Array.from(provider.shortName.trim())[0]?.toUpperCase() || "A";
  return (
    <span className={`provider-logo-fallback ${className}`} style={{ width: size, height: size, fontSize: size * 0.55 }}>
      {initial}
    </span>
  );
}

/**
 * V1.1.23（第 3 项）：头像 <img> 统一防破图组件 —— 加载失败（或 src 为空）自动回退到首字母圆圈 / 表情，
 * 不再在 iPhone 上显示难看的蓝「?」破图。src 变化时自动重试。
 */
export function SafeAvatarImg({
  src,
  className,
  style,
  fallback,
}: {
  src: string;
  className?: string;
  style?: React.CSSProperties;
  fallback: React.ReactNode;
}) {
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    setFailed(false);
  }, [src]);
  if (failed || !src) return <>{fallback}</>;
  return (
    <img
      src={src}
      alt=""
      className={className}
      style={style}
      loading="lazy"
      decoding="async"
      draggable={false}
      onError={() => setFailed(true)}
    />
  );
}

export function avatarText(acc: AccountRecord): string {
  if (acc.autoAlias) return "@";
  const clean = acc.alias.trim();
  const first = Array.from(clean)[0];
  return first ? first.toUpperCase() : "#";
}

export function AccountAvatar({
  acc,
  provider,
  size = 38,
  presence,
  showLogo = true,
  onAvatarClick,
}: {
  acc: AccountRecord;
  provider?: ProviderInfo | null;
  size?: number;
  presence?: AccountPresenceState;
  showLogo?: boolean;
  /** v39.7：Cue 账号可点击头像打开「换头像」弹窗（桌面侧栏 + iOS 列表）。 */
  onAvatarClick?: () => void;
}) {
  // v39.7：Cue 头像改回「每个 Agent 独立」——账号头像不再被账号级自定义头像覆盖，
  // 只显示账号自身 avatarUrl / 首字母；点 Cue 账号头像打开的是 Agent 头像选择弹窗。
  const av = resolveAccountAvatarUrl(acc);
  const inner = (
    <>
      {av ? (
        <SafeAvatarImg
          src={av}
          className="avatar-img"
          fallback={<span className="avatar-text">{avatarText(acc)}</span>}
        />
      ) : (
        <span className="avatar-text">{avatarText(acc)}</span>
      )}
      {showLogo && provider ? (
        <span className="avatar-badge">
          <ProviderLogo provider={provider} size={12} />
        </span>
      ) : null}
      {presence ? <span className={`presence-dot ${presence}`} title={presenceTitle(presence)} /> : null}
    </>
  );
  const cls = `avatar ${size <= 34 ? "avatar-sm" : ""} ${onAvatarClick ? "avatar-btn" : ""}`.trim();
  if (onAvatarClick) {
    return (
      <button
        type="button"
        className={cls}
        style={{ width: size, height: size }}
        title={acc.providerId === "cue" ? t("点击更换 Cue Agent 头像") : t("点击更换头像")}
        aria-label={acc.providerId === "cue" ? t("点击更换 Cue Agent 头像") : t("点击更换头像")}
        onClick={(ev) => {
          ev.stopPropagation();
          ev.preventDefault();
          onAvatarClick();
        }}
      >
        {inner}
      </button>
    );
  }
  return (
    <span className={cls} style={{ width: size, height: size }}>
      {inner}
    </span>
  );
}

/**
 * v36.1：群组合头像——清爽的苹果/微信风拼图网格（display: grid 等比居中），修复 v36 侧栏与群聊顶栏把头像挤成一竖排的问题。
 * - 1 人：单头像居中铺满；
 * - 2 人：左右并排（2 列 × 1 行）；
 * - 3 人：上 1 居中 + 下 2 并排（经典三角形拼图）；
 * - 4 人：2×2 田字格；
 * - 5–9 人：3×3 九宫格（最多取前 9 个）。
 */
export function GroupAvatar({
  snapshot,
  group,
  size = 38,
}: {
  snapshot: ManagerSnapshot;
  group: GroupChatRecord;
  size?: number;
}) {
  // v38（H7）：拆成「先算单元格数据 → 再渲染」两步；侧栏 GroupRow 直接拿算好的 cells，
  // 不再把整份 snapshot 传给每一行（避免每行缓存失效）。
  // v39.7：群聊拼图头像单元格直接取账号自身头像（Cue 头像为每个 Agent 独立，不再按账号级头像覆盖）。
  return <GroupAvatarCells cells={groupAvatarCells(snapshot, group)} size={size} />;
}

/** v38（H7）：群聊拼图头像的单元格数据（提前从 snapshot 解析，GroupRow 可按内容比较保持引用稳定）。 */
export interface GroupAvatarCell {
  key: string;
  avatarUrl: string;
  initial: string;
  provider?: ProviderInfo | null;
}

export function groupAvatarCells(
  snapshot: ManagerSnapshot,
  group: GroupChatRecord
): GroupAvatarCell[] {
  return group.members.slice(0, 9).map((m) => {
    const acc = snapshot.accounts.find((a) => a.providerId === m.providerId && a.uuid === m.uuid);
    const prov = snapshot.providers.find((p) => p.id === m.providerId);
    return {
      key: `${m.providerId}:${m.uuid}`,
      avatarUrl: acc ? (resolveAccountAvatarUrl(acc) ?? "") : "",
      initial: acc ? avatarText(acc) : "",
      provider: acc ? null : prov ?? null,
    };
  });
}

export function sameGroupAvatarCells(a: GroupAvatarCell[], b: GroupAvatarCell[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const x = a[i];
    const y = b[i];
    if (x.key !== y.key || x.avatarUrl !== y.avatarUrl || x.initial !== y.initial) return false;
    if ((x.provider?.id ?? "") !== (y.provider?.id ?? "") || (x.provider?.shortName ?? "") !== (y.provider?.shortName ?? "")) {
      return false;
    }
  }
  return true;
}

export const GroupAvatarCells = React.memo(function GroupAvatarCells({
  cells,
  size = 38,
}: {
  cells: GroupAvatarCell[];
  size?: number;
}) {
  const members = cells.slice(0, 9);
  const count = members.length;
  const pad = 2;
  const gap = count <= 1 ? 0 : count <= 2 ? 2 : count <= 4 ? 2 : 1;
  const inner = Math.max(8, size - pad * 2);
  const cols = count <= 1 ? 1 : count === 2 ? 2 : count === 3 ? 2 : count === 4 ? 2 : 3;
  const rows = count <= 2 ? 1 : count === 3 || count === 4 ? 2 : 3;
  const cell = Math.max(4, Math.floor((inner - gap * (cols - 1)) / cols));
  const layout = count <= 1 ? "g1" : count === 2 ? "g2" : count === 3 ? "g3" : count === 4 ? "g4" : "g9";
  const fontSize = Math.max(7, Math.round(cell * 0.5));
  return (
    <span
      className={`group-avatar ${layout}`}
      style={{
        width: size,
        height: size,
        padding: pad,
        gap,
        gridTemplateColumns: `repeat(${cols}, ${cell}px)`,
        gridTemplateRows: `repeat(${rows}, ${cell}px)`,
      }}
    >
      {members.map((c, i) => (
        <span
          key={c.key}
          className="group-avatar-cell"
          style={{
            width: cell,
            height: cell,
            fontSize,
            ...(layout === "g3" && i === 0 ? { gridColumn: "1 / -1", justifySelf: "center" } : null),
          }}
        >
          {c.avatarUrl ? (
            <SafeAvatarImg
              src={c.avatarUrl}
              className="avatar-img"
              fallback={
                c.initial ? (
                  <span className="group-avatar-initial">{c.initial}</span>
                ) : (
                  <ProviderLogo provider={c.provider} size={Math.max(6, Math.round(cell * 0.72))} />
                )
              }
            />
          ) : c.initial ? (
            <span className="group-avatar-initial">{c.initial}</span>
          ) : (
            <ProviderLogo provider={c.provider} size={Math.max(6, Math.round(cell * 0.72))} />
          )}
        </span>
      ))}
    </span>
  );
});

export function presenceTitle(state: AccountPresenceState): string {
  switch (state) {
    case "online":
      return t("在线可聊");
    case "offline":
      return t("需重登");
    case "limited":
      return t("已限额");
    case "low":
      return t("额度偏低");
    default:
      return t("待检测");
  }
}

export function PresenceDot({ state, title }: { state: AccountPresenceState; title?: string }) {
  return <span className={`presence-dot ${state}`} title={title ?? presenceTitle(state)} />;
}

// ---------- quota card ----------
export function QuotaBlock({
  showLabel,
  label,
  barPct,
  value,
  resetLine,
  tone,
  title,
}: {
  showLabel: boolean;
  label: string;
  barPct: number | null;
  value: string;
  resetLine: string;
  tone: QuotaStatus;
  title?: string;
}) {
  return (
    <div className="quota-block" title={title || undefined}>
      <div className="quota-head">
        <span className="quota-label">{showLabel ? label : ""}</span>
        <span className={`quota-value ${tone}`}>{value}</span>
      </div>
      {barPct !== null ? (
        <div className={`quota-track ${tone}`}>
          <div className={`quota-fill ${tone}`} style={{ width: `${Math.max(0, Math.min(100, barPct))}%` }} />
        </div>
      ) : (
        <div className="quota-track-spacer" />
      )}
      {resetLine ? <div className="quota-reset">{resetLine}</div> : null}
    </div>
  );
}

export function QuotaCard({
  detail,
  status,
  extraDepleted,
}: {
  detail: QuotaDetail;
  status: QuotaStatus;
  extraDepleted: boolean;
}) {
  const blocks = buildQuotaBlocks(detail, status, extraDepleted);
  return (
    <div className="quota-card">
      <QuotaBlock {...blocks.plan} />
      {blocks.extra ? <QuotaBlock {...blocks.extra} /> : null}
    </div>
  );
}

export function accountDisplayName(acc: AccountRecord): string {
  return localizeAccountAlias(acc.alias);
}

export function Spinner({ size = 14 }: { size?: number }) {
  return <span className="spinner" style={{ width: size, height: size }} aria-hidden="true" />;
}

export function EmptyState({ title, desc, children }: { title: string; desc?: string; children?: React.ReactNode }) {
  return (
    <div className="empty-state">
      <div className="empty-title">{title}</div>
      {desc ? <div className="empty-desc">{desc}</div> : null}
      {children ? <div className="empty-actions">{children}</div> : null}
    </div>
  );
}

/**
 * v38：设置页可折叠卡片（Apple / Helm 极简风）。点击整行标题栏展开/收起，右侧箭头旋转。
 * - `title`：左侧标题；`summary`：标题右侧摘要（如状态点 / 已选 X/6 项 / 可释放空间）；
 * - 默认收起时只占一行，展开后才渲染子内容（children 不会白白挂载）。
 */
export function CollapseCard({
  title,
  summary,
  open,
  onToggle,
  children,
  className = "",
}: {
  title: React.ReactNode;
  summary?: React.ReactNode;
  open: boolean;
  onToggle: () => void;
  children?: React.ReactNode;
  className?: string;
}) {
  return (
    <div className={`card collapse-card ${open ? "open" : ""} ${className}`.trim()}>
      <button type="button" className="collapse-head" aria-expanded={open} onClick={onToggle}>
        <span className="card-title collapse-title">{title}</span>
        <span className="collapse-head-right">
          {summary ? <span className="collapse-summary">{summary}</span> : null}
          <span className="collapse-chevron" aria-hidden="true">
            <Icon name="chevron-down" size={15} strokeWidth={2.2} />
          </span>
        </span>
      </button>
      {open ? <div className="collapse-body">{children}</div> : null}
    </div>
  );
}
