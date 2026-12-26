import React, { useEffect } from "react";
import type { AccountRecord, ProviderInfo, QuotaDetail } from "../types";
import { Icon, type IconName } from "./Icons";
import {
  buildQuotaBlocks,
  localizeAccountAlias,
  resolveAccountAvatarUrl,
  type AccountPresenceState,
  type QuotaStatus,
} from "../lib/quota";
import { t } from "../i18n";

// ---------- modal ----------
export function Modal({
  children,
  onClose,
  width = 560,
  className = "",
  dismissable = true,
}: {
  children: React.ReactNode;
  onClose: () => void;
  width?: number | string;
  className?: string;
  dismissable?: boolean;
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
      className="modal-scrim"
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget && dismissable) onClose();
      }}
    >
      <div className={`modal-card ${className}`} style={{ width }} role="dialog" aria-modal="true">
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
}: {
  acc: AccountRecord;
  provider?: ProviderInfo | null;
  size?: number;
  presence?: AccountPresenceState;
  showLogo?: boolean;
}) {
  const av = resolveAccountAvatarUrl(acc);
  return (
    <span className={`avatar ${size <= 34 ? "avatar-sm" : ""}`} style={{ width: size, height: size }}>
      {av ? <img src={av} alt="" className="avatar-img" draggable={false} /> : <span className="avatar-text">{avatarText(acc)}</span>}
      {showLogo && provider ? (
        <span className="avatar-badge">
          <ProviderLogo provider={provider} size={12} />
        </span>
      ) : null}
      {presence ? <span className={`presence-dot ${presence}`} title={presenceTitle(presence)} /> : null}
    </span>
  );
}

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
