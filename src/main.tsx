import React from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles.css";
import "./i18n";
import { loadProtoChatFont } from "./lib/protoFont";
import { applyTheme, loadSavedTheme } from "./lib/theme";

// Apply persisted appearance before first paint (no flash).
applyTheme(loadSavedTheme(), false);
loadProtoChatFont();

const container = document.getElementById("app");
if (container) {
  container.innerHTML = "";
  createRoot(container).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>
  );
  (window as unknown as { __maamAppMounted?: boolean }).__maamAppMounted = true;
}
