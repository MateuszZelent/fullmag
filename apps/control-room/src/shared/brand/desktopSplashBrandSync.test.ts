import { readFileSync } from "node:fs";
import path from "node:path";

import { describe, expect, it } from "vitest";

const controlRoomRoot = process.cwd();
const repoRoot = path.resolve(controlRoomRoot, "../..");
const publicBrandDir = path.join(controlRoomRoot, "public/brand");
const desktopFrontendDir = path.join(repoRoot, "apps/desktop/src-tauri/frontend");
const desktopBrandDir = path.join(desktopFrontendDir, "brand");

const SYNCED_BRAND_FILES = [
  "hybrid-assembly-renderer.mjs",
  "fullmag-logo-vector.svg",
  "fullmag-logo-mark-light.svg",
  "fullmag-mark-compact-dark.svg",
  "fullmag-mark-compact-light.svg",
] as const;

describe("desktop Tauri splash brand sync and HTML/CSP contract", () => {
  it("keeps apps/desktop/src-tauri/frontend/brand/* byte-identical to apps/control-room/public/brand/*", () => {
    for (const fileName of SYNCED_BRAND_FILES) {
      const sourceBytes = readFileSync(path.join(publicBrandDir, fileName));
      const desktopBytes = readFileSync(path.join(desktopBrandDir, fileName));
      expect(
        desktopBytes.equals(sourceBytes),
        `Desktop splash brand asset ${fileName} drifted from apps/control-room/public/brand/${fileName}`,
      ).toBe(true);
    }
  });

  it("satisfies Tauri CSP (zero inline scripts), Modern Web Guidance, and Photoshop splash layout rules", () => {
    const splashHtml = readFileSync(path.join(desktopFrontendDir, "splash.html"), "utf8");
    const indexHtml = readFileSync(path.join(desktopFrontendDir, "index.html"), "utf8");
    const splashJs = readFileSync(path.join(desktopFrontendDir, "splash.mjs"), "utf8");

    // Zero inline <script> bodies: every <script> tag must reference an external src and have an empty body.
    for (const html of [splashHtml, indexHtml]) {
      const scriptTags = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)];
      for (const [, attrs, body] of scriptTags) {
        expect(attrs).toMatch(/\bsrc="/);
        expect(body!.trim()).toBe("");
      }
    }

    // Distinct splash title so GUI harness only matches main window "Fullmag".
    expect(splashHtml).toContain("<title>Fullmag Startup</title>");
    expect(splashHtml).not.toContain("<title>Fullmag</title>");
    expect(indexHtml).not.toContain("Loading Fullmag…");

    // Modern Web Guidance: color-scheme, modulepreload, critical CSS containment, reduced motion/transparency, forced-colors.
    expect(splashHtml).toContain('<meta name="color-scheme" content="light dark" />');
    expect(splashHtml).toContain('<link rel="modulepreload" href="/brand/hybrid-assembly-renderer.mjs" />');
    expect(splashHtml).toContain('<script type="module" src="/splash.mjs"></script>');
    expect(splashHtml).toContain("contain: layout style paint;");
    expect(splashHtml).toContain("html[data-opaque-window]");
    expect(splashHtml).toContain("@media (prefers-color-scheme: light)");
    expect(splashHtml).toContain("@media (prefers-reduced-transparency: reduce)");
    expect(splashHtml).toContain("@media (prefers-reduced-motion: reduce)");
    expect(splashHtml).toContain("@media (forced-colors: active)");
    expect(splashHtml).toContain("@starting-style");
    expect(splashHtml).toContain("container-type: inline-size;");
    expect(splashHtml).toContain("translate: 100cqi;");
    expect(splashHtml).toContain("--progress-bar-indeterminate-animation-duration: 10s;");
    expect(splashHtml).toContain("::-webkit-progress-value");
    expect(splashHtml).toContain("::-moz-progress-bar");
    expect(splashHtml).toContain('role="status"');
    expect(splashHtml).toContain('aria-live="polite"');
    expect(splashHtml).toContain('data-splash-action="retry"');
    expect(splashHtml).toContain('data-splash-action="open-log"');
    expect(splashHtml).toContain('data-splash-action="quit"');
    // Feathered transparent backdrop must dissolve to transparent edges with no hard card border.
    expect(splashHtml).toContain('class="fm-splash-backdrop"');
    expect(splashHtml).toMatch(/\.fm-splash-card\s*\{[^}]*border:\s*0;[^}]*background:\s*transparent;/);
    expect(splashHtml).toContain("mask-composite: intersect;");
    // .fm-splash-aura must fill the stage with bounded elliptical gradients (no clipped pill box).
    expect(splashHtml).toMatch(/\.fm-splash-aura\s*\{[^}]*inset:\s*0;[^}]*radial-gradient\(ellipse /);
    expect(splashHtml).not.toContain("::view-transition-");

    // Tauri IPC handshake in splash.mjs without React or WebKitGTK-crashing View Transitions.
    expect(splashJs).toContain('import { createHybridAssemblyRenderer } from "/brand/hybrid-assembly-renderer.mjs";');
    expect(splashJs).not.toContain("react");
    expect(splashJs).not.toContain("startViewTransition");
    expect(splashJs).toContain("sawLiveEventAfterReadySent");
    expect(splashJs).toContain('"desktop-startup:state"');
    expect(splashJs).toContain('"desktop_splash_ready"');
    expect(splashJs).toContain('"desktop_splash_start_dragging"');
    expect(splashJs).toContain('"desktop_splash_retry"');
    expect(splashJs).toContain('"desktop_splash_open_log"');
    expect(splashJs).toContain('"desktop_splash_quit"');
    expect(splashJs).toContain('"desktop_splash_close_complete"');
    expect(splashJs).toContain("getAnimations");
  });
});
