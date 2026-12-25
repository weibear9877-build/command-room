import { setAppTheme } from "./ipc";

export type ThemeMode = "light" | "dark";

const THEME_STORAGE_KEY = "maam_theme_mode";

export function loadSavedTheme(): ThemeMode {
  try {
    const raw = localStorage.getItem(THEME_STORAGE_KEY);
    if (raw === "dark" || raw === "light") return raw;
    // Might be legacy "system"
    if (raw === "system") {
      return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
    }
  } catch {
    // ignore
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

export function applyTheme(mode: ThemeMode, syncBackend = true): void {
  document.documentElement.dataset.theme = mode;
  try {
    localStorage.setItem(THEME_STORAGE_KEY, mode);
  } catch {
    // ignore
  }
  if (syncBackend) {
    void setAppTheme(mode, mode === "dark").catch(() => {});
  }
}
