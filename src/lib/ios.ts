import { useEffect, useRef } from "react";

/**
 * v36.2：iOS 详情页「左边缘右滑返回列表」手势。
 * 只在触摸起点位于屏幕左边缘 32px 内、且水平位移明显大于垂直位移时生效，不干扰正常滚动与长按；
 * 一旦识别成功在 touchend 触发 onBack（v37：返回主列表）。
 * 桌面端（非 platform-ios）不绑定任何监听，零开销。
 */
export function useIosEdgeSwipe(onBack: () => void, enabled: boolean): void {
  const cbRef = useRef(onBack);
  cbRef.current = onBack;
  useEffect(() => {
    if (!enabled || typeof window === "undefined") return;
    let startX = 0;
    let startY = 0;
    let tracking = false;
    let fired = false;
    const onStart = (ev: TouchEvent) => {
      if (ev.touches.length !== 1) return;
      const t = ev.touches[0];
      if (t.clientX > 32) return;
      startX = t.clientX;
      startY = t.clientY;
      tracking = true;
      fired = false;
    };
    const onMove = (ev: TouchEvent) => {
      if (!tracking || fired || ev.touches.length !== 1) return;
      const t = ev.touches[0];
      const dx = t.clientX - startX;
      const dy = Math.abs(t.clientY - startY);
      // 只认「向右滑且基本水平」的手势；识别后立即触发一次。
      if (dx > 72 && dx > dy * 1.6) {
        fired = true;
        tracking = false;
        try {
          cbRef.current();
        } catch {
          // ignore
        }
      } else if (dy > 36 && dy > Math.abs(dx)) {
        tracking = false;
      }
    };
    const onEnd = () => {
      tracking = false;
    };
    window.addEventListener("touchstart", onStart, { passive: true });
    window.addEventListener("touchmove", onMove, { passive: true });
    window.addEventListener("touchend", onEnd, { passive: true });
    window.addEventListener("touchcancel", onEnd, { passive: true });
    return () => {
      window.removeEventListener("touchstart", onStart);
      window.removeEventListener("touchmove", onMove);
      window.removeEventListener("touchend", onEnd);
      window.removeEventListener("touchcancel", onEnd);
    };
  }, [enabled]);
}

// ---------- v37：iOS 列表行左滑状态（避免与主 Tab 左右滑动冲突）----------
let iosRowSwipeActive = false;

/** 列表行正在左滑时置 true；主 Tab 滑动识别会立刻放弃，防止误切 Tab。 */
export function setIosRowSwipeActive(active: boolean): void {
  iosRowSwipeActive = active;
}

export function isIosRowSwipeActive(): boolean {
  return iosRowSwipeActive;
}

/**
 * v37：iOS 主 Tab 左右滑动切换（方向锁：垂直滚动不触发、列表行左滑不冲突、输入框 / 弹窗内不触发）。
 * prev / next 为相邻 Tab 的回调；在 enabled=false（如聊天全屏页）时不绑定任何监听。
 */
export function useIosTabSwipe(
  enabled: boolean,
  onPrev: (() => void) | null,
  onNext: (() => void) | null
): void {
  const prevRef = useRef(onPrev);
  prevRef.current = onPrev;
  const nextRef = useRef(onNext);
  nextRef.current = onNext;
  useEffect(() => {
    if (!enabled || typeof window === "undefined") return;
    let startX = 0;
    let startY = 0;
    let lastX = 0;
    let lock: "" | "h" | "v" = "";
    const reset = () => {
      lock = "";
      startX = 0;
      startY = 0;
      lastX = 0;
    };
    const onStart = (ev: TouchEvent) => {
      reset();
      if (ev.touches.length !== 1) {
        lock = "v";
        return;
      }
      if (isIosRowSwipeActive()) {
        lock = "v";
        return;
      }
      const target = ev.target as HTMLElement | null;
      if (target && typeof target.closest === "function") {
        if (target.closest("input, textarea, select, .mac-switch, .modal-scrim, .ios-swipe-actions, .ios-add-menu, .ios-sheet-scrim, .ios-batchbar, .ios-search-bar, .cue-avatar-modal-scrim")) {
          lock = "v";
          return;
        }
      }
      if (document.querySelector(".modal-scrim")) {
        lock = "v";
        return;
      }
      const t = ev.touches[0];
      startX = t.clientX;
      startY = t.clientY;
      lastX = startX;
    };
    const onMove = (ev: TouchEvent) => {
      if (lock === "v" || ev.touches.length !== 1) return;
      if (isIosRowSwipeActive()) {
        lock = "v";
        return;
      }
      const t = ev.touches[0];
      const dx = t.clientX - startX;
      const dy = t.clientY - startY;
      lastX = t.clientX;
      if (lock === "") {
        // 方向锁：先动够 10px 再判定；垂直方向优先（滚动列表绝不触发切 Tab）
        if (Math.abs(dx) < 10 && Math.abs(dy) < 10) return;
        if (Math.abs(dy) >= Math.abs(dx)) {
          lock = "v";
          return;
        }
        lock = "h";
      }
    };
    const onEnd = () => {
      if (lock === "h") {
        const dx = lastX - startX;
        if (dx <= -56) {
          if (nextRef.current) nextRef.current();
        } else if (dx >= 56) {
          if (prevRef.current) prevRef.current();
        }
      }
      reset();
    };
    window.addEventListener("touchstart", onStart, { passive: true });
    window.addEventListener("touchmove", onMove, { passive: true });
    window.addEventListener("touchend", onEnd, { passive: true });
    window.addEventListener("touchcancel", onEnd, { passive: true });
    return () => {
      window.removeEventListener("touchstart", onStart);
      window.removeEventListener("touchmove", onMove);
      window.removeEventListener("touchend", onEnd);
      window.removeEventListener("touchcancel", onEnd);
      reset();
    };
  }, [enabled]);
}

/** v39.7：当前是否有可编辑控件聚焦（iOS 软键盘弹起的前提条件）。 */
function iosHasEditableFocus(): boolean {
  if (typeof document === "undefined") return false;
  const el = document.activeElement as HTMLElement | null;
  if (!el) return false;
  const tag = el.tagName;
  if (tag === "TEXTAREA") return true;
  if (tag === "INPUT") {
    const type = (el.getAttribute("type") || "text").toLowerCase();
    return type !== "button" && type !== "checkbox" && type !== "radio" && type !== "file" && type !== "submit" && type !== "range";
  }
  return Boolean(el.isContentEditable);
}

/**
 * v37：iOS 键盘 / 可视视口适配。
 * 把 visualViewport 的可见高度与偏移写入 CSS 变量（--ios-vv-height / --ios-vv-top / --ios-kb-inset），
 * 并给 <html> 打上 data-ios-kb=1/0（键盘弹起时输入栏贴合键盘上方、不再额外垫底部安全区）。
 * v39.7：WKWebView 弹软键盘时布局视口 window.innerHeight 会跟着变矮（vv.height === innerHeight），
 * 旧算法 `innerHeight - vv.height - offsetTop` 恒为 0，data-ios-kb 永远落不到 1，输入栏仍垫着
 * 8 + 34(安全区) px 空白顶高消息。改为记录「无键盘基准高度 baseH」，用 baseH − 当前可见底边 判定键盘弹起。
 */
export function useIosViewportFit(enabled: boolean): void {
  useEffect(() => {
    if (!enabled || typeof window === "undefined") return;
    const vv = window.visualViewport;
    const root = document.documentElement;
    let raf = 0;
    let baseH = 0;
    const apply = () => {
      raf = 0;
      if (!vv) return;
      const h = Math.max(0, Math.round(vv.height));
      const top = Math.max(0, Math.round(vv.offsetTop));
      const innerH = Math.max(0, Math.round(window.innerHeight || 0));
      // 可见底边：取布局视口底边与可视视口底边中较小者（两种 WebView 行为都覆盖）。
      const visibleBottom = innerH > 0 ? Math.min(innerH, h + top) : h + top;
      // 基准高度：只在「更高」时才更新（键盘收起 / 旋转到更大尺寸时自动刷新）。
      const tallest = Math.max(innerH, h + top);
      if (tallest > baseH) baseH = tallest;
      // 键盘高度（估算）：基准高度 − 当前可见底边。
      const kb = Math.max(0, Math.round(baseH - visibleBottom));
      root.style.setProperty("--ios-vv-height", `${h}px`);
      root.style.setProperty("--ios-vv-top", `${top}px`);
      root.style.setProperty("--ios-kb-inset", `${kb}px`);
      // 键盘弹起 = 视口明显变矮(>90px) 且 有输入控件聚焦（避免横屏/分屏缩小被误判）。
      const open = kb > 90 && (iosHasEditableFocus() || top > 0);
      const nextFlag = open ? "1" : "0";
      if (root.dataset.iosKb !== nextFlag) root.dataset.iosKb = nextFlag;
    };
    const schedule = () => {
      if (!raf) raf = requestAnimationFrame(apply);
    };
    const onOrientation = () => {
      // 旋转屏幕后重新采样基准高度（下一帧按当前 innerHeight 重新设定）。
      baseH = 0;
      schedule();
    };
    const onFocusChange = () => {
      schedule();
      // iOS 键盘动画约 250–350ms，补两帧确保最终高度生效。
      window.setTimeout(schedule, 320);
    };
    apply();
    if (vv) {
      vv.addEventListener("resize", schedule);
      vv.addEventListener("scroll", schedule);
    }
    window.addEventListener("resize", schedule);
    window.addEventListener("orientationchange", onOrientation);
    document.addEventListener("focusin", onFocusChange, true);
    document.addEventListener("focusout", onFocusChange, true);
    return () => {
      if (raf) cancelAnimationFrame(raf);
      if (vv) {
        vv.removeEventListener("resize", schedule);
        vv.removeEventListener("scroll", schedule);
      }
      window.removeEventListener("resize", schedule);
      window.removeEventListener("orientationchange", onOrientation);
      document.removeEventListener("focusin", onFocusChange, true);
      document.removeEventListener("focusout", onFocusChange, true);
      root.style.removeProperty("--ios-vv-height");
      root.style.removeProperty("--ios-vv-top");
      root.style.removeProperty("--ios-kb-inset");
      delete root.dataset.iosKb;
    };
  }, [enabled]);
}
