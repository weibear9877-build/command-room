import React from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles.css";
import { ensureTranslationsLoaded } from "./i18n";
import { loadProtoChatFont } from "./lib/protoFont";
import { applyTheme, loadSavedTheme } from "./lib/theme";

// Apply persisted appearance before first paint (no flash).
applyTheme(loadSavedTheme(), false);
loadProtoChatFont();

const container = document.getElementById("app");
function mount(): void {
  if (!container) return;
  container.innerHTML = "";
  createRoot(container).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>
  );
  (window as unknown as { __maamAppMounted?: boolean }).__maamAppMounted = true;
}

// v39.7.5：中文模式立即挂载（英文词典不加载）；英文模式先按需加载词典再首帧渲染。
void ensureTranslationsLoaded().then(mount, mount);
