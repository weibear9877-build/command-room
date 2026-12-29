import React, { useEffect, useRef, useState } from "react";
import { setIosRowSwipeActive } from "../lib/ios";
import { Icon, type IconName } from "./Icons";

/**
 * v37：iOS 微信风列表行左滑快捷操作。
 * - 只支持「左滑露出操作按钮」（置顶 / 账号设置，由调用方传入 actions）；
 * - 方向锁：先判定水平/垂直，垂直滚动不拦截不干扰；
 * - 滑动中通知全局 setIosRowSwipeActive(true)，与主 Tab 左右滑动切换互不冲突；
 * - 同一时刻由父级只保持一行 open（WeChat 行为：点已展开的行先收起）。
 */
export interface IosSwipeAction {
  key: string;
  label: string;
  icon: IconName;
  /** 额外 className（如 "pin active" / "settings"）。 */
  className?: string;
  onClick: () => void;
}

const ACTION_WIDTH = 76;

export function IosSwipeRow({
  open,
  onOpenChange,
  actions,
  className = "",
  onClick,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  actions: IosSwipeAction[];
  className?: string;
  onClick?: () => void;
  children: React.ReactNode;
}) {
  const fgRef = useRef<HTMLDivElement | null>(null);
  const openRef = useRef(open);
  openRef.current = open;
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;
  const suppressClickRef = useRef(false);
  const [dragX, setDragX] = useState<number | null>(null);
  const totalW = actions.length * ACTION_WIDTH;

  useEffect(() => {
    const el = fgRef.current;
    if (!el) return;
    let startX = 0;
    let startY = 0;
    let baseX = 0;
    let lock: "" | "h" | "v" = "";
    let cur = 0;
    const onStart = (ev: TouchEvent) => {
      if (ev.touches.length !== 1) {
        lock = "v";
        return;
      }
      const t = ev.touches[0];
      startX = t.clientX;
      startY = t.clientY;
      baseX = openRef.current ? -totalW : 0;
      cur = baseX;
      lock = "";
    };
    const onMove = (ev: TouchEvent) => {
      if (lock === "v" || ev.touches.length !== 1) return;
      const t = ev.touches[0];
      const dx = t.clientX - startX;
      const dy = t.clientY - startY;
      if (lock === "") {
        if (Math.abs(dx) < 10 && Math.abs(dy) < 10) return;
        if (Math.abs(dy) * 1.2 >= Math.abs(dx)) {
          lock = "v";
          return;
        }
        lock = "h";
        setIosRowSwipeActive(true);
      }
      // 水平拖动：限制在 [-totalW, 0]
      cur = Math.max(-totalW, Math.min(0, baseX + dx));
      setDragX(cur);
    };
    const finish = () => {
      const wasH = lock === "h";
      lock = "";
      if (wasH) {
        setIosRowSwipeActive(false);
        setDragX(null);
        suppressClickRef.current = true;
        window.setTimeout(() => {
          suppressClickRef.current = false;
        }, 80);
        const shouldOpen = cur <= -(totalW * 0.35);
        if (shouldOpen !== openRef.current) onOpenChangeRef.current(shouldOpen);
      }
    };
    el.addEventListener("touchstart", onStart, { passive: true });
    el.addEventListener("touchmove", onMove, { passive: true });
    el.addEventListener("touchend", finish, { passive: true });
    el.addEventListener("touchcancel", finish, { passive: true });
    return () => {
      el.removeEventListener("touchstart", onStart);
      el.removeEventListener("touchmove", onMove);
      el.removeEventListener("touchend", finish);
      el.removeEventListener("touchcancel", finish);
      setIosRowSwipeActive(false);
    };
  }, [totalW]);

  const offset = dragX !== null ? dragX : open ? -totalW : 0;
  return (
    <div className={`ios-swipe-row ${className}`}>
      <div
        className="ios-swipe-actions"
        aria-hidden={!open}
        style={{ visibility: open || dragX !== null ? "visible" : "hidden" }}
      >
        {actions.map((a) => (
          <button
            key={a.key}
            type="button"
            className={`ios-swipe-action ${a.className ?? ""}`}
            tabIndex={open ? 0 : -1}
            onClick={(ev) => {
              ev.stopPropagation();
              onOpenChange(false);
              a.onClick();
            }}
          >
            <Icon name={a.icon} size={17} strokeWidth={2} />
            <span>{a.label}</span>
          </button>
        ))}
      </div>
      <div
        ref={fgRef}
        className={`ios-swipe-fg ${dragX !== null ? "dragging" : ""}`}
        style={{ transform: `translate3d(${offset}px, 0, 0)` }}
        onClick={(ev) => {
          if (suppressClickRef.current) {
            suppressClickRef.current = false;
            ev.stopPropagation();
            ev.preventDefault();
            return;
          }
          if (open) {
            onOpenChange(false);
            return;
          }
          onClick?.();
        }}
      >
        {children}
      </div>
    </div>
  );
}
