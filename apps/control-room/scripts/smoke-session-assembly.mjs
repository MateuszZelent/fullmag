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

/** Exercise native input even when both Next and the optional worker are late. */
export async function checkEarlyInput(page, url) {
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const scripts = /\/(?:_next\/.*\.js|brand\/session-assembly\.worker\.mjs)(?:\?|$)/;
  const pending = new Set();
  const hold = (route) => {
    const operation = gate.then(() => route.continue());
    pending.add(operation);
    return operation;
  };
  await page.route(scripts, hold);
  const model = page.locator("canvas[data-startup-model][data-interactive]");
  const meter = page.locator("dialog.fm-assembly progress");
  const phase = page.locator("[data-assembly-phase]");
  const progress = () => meter.evaluate((el) => el.value);
  const pause = page.getByRole("button", { name: "Pause animation" });
  const play = page.getByRole("button", { name: "Play animation" });
  try {
    await page.goto(url, { waitUntil: "commit", timeout: 120_000 });
    await model.waitFor({ timeout: 30_000 });
    assert.equal(await page.locator("dialog.fm-assembly").evaluate((el) => el.open), false);
    const box = await model.boundingBox();
    assert.ok(box?.width && box.height);
    await page.mouse.move(box.x + box.width * 0.4, box.y + box.height * 0.5);
    await model.evaluate((el) => {
      el.addEventListener("gotpointercapture", () => { el.dataset.captured = "yes"; }, { once: true });
    });
    await page.mouse.down();
    await page.mouse.move(box.x + box.width * 0.6, box.y + box.height * 0.5, { steps: 4 });
    await page.mouse.up();
    assert.equal(await model.getAttribute("data-captured"), "yes", "Drag must work before hydration");
    await model.evaluate((el) => { delete el.dataset.captured; });
    await page.waitForFunction(() => document.querySelector("progress")?.value >= 10);
    await pause.click({ timeout: 3000 });
    await play.waitFor({ timeout: 3000 });
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const pausedAt = await progress();
    await page.mouse.move(box.x + box.width * 0.4, box.y + box.height * 0.5);
    const before = await model.screenshot();
    assert.ok(before.equals(await model.screenshot()), "Pause should freeze the scene");
    await page.mouse.down();
    await page.mouse.move(box.x + box.width * 0.7, box.y + box.height * 0.5, { steps: 6 });
    await page.mouse.up();
    assert.ok(!before.equals(await model.screenshot()), "Dragging the paused model should change the view");
    assert.equal(await progress(), pausedAt, "Rotating must not resume playback");
    await play.click();
    await page.waitForFunction(() => document.querySelector("[data-assembly-phase]")?.dataset.assemblyPhase === "Layer assembly");
    assert.ok((await progress()) > 15);
    await page.waitForFunction(() => document.querySelector("progress")?.value === 90);
    assert.equal(await phase.getAttribute("data-assembly-phase"), "Shaded model");
    assert.equal(await page.locator("dialog.fm-assembly").evaluate((el) => el.open), false);
  } finally {
    release();
    await Promise.all(pending);
    await page.unroute(scripts, hold);
  }
  // A late Suspense fallback during the fade must keep the overlay in place.
  const complete = page.locator("dialog.fm-assembly[data-complete]");
  await complete.waitFor({ state: "attached", timeout: 90_000 });
  await complete.evaluate((dialog) => {
    const marker = document.createElement("span");
    marker.hidden = true;
    marker.setAttribute("data-fm-slot-loading", "");
    marker.id = "smoke-late-slot";
    dialog.parentElement.append(marker);
  });
  await complete.waitFor({ state: "detached", timeout: 3000 });
  assert.equal(await progress(), 90, "A pending slot must invalidate the final tenth");
  await page.locator("#smoke-late-slot").evaluate((marker) => marker.remove());
  await page.locator("dialog.fm-assembly").waitFor({ state: "detached", timeout: 10_000 });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { chromium } = await import("playwright");
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ reducedMotion: "no-preference" });
    const url = process.argv[2] ?? "http://127.0.0.1:3198/home";
    const sample = await checkSessionAssembly(page, url);
    await checkEarlyInput(await browser.newPage({ reducedMotion: "no-preference" }), url);
    console.log(JSON.stringify(sample));
  } finally {
    await browser.close();
  }
}
