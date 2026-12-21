import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";

/** Exercise the real startup sequence, including:
 * - Pre-hydration OffscreenCanvas Worker + first-presented-frame clock gate
 * - Actual pixel progression across Reference frame -> FDM/FEM meshes -> vortex -> solver comparison -> logotype
 * - Continuous worker frame rendering during a 1.5s main-thread stall
 * - Early user interaction preserving the Worker (no premature fallback)
 * - Reduced-motion (OS) transparency + one-click "Play anyway" override
 * - Main-thread fallback and late Suspense slot invalidation
 *
 * Run with: node scripts/smoke-session-assembly.mjs http://127.0.0.1:3212/home
 */
export async function checkSessionAssembly(page, url) {
  let workspacePageJsBytes = 0;
  page.on("response", (response) => {
    const reqUrl = response.url();
    if (reqUrl.includes("/_next/static/chunks/app/workspace/page.js")) {
      const length = Number(response.headers()["content-length"] ?? 0);
      if (length > 0) workspacePageJsBytes = length;
    }
  });

  await page.addInitScript(() => {
    const sample = {
      values: [],
      phases: [],
      canvases: 0,
      prematureFade: false,
      advance: 0,
      hidden: false,
      backends: [],
      maxRenderedFrames: 0,
    };
    window.startupSample = sample;
    let canvas;
    const record = () => {
      const diag = window.__FULLMAG_ASSEMBLY_DIAG__?.getState?.();
      if (diag) {
        if (diag.backend && sample.backends.at(-1) !== diag.backend) {
          sample.backends.push(diag.backend);
        }
        sample.maxRenderedFrames = Math.max(sample.maxRenderedFrames, diag.renderedFrames || 0);
      }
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
        if (
          current &&
          !document.hidden &&
          [dialog, current, bar].some((el) => !el || getComputedStyle(el).visibility !== "visible")
        ) {
          sample.hidden = true;
        }
        const phase = dialog.querySelector(".fm-assembly__hud span:last-child");
        const label = phase?.textContent || phase?.dataset.assemblyPhase;
        if (label && label !== sample.phases.at(-1)) sample.phases.push(label);
        if (bar && sample.values.at(-1) !== bar.value) {
          sample.advance = Math.max(sample.advance, bar.value - (sample.values.at(-1) ?? 0));
          sample.values.push(bar.value);
        }
        if (
          +getComputedStyle(dialog).opacity < 0.99 &&
          (bar?.value !== 100 || document.querySelector("[data-fm-slot-loading]"))
        ) {
          sample.prematureFade = true;
        }
      }
      requestAnimationFrame(record);
    };
    requestAnimationFrame(record);
  });

  const result = await page.goto(url, { waitUntil: "commit", timeout: 120_000 });
  assert.equal(result?.status(), 200);
  const model = page.locator("canvas[data-startup-model][data-drawn]");
  await model.waitFor({ timeout: 30_000 });

  // Capture actual rendered pixels at three distinct assembly stages to prove
  // geometry is genuinely animating on screen, not a static finished model.
  const shotEarly = await model.screenshot();
  await page.waitForFunction(
    () => document.querySelector("[data-assembly-phase]")?.dataset.assemblyPhase === "Mirrored mesh build",
    { timeout: 25_000 },
  );
  const shotMid = await model.screenshot();
  await page.waitForFunction(
    () => document.querySelector("[data-assembly-phase]")?.dataset.assemblyPhase === "Evolving into FullMag",
    { timeout: 25_000 },
  );
  const shotLate = await model.screenshot();

  assert.ok(!shotEarly.equals(shotMid), "Canvas pixels must change between intro/wireframe and Mirrored mesh build");
  assert.ok(!shotMid.equals(shotLate), "Canvas pixels must change between Mirrored mesh build and the morph");
  assert.ok(!shotEarly.equals(shotLate), "Canvas pixels must differ between start and the morph");

  await page.locator("dialog.fm-assembly").waitFor({ state: "detached", timeout: 90_000 });
  const sample = await page.evaluate(() => window.startupSample);
  assert.equal(sample.canvases, 1, "The same model should remain visible during startup");
  assert.deepEqual(
    sample.phases,
    ["Reference frame", "FDM | FEM wireframes", "Mirrored mesh build", "Vortex magnetization", "Direct solver comparison", "Evolving into FullMag", "FullMag logotype"],
    `Expected all startup phases in order, got ${JSON.stringify(sample.phases)}`,
  );
  assert.ok(
    sample.backends.includes("worker-offscreen"),
    `Expected worker-offscreen backend, saw ${JSON.stringify(sample.backends)}`,
  );
  assert.ok(sample.maxRenderedFrames >= 30, `Expected >= 30 rendered frames, got ${sample.maxRenderedFrames}`);
  assert.equal(sample.values.at(-1), 100);
  assert.equal(sample.hidden, false, "The startup model or meter was hidden during the sequence");
  assert.deepEqual(sample.values, [...sample.values].sort((a, b) => a - b));
  assert.equal(sample.prematureFade, false);
  assert.ok(sample.advance <= 2, "Progress jumped by " + sample.advance + " percentage points");
  assert.ok(sample.values.some((n) => n > 90 && n < 100), "Missing final progress frames");
  return { ...sample, workspacePageJsBytes };
}

/** Verify OffscreenCanvas Worker keeps rendering during a 1.5s main-thread stall
 * and that early pointer input does NOT kill the Worker. */
export async function checkWorkerUnderStallAndEarlyDrag(page, url) {
  await page.goto(url, { waitUntil: "commit", timeout: 120_000 });
  const model = page.locator("canvas[data-startup-model][data-interactive]");
  await model.waitFor({ timeout: 30_000 });

  // Immediately drag while the Worker is active/initializing.
  const box = await model.boundingBox();
  assert.ok(box?.width && box.height);
  await page.mouse.move(box.x + box.width * 0.4, box.y + box.height * 0.5);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.55, box.y + box.height * 0.5, { steps: 3 });
  await page.mouse.up();

  await page.waitForFunction(
    () => window.__FULLMAG_ASSEMBLY_DIAG__?.getState?.()?.clockArmed === true,
    { timeout: 15_000 },
  );
  const before = await page.evaluate(async () => {
    const diag = window.__FULLMAG_ASSEMBLY_DIAG__;
    return { state: diag.getState(), worker: await diag.requestWorkerDiag() };
  });
  assert.equal(before.state.backend, "worker-offscreen", "Early drag must preserve worker-offscreen backend");

  // Block the main thread synchronously for 1.2s while the Worker continues rendering.
  const after = await page.evaluate(async () => {
    const end = performance.now() + 1200;
    while (performance.now() < end) {
      // Intentional main-thread stall simulating heavy JS parse/eval.
    }
    const diag = window.__FULLMAG_ASSEMBLY_DIAG__;
    return { state: diag.getState(), worker: await diag.requestWorkerDiag() };
  });
  assert.equal(after.state.backend, "worker-offscreen");
  const deltaFrames = (after.worker?.renderedFrames ?? 0) - (before.worker?.renderedFrames ?? 0);
  assert.ok(
    deltaFrames >= 20,
    `Expected Worker to render >= 20 frames during 1.2s main-thread block, got ${deltaFrames}`,
  );
  return { deltaFrames };
}

/** Verify OS prefers-reduced-motion: reduce shows an explicit notice + "Play anyway"
 * button, and clicking "Play anyway" plays the full animated sequence from t=0. */
export async function checkReducedMotionPlayAnyway(page, url) {
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const holdSessions = (route) => gate.then(() => route.continue());
  await page.route(/\/v2\/sessions(?:\?|$)/, holdSessions);

  try {
    await page.goto(url, { waitUntil: "commit", timeout: 120_000 });
    const model = page.locator("canvas[data-startup-model][data-drawn]");
    await model.waitFor({ timeout: 30_000 });

    const reducedDiag = await page.evaluate(() => window.__FULLMAG_ASSEMBLY_DIAG__?.getState?.());
    assert.equal(reducedDiag?.autoplayStopReason, "os-reduced-motion");
    assert.equal(
      await page.locator("[data-assembly-phase]").getAttribute("data-assembly-phase"),
      "Reduced motion (OS)",
    );

    const playAnyway = page.locator('[data-assembly-action="play-anyway"]');
    await playAnyway.waitFor({ state: "visible", timeout: 5_000 });
    const beforeClickShot = await model.screenshot();

    await playAnyway.click();

    await page.waitForFunction(
      () => window.__FULLMAG_ASSEMBLY_DIAG__?.getState?.()?.autoplayStopReason === "running",
      { timeout: 5_000 },
    );
    await page.waitForFunction(
      () => document.querySelector("[data-assembly-phase]")?.dataset.assemblyPhase === "FDM | FEM wireframes",
      { timeout: 10_000 },
    );
    const wireframeShot = await model.screenshot();
    assert.ok(
      !beforeClickShot.equals(wireframeShot),
      "Clicking Play anyway must restart geometry from Reference frame / FDM | FEM wireframes",
    );

    await page.waitForFunction(
      () => document.querySelector("[data-assembly-phase]")?.dataset.assemblyPhase === "Mirrored mesh build",
      { timeout: 15_000 },
    );
    const assemblyShot = await model.screenshot();
    assert.ok(!wireframeShot.equals(assemblyShot), "Play anyway must animate through Mirrored mesh build");

    release();
    await page.unroute(/\/v2\/sessions(?:\?|$)/, holdSessions);
    await page.locator("dialog.fm-assembly").waitFor({ state: "detached", timeout: 60_000 });
  } finally {
    release();
    await page.unroute(/\/v2\/sessions(?:\?|$)/, holdSessions).catch(() => undefined);
  }
}

/** Exercise native input even when both Next and the optional worker are late. */
export async function checkEarlyInput(page, url) {
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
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
      el.addEventListener("gotpointercapture", () => {
        el.dataset.captured = "yes";
      }, { once: true });
    });
    await page.mouse.down();
    await page.mouse.move(box.x + box.width * 0.6, box.y + box.height * 0.5, { steps: 4 });
    await page.mouse.up();
    assert.equal(await model.getAttribute("data-captured"), "yes", "Drag must work before hydration");
    await model.evaluate((el) => {
      delete el.dataset.captured;
    });
    await page.waitForFunction(() => document.querySelector("progress")?.value >= 10, { timeout: 20_000 });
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
    await page.waitForFunction(
      () => document.querySelector("[data-assembly-phase]")?.dataset.assemblyPhase === "Mirrored mesh build",
      { timeout: 20_000 },
    );
    assert.ok((await progress()) > 15);
    await page.waitForFunction(() => document.querySelector("progress")?.value === 90, { timeout: 20_000 });
    assert.equal(await phase.getAttribute("data-assembly-phase"), "FullMag logotype");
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
    const url = process.argv[2] ?? "http://127.0.0.1:3198/home";
    const sample = await checkSessionAssembly(
      await browser.newPage({ reducedMotion: "no-preference" }),
      url,
    );
    const stall = await checkWorkerUnderStallAndEarlyDrag(
      await browser.newPage({ reducedMotion: "no-preference" }),
      url,
    );
    await checkReducedMotionPlayAnyway(
      await browser.newPage({ reducedMotion: "reduce" }),
      url,
    );
    await checkEarlyInput(
      await browser.newPage({ reducedMotion: "no-preference" }),
      url,
    );
    console.log(JSON.stringify({ sample, stall }));
  } finally {
    await browser.close();
  }
}
