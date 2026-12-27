import { useEffect, useRef } from "react";

/**
 * v36.2 流畅度：原每 2 秒无条件 `fp.reload()` 轮询吃 CPU 的问题修复。
 * - 仅在页面可见（document.visibilityState === "visible"）且窗口聚焦（document.hasFocus()）时按 ms 间隔执行；
 * - 窗口切回前台 / 重新聚焦时立即补执行一次，保证状态不滞后；
 * - 后台 / 最小化 / 切到别的窗口时完全空转零开销。
 */
export function useActivePoll(fn: () => void, ms: number, enabled = true): void {
  const fnRef = useRef(fn);
  fnRef.current = fn;
  useEffect(() => {
    if (!enabled) return;
    const active = () => document.visibilityState === "visible" && document.hasFocus();
    const timer = window.setInterval(() => {
      if (active()) fnRef.current();
    }, ms);
    const onWake = () => {
      if (document.visibilityState === "visible") fnRef.current();
    };
    window.addEventListener("focus", onWake);
    document.addEventListener("visibilitychange", onWake);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onWake);
      document.removeEventListener("visibilitychange", onWake);
    };
  }, [enabled, ms]);
}
