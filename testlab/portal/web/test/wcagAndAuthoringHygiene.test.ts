import test from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import {
  applyMx3SourceEditToCriteria,
  createEditableAssertionRow,
  toEditableRows,
  updateEditableAssertion,
} from "../src/model/studyDefinitionDraft.ts";
import {
  buildGitHubOAuthStartHref,
  formatPolishCount,
  parseNumericDraft,
} from "../src/model/v2Helpers.ts";

function parseHexRgb(hex: string): [number, number, number] {
  const clean = hex.replace("#", "").trim();
  const full =
    clean.length === 3
      ? clean
          .split("")
          .map((ch) => ch + ch)
          .join("")
      : clean;
  return [
    Number.parseInt(full.slice(0, 2), 16),
    Number.parseInt(full.slice(2, 4), 16),
    Number.parseInt(full.slice(4, 6), 16),
  ];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const lin = (c: number) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrastRatio(fgHex: string, bgHex: string): number {
  const l1 = relativeLuminance(parseHexRgb(fgHex));
  const l2 = relativeLuminance(parseHexRgb(bgHex));
  const [bright, dark] = l1 >= l2 ? [l1, l2] : [l2, l1];
  return (bright + 0.05) / (dark + 0.05);
}

test("EditableAssertionRow keeps identical rowKey when assertion_id changes (B-02, RF-5)", () => {
  const row = createEditableAssertionRow({ assertion_id: "m1", kind: "numeric.close" } as any);
  const updated = { ...row, assertion_id: "demag_energy_err" };
  const updatedViaHelper = updateEditableAssertion(row, { assertion_id: "demag_energy_err" });
  assert.ok(row.rowKey.length >= 8);
  assert.equal(updated.rowKey, row.rowKey);
  assert.equal(updatedViaHelper.rowKey, row.rowKey);

  const [fromList] = toEditableRows([
    {
      assertion_id: "solver_ok",
      step_id: "s1",
      kind: "solver.completed",
    },
  ]);
  assert.ok((fromList?.rowKey.length ?? 0) >= 8);
});

test("editing reference.mx3 marks extracted criteria stale without erasing hand-tuned atol/rtol (M-03, RF-5)", () => {
  const existing = [
    {
      ...createEditableAssertionRow({ assertion_id: "mx", atol: 2e-5, rtol: 1e-4 } as any),
      sourceOrigin: "mx3_expect" as const,
    },
    {
      ...createEditableAssertionRow({ assertion_id: "manual_energy", atol: "1e-20", rtol: "1e-3" } as any),
      sourceOrigin: "manual" as const,
    },
  ];
  const afterComment = applyMx3SourceEditToCriteria(
    existing,
    '// comment added\nexpect("mx", m.Comp(0).Average(), 0, 1e-3)',
  );
  assert.equal(afterComment.length, 2);
  assert.equal(afterComment[0]!.atol, 2e-5);
  assert.equal(afterComment[0]!.rtol, 1e-4);
  assert.equal(afterComment[0]!.staleFromMx3, true);
  assert.equal(Boolean(afterComment[1]!.staleFromMx3), false);

  const baseline = 'expect("mx", m.Comp(0).Average(), 0, 1e-3)';
  const reverted = applyMx3SourceEditToCriteria(afterComment, baseline, baseline);
  assert.equal(reverted[0]!.staleFromMx3, false);
});

test("testlab.css contains zero raw low-contrast Tailwind status hexes and defines .tl-alert--warn (B-08, B-09)", () => {
  const stylesDir = new URL("../src/styles/", import.meta.url);
  const cssFiles = readdirSync(stylesDir).filter((f) => f.endsWith(".css"));
  for (const file of cssFiles) {
    const content = readFileSync(new URL(file, stylesDir), "utf8");
    for (const forbidden of ["#fbbf24", "#4ade80", "#38bdf8", "#f87171"]) {
      assert.equal(
        content.toLowerCase().includes(forbidden),
        false,
        `Forbidden low-contrast hex ${forbidden} still in ${file}`,
      );
    }
    for (const undefinedVar of [
      "--fm-bg-base",
      "--fm-surface-subtle",
      "--fm-accent-border",
      "--fm-space-2-5",
    ]) {
      assert.equal(
        content.includes(undefinedVar),
        false,
        `Undefined CSS token ${undefinedVar} still referenced in ${file}`,
      );
    }
  }

  const css = readFileSync(new URL("../src/styles/testlab.css", import.meta.url), "utf8");
  assert.ok(css.includes(".tl-alert--warn"));
  assert.ok(css.includes(".tl-alert--danger"));
  assert.ok(css.includes(".tl-alert--info"));

  const hubUpdateModal = readFileSync(
    new URL("../src/components/HubUpdateModal.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(hubUpdateModal.includes("--fm-surface-subtle"), false);
});

test("Catppuccin Mocha and Latte semantic status text tokens satisfy WCAG 2.2 AA >= 4.5:1 (B-09)", () => {
  // Dark (Mocha) status text tokens on --fm-bg-panel (#161622 and portal #1b1b2b)
  for (const bg of ["#161622", "#1b1b2b"]) {
    for (const fg of ["#89b4fa", "#a6e3a1", "#f9e2af", "#f592ad", "#89dceb"]) {
      assert.ok(
        contrastRatio(fg, bg) >= 4.5,
        `Mocha token ${fg} on ${bg} contrast ${contrastRatio(fg, bg).toFixed(2)} < 4.5`,
      );
    }
  }
  // Dark inverse text (#11111b) on solid --fm-danger (#f38ba8) >= 4.5:1 (8.10:1)
  assert.ok(contrastRatio("#11111b", "#f38ba8") >= 4.5);

  // Light (Latte) status text tokens on --fm-bg-panel (#f5f6fa and portal #ffffff)
  for (const bg of ["#f5f6fa", "#ffffff"]) {
    for (const fg of ["#044ee0", "#256b15", "#865006", "#b4082d", "#036397", "#174eba", "#04634d", "#89420c", "#ad1f3a"]) {
      assert.ok(
        contrastRatio(fg, bg) >= 4.5,
        `Latte token ${fg} on ${bg} contrast ${contrastRatio(fg, bg).toFixed(2)} < 4.5`,
      );
    }
  }
  // Light inverse text (#eff1f5) on solid --fm-danger (#d20f39) >= 4.5:1
  assert.ok(contrastRatio("#eff1f5", "#d20f39") >= 4.5);
});

test("OAuth deep-link preserves query string and Polish flexion formats counts (M-02, M-06)", () => {
  assert.equal(
    buildGitHubOAuthStartHref("/?scenario=mx3-demagcube&tab=variants"),
    "/api/auth/github/start?return_to=%2F%3Fscenario%3Dmx3-demagcube%26tab%3Dvariants",
  );
  assert.equal(buildGitHubOAuthStartHref("/"), "/api/auth/github/start");
  assert.equal(buildGitHubOAuthStartHref("//evil.invalid/phish"), "/api/auth/github/start");
  assert.equal(buildGitHubOAuthStartHref("https://evil.invalid"), "/api/auth/github/start");

  assert.equal(formatPolishCount(1, ["symulację", "symulacje", "symulacji"]), "1 symulację");
  assert.equal(formatPolishCount(4, ["symulację", "symulacje", "symulacji"]), "4 symulacje");
  assert.equal(formatPolishCount(5, ["symulację", "symulacje", "symulacji"]), "5 symulacji");
  assert.equal(formatPolishCount(12, ["symulację", "symulacje", "symulacji"]), "12 symulacji");
  assert.equal(formatPolishCount(22, ["symulację", "symulacje", "symulacji"]), "22 symulacje");
});

test("NumericDraftInput parser supports free Backspace empty draft, scientific notation, and bounds (M-03)", () => {
  assert.equal(parseNumericDraft(""), null);
  assert.equal(parseNumericDraft("   "), null);
  assert.equal(parseNumericDraft("1e-"), null);
  assert.equal(parseNumericDraft("2.5e-5"), 2.5e-5);
  assert.equal(parseNumericDraft("1,25", { min: 1.05, max: 2.5 }), 1.25);
  assert.equal(parseNumericDraft("0.4", { min: 0.5 }), null);
  assert.equal(parseNumericDraft("12", { max: 10 }), null);
  assert.equal(parseNumericDraft("3.5", { integer: true }), null);
  assert.equal(parseNumericDraft("16", { integer: true, min: 1 }), 16);
});

test("FullmagCodeEditor keeps Tab/Shift+Tab free for keyboard navigation and releases focus on Escape (B-11)", () => {
  const editorSrc = readFileSync(
    new URL("../src/components/FullmagCodeEditor.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(editorSrc.includes("indentWithTab"), false);
  assert.ok(editorSrc.includes("// Keep Tab and Shift+Tab available for keyboard navigation."));
  assert.ok(editorSrc.includes('key: "Escape"'));
  assert.ok(editorSrc.includes("contentDOM.blur()"));
});

test("workspace budget on 1440x900 keeps >= 580px stage height, 600px split-editor threshold, and back-to-study navigation (B-12, M-04)", () => {
  const testlabCss = readFileSync(new URL("../src/styles/testlab.css", import.meta.url), "utf8");
  assert.equal(
    testlabCss.includes("study-stage (inline-size < 780px)"),
    false,
    "Stale 780px split-editor threshold must be lowered to 600px",
  );
  assert.ok(testlabCss.includes("@container study-stage (inline-size < 600px)"));

  const navCss = readFileSync(new URL("../src/styles/navigation.css", import.meta.url), "utf8");
  const dockMinHeightMatch = navCss.match(/\.tl-dock-bottom\s*\{[^}]*min-height:\s*(\d+)px/);
  assert.ok(dockMinHeightMatch, "Expected .tl-dock-bottom min-height in navigation.css");
  assert.ok(
    Number(dockMinHeightMatch[1]) <= 32,
    `Expected collapsed BottomDock min-height <= 32px, got ${dockMinHeightMatch[1]}px`,
  );

  const runPipelineSrc = readFileSync(
    new URL("../src/components/RunPipelineView.tsx", import.meta.url),
    "utf8",
  );
  assert.ok(runPipelineSrc.includes("<ArrowLeft"));
  assert.ok(runPipelineSrc.includes("<span>Wróć do badania</span>"));
  assert.equal(runPipelineSrc.includes("← Wróć do badania"), false);
});

test("ConfirmDialog reconciles modal open state via useLayoutEffect, closes on unmount, and intercepts native onCancel Escape synchronously", () => {
  const confirmDialogSrc = readFileSync(
    new URL("../src/components/ConfirmDialog.tsx", import.meta.url),
    "utf8",
  );
  assert.ok(
    confirmDialogSrc.includes("useLayoutEffect"),
    "ConfirmDialog must reconcile <dialog> open state synchronously via useLayoutEffect",
  );
  assert.equal(
    /\buseEffect\b/.test(confirmDialogSrc),
    false,
    "ConfirmDialog must not defer <dialog> open/close reconciliation to passive useEffect",
  );
  assert.ok(
    confirmDialogSrc.includes("onCancel={"),
    "ConfirmDialog <dialog> must intercept native cancel events via onCancel",
  );
  assert.ok(
    confirmDialogSrc.includes("if (event.target !== event.currentTarget) return;"),
    "ConfirmDialog onCancel must ignore bubbled cancel events from nested elements",
  );
  assert.ok(
    confirmDialogSrc.includes("event.preventDefault()"),
    "ConfirmDialog onCancel must prevent uncontrolled native dialog close before React updates state",
  );
  assert.ok(
    confirmDialogSrc.includes("event.stopPropagation()"),
    "ConfirmDialog onCancel must stop propagation to any enclosing PortalDialog",
  );
  assert.ok(
    confirmDialogSrc.includes("props.onCancel()"),
    "ConfirmDialog onCancel must invoke props.onCancel() synchronously",
  );
  assert.ok(
    confirmDialogSrc.includes("return () =>"),
    "ConfirmDialog must close an open <dialog> on unmount so conditionally mounted confirmations restore focus",
  );
});

test("attempt log viewer follows light/dark theme tokens with WCAG 2.2 AA contrast and color-scheme metadata", () => {
  const indexHtml = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  assert.match(
    indexHtml,
    /<meta\s+name="color-scheme"\s+content="light dark"\s*\/?>/i,
    "index.html must declare color-scheme meta for both light and dark themes",
  );

  const testlabCss = readFileSync(new URL("../src/styles/testlab.css", import.meta.url), "utf8");
  const startIdx = testlabCss.indexOf(".tl-log-console-card {");
  const endIdx = testlabCss.indexOf(".tl-section-kicker {", startIdx);
  assert.ok(startIdx >= 0 && endIdx > startIdx, "Expected .tl-log-console-card section in testlab.css");
  const logSection = testlabCss.slice(startIdx, endIdx);

  for (const hardcodedHex of [
    "#0d1117",
    "#161b22",
    "#1f2630",
    "#e6edf3",
    "#8b949e",
    "#fca5a5",
    "#7dd3fc",
    "#c4b5fd",
    "#86efac",
    "#98a2b1",
    "#cbd5e1",
    "#ddd6fe",
    "#bae6fd",
    "#fecaca",
    "#bbf7d0",
    "#94a3b8",
  ]) {
    assert.equal(
      logSection.toLowerCase().includes(hardcodedHex),
      false,
      `Hardcoded dark-only hex ${hardcodedHex} must not appear in attempt log styles`,
    );
  }
  assert.equal(
    /rgba\(\s*255\s*,\s*255\s*,\s*255/.test(logSection),
    false,
    "White-only rgba overlays must not appear in attempt log styles",
  );
  for (const token of [
    "color-scheme: inherit",
    "var(--fm-editor-bg)",
    "var(--fm-editor-gutter)",
    "var(--fm-editor-gutter-text)",
    "var(--fm-editor-active-line)",
    "var(--fm-editor-diff-del)",
    "var(--fm-text-primary)",
    "var(--fm-text-muted)",
    "var(--fm-danger-text)",
    "var(--fm-info-text)",
    "var(--fm-stale-text)",
    "var(--fm-success-text)",
    "@media (forced-colors: active)",
  ]) {
    assert.ok(logSection.includes(token), `Expected ${token} in attempt log styles`);
  }

  const blendHex = (fgHex: string, bgHex: string, alpha: number): string => {
    const [fr, fg, fb] = parseHexRgb(fgHex);
    const [br, bg, bb] = parseHexRgb(bgHex);
    const mix = (f: number, b: number) => Math.round(f * alpha + b * (1 - alpha)).toString(16).padStart(2, "0");
    return `#${mix(fr, br)}${mix(fg, bg)}${mix(fb, bb)}`;
  };

  const pairs: readonly [string, string, string][] = [
    // Dark theme (Mocha + portal overrides)
    ["dark primary on editor-bg", "#e2e7fb", "#11111b"],
    ["dark muted on editor-bg", "#a6adc8", "#11111b"],
    ["dark gutter text on editor-bg", "#9399b2", "#11111b"],
    ["dark head primary on editor-gutter", "#e2e7fb", "#181825"],
    ["dark head meta on editor-gutter", "#a6adc8", "#181825"],
    ["dark stderr on diff-del", "#f592ad", blendHex("#f38ba8", "#11111b", 0.14)],
    ["dark step on editor-bg", "#89dceb", "#11111b"],
    ["dark build on editor-bg", "#cba6f7", "#11111b"],
    ["dark verify on editor-bg", "#a6e3a1", "#11111b"],
    ["dark stderr badge", "#f592ad", blendHex("#f38ba8", "#11111b", 0.12)],
    ["dark build badge", "#cba6f7", blendHex("#cba6f7", "#11111b", 0.12)],
    ["dark step badge", "#89dceb", blendHex("#89dceb", "#11111b", 0.12)],
    ["dark verify badge", "#a6e3a1", blendHex("#a6e3a1", "#11111b", 0.12)],
    ["dark muted badge", "#a6adc8", blendHex("#a6adc8", "#11111b", 0.10)],
    // Light theme (Latte + portal overrides)
    ["light primary on editor-bg", "#17243b", "#f9fafc"],
    ["light muted on editor-bg", "#576782", "#f9fafc"],
    ["light gutter text on editor-bg", "#585c71", "#f9fafc"],
    ["light head primary on editor-gutter", "#17243b", "#eef0f6"],
    ["light head meta on editor-gutter", "#576782", "#eef0f6"],
    ["light stderr on diff-del", "#ad1f3a", blendHex("#d20f39", "#f9fafc", 0.12)],
    ["light step on editor-bg", "#036397", "#f9fafc"],
    ["light build on editor-bg", "#7218df", "#f9fafc"],
    ["light verify on editor-bg", "#04634d", "#f9fafc"],
    ["light stderr badge", "#ad1f3a", blendHex("#d20f39", "#f9fafc", 0.12)],
    ["light build badge", "#7218df", blendHex("#8839ef", "#f9fafc", 0.12)],
    ["light step badge", "#036397", blendHex("#0284c7", "#f9fafc", 0.12)],
    ["light verify badge", "#04634d", blendHex("#087c62", "#f9fafc", 0.12)],
    ["light muted badge", "#576782", blendHex("#576782", "#f9fafc", 0.10)],
    ["light default badge", "#40506a", blendHex("#576782", "#f9fafc", 0.10)],
  ];
  for (const [label, fg, bg] of pairs) {
    const ratio = contrastRatio(fg, bg);
    assert.ok(ratio >= 4.5, `${label} (${fg} on ${bg}) contrast ${ratio.toFixed(2)} < 4.5`);
  }
});

test("RunPipelineView renders compressed Playwright video player with explicit dimensions, poster, toggle, and artifact preview", () => {
  const pipelineSrc = readFileSync(
    new URL("../src/components/RunPipelineView.tsx", import.meta.url),
    "utf8",
  );
  const cssSrc = readFileSync(new URL("../src/styles/testlab.css", import.meta.url), "utf8");

  assert.match(pipelineSrc, /data-testid="playwright-recording-video"/);
  assert.match(pipelineSrc, /width=\{960\}/);
  assert.match(pipelineSrc, /height=\{540\}/);
  assert.match(pipelineSrc, /preload="metadata"/);
  assert.match(pipelineSrc, /poster=\{finalViewportUrl \?\? undefined\}/);
  assert.match(pipelineSrc, /data-testid="playwright-monitor-tab-video"/);
  assert.match(pipelineSrc, /data-testid="playwright-recording-download"/);
  assert.match(pipelineSrc, /data-testid="inline-artifact-preview-video"/);
  assert.match(pipelineSrc, /download=\{art\.relative_path\.split\("\/"\)\.pop\(\) \?\? "artifact"\}/);
  assert.match(cssSrc, /\.tl-browser-screen__video/);
  assert.match(cssSrc, /\.tl-artifact-preview__video/);
  assert.match(cssSrc, /\.tl-browser-mode-toggle/);
});
