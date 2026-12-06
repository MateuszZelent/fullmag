import { useCallback, useEffect, useState } from "react";

export type PortalTheme = "dark" | "light";

const STORAGE_KEY = "testlab.theme.v1";

function readInitialTheme(): PortalTheme {
  if (typeof window === "undefined") return "dark";
  try {
    const stored = window.localStorage.getItem(STORAGE_KEY);
    if (stored === "light" || stored === "dark") return stored;
  } catch {
    // Ignore storage read errors.
  }
  return "dark";
}

export function useTheme(): { theme: PortalTheme; toggleTheme: () => void; setTheme: (t: PortalTheme) => void } {
  const [theme, setThemeState] = useState<PortalTheme>(readInitialTheme);

  useEffect(() => {
    const root = document.documentElement;
    root.setAttribute("data-theme-switching", "true");
    root.setAttribute("data-theme", theme);
    try {
      window.localStorage.setItem(STORAGE_KEY, theme);
    } catch {
      // Ignore storage write errors.
    }
    const raf = window.requestAnimationFrame(() => {
      root.removeAttribute("data-theme-switching");
    });
    return () => window.cancelAnimationFrame(raf);
  }, [theme]);

  const setTheme = useCallback((next: PortalTheme) => {
    setThemeState(next);
  }, []);

  const toggleTheme = useCallback(() => {
    setThemeState((prev) => (prev === "dark" ? "light" : "dark"));
  }, []);

  return { theme, toggleTheme, setTheme };
}
