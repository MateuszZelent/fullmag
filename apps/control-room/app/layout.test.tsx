import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";

const source = readFileSync(new URL("./layout.tsx", import.meta.url), "utf8");
const prepaintSource = readFileSync(
  new URL("../src/design/theme/ThemePrepaintScript.tsx", import.meta.url),
  "utf8",
);
const appRoot = join(process.cwd());

describe("RootLayout theme bootstrap", () => {
  it("applies the saved theme before paint without temporary browser config or client script warnings", () => {
    expect(source).toContain("<ThemeProvider>{children}</ThemeProvider>");
    expect(source).not.toContain("window.__FULLMAG_CONFIG__");
    expect(source).not.toContain("next/script");
    expect(source).not.toContain("beforeInteractive");
    expect(source).not.toContain("disablePerformanceDiagnostics: false");
    expect(source).not.toContain("<script");
    expect(source).toContain('<meta name="color-scheme" content="light dark" />');
    expect(source.indexOf('<meta name="color-scheme" content="light dark" />')).toBeLessThan(
      source.indexOf("<ThemePrepaintScript />"),
    );
    expect(source).toContain("<ThemePrepaintScript />");
    expect(prepaintSource).toContain("useServerInsertedHTML");
    expect(prepaintSource).toContain('id="fm-theme-prepaint"');
    expect(prepaintSource).toContain("THEME_BOOTSTRAP_SCRIPT");
    expect(prepaintSource).toContain("dangerouslySetInnerHTML");
    expect(prepaintSource).toContain("return null;");
  });

  it("tolerates browser extensions adding attributes to the document body", () => {
    expect(source).toContain("<body suppressHydrationWarning>");
  });

  it("uses the project-root client instrumentation hook for early diagnostics", () => {
    expect(existsSync(join(appRoot, "instrumentation-client.ts"))).toBe(true);
  });
});

it("serves the fallback favicon as a static icon without compiling a Next route", () => {
  expect(existsSync(join(appRoot, "app", "favicon.ico", "route.ts"))).toBe(false);
  const icon = readFileSync(join(appRoot, "public", "favicon.ico"));
  expect(icon.subarray(0, 4).toString("hex")).toBe("00000100");
  expect(icon.readUInt16LE(4)).toBeGreaterThan(0);
});
