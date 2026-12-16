// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ThemeProvider } from "@/design/theme/ThemeProvider";
import { KernelProvider } from "@/kernel/KernelProvider";

import AppMenuModule, { HomeHeaderThemeToggle } from "./AppMenuModule";

afterEach(() => {
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.themePreference;
  vi.unstubAllGlobals();
});

describe("AppMenuModule /home 1-click theme switcher", () => {
  it("renders the 1-click Light / Dark theme toggle in the /home top app bar", () => {
    const html = renderToStaticMarkup(
      <ThemeProvider>
        <KernelProvider>
          <AppMenuModule />
        </KernelProvider>
      </ThemeProvider>,
    );

    expect(html).toContain('class="fm-header-shell"');
    expect(html).toContain('data-home-header="true"');
    expect(html).toContain('data-action="toggle-home-theme"');
    expect(html).toContain("Switch to light theme (Catppuccin Latte)");
  });

  it("toggles between Catppuccin Mocha (dark) and Catppuccin Latte (light) in one click", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);

    try {
      await act(async () => {
        root.render(
          <ThemeProvider>
            <HomeHeaderThemeToggle />
          </ThemeProvider>,
        );
      });

      const button = () =>
        host.querySelector<HTMLButtonElement>('[data-action="toggle-home-theme"]');
      const initialMode = button()?.getAttribute("data-theme-mode");
      expect(initialMode === "dark" || initialMode === "light").toBe(true);

      await act(async () => {
        button()?.click();
      });
      const toggledMode = initialMode === "dark" ? "light" : "dark";
      expect(button()?.getAttribute("data-theme-mode")).toBe(toggledMode);
      expect(document.documentElement.dataset.theme).toBe(toggledMode);

      await act(async () => {
        button()?.click();
      });
      expect(button()?.getAttribute("data-theme-mode")).toBe(initialMode);
      expect(document.documentElement.dataset.theme).toBe(initialMode);
    } finally {
      await act(async () => root.unmount());
      host.remove();
    }
  });
});
