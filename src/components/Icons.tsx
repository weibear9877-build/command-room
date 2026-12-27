import React from "react";

export type IconName =
  | "search"
  | "plus"
  | "close"
  | "chevron-down"
  | "chevron-right"
  | "refresh"
  | "trash"
  | "edit"
  | "more"
  | "pin"
  | "send"
  | "stop"
  | "microphone"
  | "attach"
  | "minimize"
  | "maximize"
  | "restore"
  | "sun"
  | "moon"
  | "settings"
  | "fingerprint"
  | "fingerprint-desktop"
  | "fingerprint-mobile"
  | "globe"
  | "proto-chat"
  | "bolt"
  | "sort"
  | "sync"
  | "popout"
  | "power"
  | "copy"
  | "check"
  | "back"
  | "group"
  | "agent"
  | "history"
  | "download"
  | "chat"
  | "panel-left"
  | "chevron-left"
  | "shield"
  | "smartphone"
  | "contacts";

const PATHS: Record<IconName, React.ReactNode> = {
  // v39：iOS 输入框语音听写麦克风图标（Apple 风：圆头话筒 + 弧线托架 + 底座）。
  "microphone": (
    <>
      <rect x="9" y="2.6" width="6" height="11.4" rx="3" />
      <path d="M5.4 11.4a6.6 6.6 0 0 0 13.2 0" />
      <path d="M12 18v3.1M8.6 21.1h6.8" />
    </>
  ),
  "contacts": (
    <>
      <rect x="5" y="3" width="15" height="18" rx="2.6" />
      <path d="M2.8 7h2.2M2.8 12h2.2M2.8 17h2.2" />
      <circle cx="12.5" cy="9.6" r="2.1" />
      <path d="M8.8 15.6a3.7 3.7 0 0 1 7.4 0" />
    </>
  ),
  "smartphone": (
    <>
      <rect x="6" y="2.5" width="12" height="19" rx="2.5" />
      <path d="M10.5 18.2h3" />
    </>
  ),
  "panel-left": (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M9 4v16" />
    </>
  ),
  "chevron-left": <path d="m15 6-6 6 6 6" />,
  search: (
    <>
      <circle cx="11" cy="11" r="7" />
      <path d="m20 20-3.2-3.2" />
    </>
  ),
  plus: (
    <>
      <path d="M12 5v14M5 12h14" />
    </>
  ),
  close: (
    <>
      <path d="M6 6l12 12M18 6L6 18" />
    </>
  ),
  "chevron-down": <path d="m6 9 6 6 6-6" />,
  "chevron-right": <path d="m9 6 6 6-6 6" />,
  refresh: (
    <>
      <path d="M21 12a9 9 0 1 1-2.64-6.36" />
      <path d="M21 3v6h-6" />
    </>
  ),
  trash: (
    <>
      <path d="M3 6h18" />
      <path d="M8 6V4h8v2" />
      <path d="M19 6l-1 14H6L5 6" />
      <path d="M10 11v6M14 11v6" />
    </>
  ),
  edit: (
    <>
      <path d="M12 20h9" />
      <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" />
    </>
  ),
  more: (
    <>
      <circle cx="5" cy="12" r="1.6" fill="currentColor" stroke="none" />
      <circle cx="12" cy="12" r="1.6" fill="currentColor" stroke="none" />
      <circle cx="19" cy="12" r="1.6" fill="currentColor" stroke="none" />
    </>
  ),
  pin: (
    <>
      <path d="M12 17v5" />
      <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 1 1 0 0 0 1-1V4a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v1a1 1 0 0 0 1 1 1 1 0 0 1 1 1Z" />
    </>
  ),
  send: <path d="M12 19V5M5 12l7-7 7 7" />,
  stop: <rect x="7" y="7" width="10" height="10" rx="2" />,
  attach: <path d="M21.44 11.05 12.25 20.24a6 6 0 0 1-8.49-8.49l8.57-8.57a4 4 0 1 1 5.66 5.66l-8.58 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" />,
  minimize: <path d="M5 12h14" />,
  maximize: <rect x="5" y="5" width="14" height="14" rx="1.5" />,
  restore: (
    <>
      <rect x="7" y="7" width="12" height="12" rx="1.5" />
      <path d="M5 15V6a1 1 0 0 1 1-1h9" />
    </>
  ),
  sun: (
    <>
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41" />
    </>
  ),
  moon: <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79Z" />,
  settings: (
    <>
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
    </>
  ),
  // v38：设置左栏「电脑指纹内核」= 指纹 + 右下角小显示器角标；「手机指纹内核」= 指纹 + 右下角小手机角标。
  // 指纹本体缩放 0.625 为角标腾出右下角，并用 non-scaling-stroke 保持与其他设置图标一致的 1.8px 描边。
  "fingerprint-desktop": (
    <>
      <g transform="translate(0.75 0.75) scale(0.625)">
        <path vectorEffect="non-scaling-stroke" d="M12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4" />
        <path vectorEffect="non-scaling-stroke" d="M14 13.12c0 2.38 0 6.38-1 8.88" />
        <path vectorEffect="non-scaling-stroke" d="M17.29 21.02c.12-.6.43-2.3.5-3.02" />
        <path vectorEffect="non-scaling-stroke" d="M2 12a10 10 0 0 1 18-6" />
        <path vectorEffect="non-scaling-stroke" d="M2 16h.01" />
        <path vectorEffect="non-scaling-stroke" d="M21.8 16c.2-2 .131-5.354 0-6" />
        <path vectorEffect="non-scaling-stroke" d="M5 19.5C5.5 18 6 15 6 12a6 6 0 0 1 .34-2" />
        <path vectorEffect="non-scaling-stroke" d="M8.65 22c.21-.66.45-1.32.57-2" />
        <path vectorEffect="non-scaling-stroke" d="M9 6.8a6 6 0 0 1 9 5.2v2" />
      </g>
      <rect x="14.6" y="14.2" width="8" height="5.6" rx="1.3" />
      <path d="M18.6 19.8v1.6M16.4 22h4.4" />
    </>
  ),
  "fingerprint-mobile": (
    <>
      <g transform="translate(0.75 0.75) scale(0.625)">
        <path vectorEffect="non-scaling-stroke" d="M12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4" />
        <path vectorEffect="non-scaling-stroke" d="M14 13.12c0 2.38 0 6.38-1 8.88" />
        <path vectorEffect="non-scaling-stroke" d="M17.29 21.02c.12-.6.43-2.3.5-3.02" />
        <path vectorEffect="non-scaling-stroke" d="M2 12a10 10 0 0 1 18-6" />
        <path vectorEffect="non-scaling-stroke" d="M2 16h.01" />
        <path vectorEffect="non-scaling-stroke" d="M21.8 16c.2-2 .131-5.354 0-6" />
        <path vectorEffect="non-scaling-stroke" d="M5 19.5C5.5 18 6 15 6 12a6 6 0 0 1 .34-2" />
        <path vectorEffect="non-scaling-stroke" d="M8.65 22c.21-.66.45-1.32.57-2" />
        <path vectorEffect="non-scaling-stroke" d="M9 6.8a6 6 0 0 1 9 5.2v2" />
      </g>
      <rect x="16" y="13.4" width="6" height="9.8" rx="1.5" />
      <path d="M18.2 21.1h1.6" />
    </>
  ),
  fingerprint: (
    <>
      <path d="M12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4" />
      <path d="M14 13.12c0 2.38 0 6.38-1 8.88" />
      <path d="M17.29 21.02c.12-.6.43-2.3.5-3.02" />
      <path d="M2 12a10 10 0 0 1 18-6" />
      <path d="M2 16h.01" />
      <path d="M21.8 16c.2-2 .131-5.354 0-6" />
      <path d="M5 19.5C5.5 18 6 15 6 12a6 6 0 0 1 .34-2" />
      <path d="M8.65 22c.21-.66.45-1.32.57-2" />
      <path d="M9 6.8a6 6 0 0 1 9 5.2v2" />
    </>
  ),
  // v33.0：苹果 SF Symbols 风浏览器图标（Safari 指南针）：圆环 + 实心指针 + 中心点，与置顶/删除同笔触（1.8）。
  globe: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M15.75 8.25 13.72 13.72 8.25 15.75 10.28 10.28Z" fill="currentColor" fillOpacity="0.18" />
      <circle cx="12" cy="12" r="1.05" fill="currentColor" stroke="none" />
    </>
  ),
  // v33.0：苹果 SF Symbols 风「协议聊天」图标（圆润对话气泡 + 三个点），放在侧栏网页图标左侧。
  "proto-chat": (
    <>
      <path d="M12 4.1c-4.7 0-8.5 3.2-8.5 7.1 0 1.9 1.02 3.62 2.66 4.86L4.9 19.7l3.86-1.6c1.01.29 2.08.45 3.24.45 4.7 0 8.5-3.2 8.5-7.1S16.7 4.1 12 4.1Z" />
      <circle cx="8.6" cy="11.2" r="0.95" fill="currentColor" stroke="none" />
      <circle cx="12" cy="11.2" r="0.95" fill="currentColor" stroke="none" />
      <circle cx="15.4" cy="11.2" r="0.95" fill="currentColor" stroke="none" />
    </>
  ),
  bolt: <path d="M13 2 4 14h7l-1 8 9-12h-7l1-8Z" />,
  sort: (
    <>
      <path d="M3 6h12M3 12h8M3 18h5" />
      <path d="M17 4v16M14 17l3 3 3-3" />
    </>
  ),
  sync: (
    <>
      <path d="M21 4v6h-6" />
      <path d="M3 20v-6h6" />
      <path d="M4.5 9a8 8 0 0 1 13.2-3L21 10M20 15a8 8 0 0 1-13.2 3L3 14" />
    </>
  ),
  popout: (
    <>
      <path d="M15 3h6v6" />
      <path d="M10 14 21 3" />
      <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
    </>
  ),
  power: (
    <>
      <path d="M12 2v10" />
      <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
    </>
  ),
  copy: (
    <>
      <rect x="9" y="9" width="12" height="12" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </>
  ),
  check: <path d="m5 12 5 5L20 7" />,
  back: <path d="M19 12H5M12 19l-7-7 7-7" />,
  group: (
    <>
      <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
      <circle cx="9" cy="7" r="4" />
      <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
      <path d="M16 3.13a4 4 0 0 1 0 7.75" />
    </>
  ),
  agent: (
    <>
      <circle cx="12" cy="8" r="4" />
      <path d="M4 20a8 8 0 0 1 16 0" />
    </>
  ),
  history: (
    <>
      <path d="M3 12a9 9 0 1 0 3-6.7L3 8" />
      <path d="M3 3v5h5" />
      <path d="M12 7v5l3 2" />
    </>
  ),
  download: (
    <>
      <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
      <path d="M7 10l5 5 5-5M12 15V3" />
    </>
  ),
  chat: <path d="M21 15a2 2 0 0 1-2 2H8l-5 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2Z" />,
  shield: <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z" />,
};

export function Icon({ name, size = 16, className, strokeWidth = 1.8 }: { name: IconName; size?: number; className?: string; strokeWidth?: number }) {
  return (
    <svg
      className={className ? `icon ${className}` : "icon"}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={strokeWidth}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {PATHS[name]}
    </svg>
  );
}

export type IosTabIconName = "messages" | "contacts" | "sync" | "settings";

/**
 * v38（需求 16）：iOS 底部四 Tab 专用 Apple SF Symbols 极简风图标。
 * - 未选中（active=false）：统一 1.65 细描边纯线性，干净克制；
 * - 选中（active=true）：填充 / 加粗的清晰态（message.fill / person.2.fill / 粗箭头 / gearshape.fill）。
 * 仅用于 IosTabBar，桌面端原有 Icon 不变。
 */
export function IosTabIcon({
  name,
  size = 25,
  active,
}: {
  name: IosTabIconName;
  size?: number;
  active: boolean;
}) {
  const sw = active ? 2.05 : 1.65;
  const fill = active ? "currentColor" : "none";
  return (
    <svg
      className={`icon ios-tab-svg ${active ? "active" : ""}`}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={sw}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === "messages" ? (
        // SF Symbol message / message.fill：圆润气泡 + 左下小尾
        <>
          <path
            d="M12 4.3c-4.7 0-8.5 3.15-8.5 7.05 0 1.92 1.01 3.65 2.66 4.9L4.9 19.85l3.95-1.68c.99.28 2.05.43 3.15.43 4.7 0 8.5-3.15 8.5-7.05S16.7 4.3 12 4.3Z"
            fill={fill}
          />
          {!active ? (
            <path d="M8.8 11.3h.01M12 11.3h.01M15.2 11.3h.01" strokeWidth={2.1} />
          ) : null}
        </>
      ) : null}
      {name === "contacts" ? (
        // SF Symbol person.2 / person.2.fill：主人物 + 右侧次级人物肩线
        <>
          <circle cx="9.1" cy="8.1" r="3.45" fill={fill} />
          <path
            d="M2.9 19.5c.5-3.2 2.95-5.05 6.2-5.05s5.7 1.85 6.2 5.05Z"
            fill={fill}
          />
          <path d="M15.35 5.15a3.1 3.1 0 0 1 0 5.9" />
          <path d="M17.5 14.5c1.85.55 3.1 2 3.55 4.3" />
        </>
      ) : null}
      {name === "sync" ? (
        // SF Symbol arrow.triangle.2.circlepath：两条环形箭头
        <>
          <path d="M5.3 9.1a7.4 7.4 0 0 1 13.9-.85" />
          <path d="M19.45 4.45v3.95h-3.95" />
          <path d="M18.7 14.9a7.4 7.4 0 0 1-13.9.85" />
          <path d="M4.55 19.55v-3.95h3.95" />
        </>
      ) : null}
      {name === "settings" ? (
        // SF Symbol gearshape / gearshape.fill：圆环 + 8 齿，选中态实心
        <>
          <path
            d="M12 5.2a6.8 6.8 0 1 0 0 13.6 6.8 6.8 0 0 0 0-13.6Zm0 4.2a2.6 2.6 0 1 0 0 5.2 2.6 2.6 0 0 0 0-5.2Z"
            fillRule="evenodd"
            clipRule="evenodd"
            fill={fill}
          />
          <path d="M12 5.2V2.5M18.8 12h2.7M12 18.8v2.7M5.2 12H2.5" />
          <path d="m16.81 7.19 1.91-1.91M16.81 16.81l1.91 1.91M7.19 16.81l-1.91 1.91M7.19 7.19 5.28 5.28" />
        </>
      ) : null}
    </svg>
  );
}
