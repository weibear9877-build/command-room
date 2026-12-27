import { useEffect, useRef } from "react";

/**
 * v36.2：iOS 详情页「左边缘右滑返回列表」手势。
 * 只在触摸起点位于屏幕左边缘 32px 内、且水平位移明显大于垂直位移时生效，不干扰正常滚动与长按；
 * 一旦识别成功在 touchend 触发 onBack（通常是展开侧栏账号列表抽屉）。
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
