import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";

/** Exercise the real page, including its pre-hydration player and the lazy application menu.
 * Run with node scripts/smoke-session-assembly.mjs http://127.0.0.1:3198/home
 */
export async function checkSessionAssembly(page, url) {
  await page.addInitScript(() => {
    const sample = {
      values: [], phases: [], canvases: 0, prematureFade: false, advance: 0, hidden: false,
    };
    window.startupSample = sample;
    let canvas;
    const record = () => {
      const dialog = document.querySelector("dialog.fm-assembly");
      if (!dialog && sample.canvases) return;
      if (dialog) {
        const current = dialog.querySelector("canvas");
        if (current && canvas !== current) {
          canvas = current;
          sample.canvases++;
          // Exercise the Home-over-live-session selector even on an empty server.
          const shell = dialog.parentElement;
          const home = document.createElement("section");
          home.className = "fm-home-overlay";
          shell.append(home);
          try {
            if (getComputedStyle(current).visibility !== "visible") sample.hidden = true;
          } finally {
            home.remove();
          }
        }
        const bar = dialog.querySelector("progress");
        if (current && !document.hidden &&
            [dialog, current, bar].some((el) => !el || getComputedStyle(el).visibility !== "visible")) {
          sample.hidden = true;
        }
        const phase = dialog.querySelector(".fm-assembly__hud span:last-child");
        const label = phase?.textContent || phase?.dataset.assemblyPhase;
        if (label && label !== sample.phases.at(-1)) sample.phases.push(label);
        if (bar && sample.values.at(-1) !== bar.value) {
          sample.advance = Math.max(sample.advance, bar.value - (sample.values.at(-1) ?? 0));
          sample.values.push(bar.value);
        }
        if (+getComputedStyle(dialog).opacity < 0.99 &&
            (bar?.value !== 100 || document.querySelector("[data-fm-slot-loading]"))) {
          sample.prematureFade = true;
        }
      }
      requestAnimationFrame(record);
    };
    requestAnimationFrame(record);
  });
  const result = await page.goto(url, { waitUntil: "commit", timeout: 120_000 });
  assert.equal(result?.status(), 200);
  await page.waitForFunction(() => window.startupSample.canvases > 0);
  await page.locator("dialog.fm-assembly").waitFor({ state: "detached", timeout: 90_000 });
  const sample = await page.evaluate(() => window.startupSample);
  assert.equal(sample.canvases, 1, "The same model should remain visible during startup");
  assert.deepEqual(sample.phases, ["Wireframe", "Layer assembly", "Shaded model"]);
  assert.equal(sample.values.at(-1), 100);
  assert.equal(sample.hidden, false, "The startup model or meter was hidden during the sequence");
  assert.deepEqual(sample.values, [...sample.values].sort((a, b) => a - b));
  assert.equal(sample.prematureFade, false);
  assert.ok(sample.advance <= 2, "Progress jumped by " + sample.advance + " percentage points");
  assert.ok(sample.values.some((n) => n > 90 && n < 100), "Missing final progress frames");
  return sample;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { chromium } = await import("playwright");
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ reducedMotion: "no-preference" });
    const sample = await checkSessionAssembly(page, process.argv[2] ?? "http://127.0.0.1:3198/home");
    console.log(JSON.stringify(sample));
  } finally {
    await browser.close();
  }
}
