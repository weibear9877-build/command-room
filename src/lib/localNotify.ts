/**
 * v36.2：本地消息提醒（前端 / 本地新回复提示、本地通知与轻量震动反馈）。
 * 诚实边界：未签名自签 .ipa 无法启用苹果 APNs 远程后台推送；这里只在 App 处于前台/本地时按需提示，
 * 若系统/WebView 支持 Web Notification 且用户已授权则弹本地通知，否则退化为轻量震动（Android）。
 */

type NotificationCtor = {
  new (title: string, options?: { body?: string; tag?: string; silent?: boolean }): {
    close?: () => void;
  };
  permission?: string;
  requestPermission?: () => Promise<string>;
};

function notificationCtor(): NotificationCtor | null {
  try {
    const w = window as unknown as { Notification?: NotificationCtor };
    if (w.Notification && typeof w.Notification === "function") return w.Notification;
  } catch {
    // ignore
  }
  return null;
}

let lastNotifyAt = 0;

/** 轻量本地提示：已授权则弹本地通知 + 兼容设备轻量震动（节流 1.2 秒避免连发）。 */
export function notifyLocalReply(title: string, body: string): void {
  const now = Date.now();
  if (now - lastNotifyAt < 1200) return;
  lastNotifyAt = now;
  try {
    if (typeof navigator !== "undefined" && typeof navigator.vibrate === "function") {
      navigator.vibrate(30);
    }
  } catch {
    // ignore
  }
  try {
    const N = notificationCtor();
    if (N && N.permission === "granted") {
      const text = body.trim().slice(0, 120);
      const n = new N(title || "Helm", { body: text, tag: "helm-local-reply" });
      window.setTimeout(() => {
        try {
          n.close?.();
        } catch {
          // ignore
        }
      }, 6000);
    }
  } catch {
    // ignore
  }
}

/** 请求本地通知权限（需在用户手势里调用；不支持则返回 "unsupported"）。 */
export async function requestLocalNotifyPermission(): Promise<string> {
  const N = notificationCtor();
  if (!N || typeof N.requestPermission !== "function") return "unsupported";
  if (N.permission === "granted") return "granted";
  try {
    const res = await N.requestPermission();
    return String(res || "denied");
  } catch {
    return "unsupported";
  }
}

/** 当前是否已获得本地通知权限（未授权时仅轻量震动/角标，不弹通知）。 */
export function localNotifyPermission(): string {
  const N = notificationCtor();
  if (!N) return "unsupported";
  return String(N.permission || "default");
}
