import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import { chromium } from "playwright";

const assets = new URL("../../desktop/src-tauri/frontend/", import.meta.url);

async function startup(t, { events, reducedMotion }) {
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({
    viewport: events ? { width: 640, height: 410 } : { width: 592, height: 362 },
    colorScheme: events ? "dark" : "light",
    reducedMotion,
  });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  t.after(() => assert.deepEqual(errors, []));
  await page.route("**/*", async (route) => {
    const { origin, pathname } = new URL(route.request().url());
    if (origin !== "https://tauri.localhost" || !/^\/(splash\.(html|mjs)|brand\/[a-z-]+\.(mjs|svg))$/.test(pathname)) {
      errors.push(pathname);
      return route.abort();
    }
    const body = await readFile(new URL(pathname.slice(1), assets));
    const contentType = pathname.endsWith(".mjs")
      ? "text/javascript"
      : pathname.endsWith(".svg") ? "image/svg+xml" : "text/html";
    await route.fulfill({ contentType, body });
  });
  await page.addInitScript((events) => {
    window.calls = [];
    window.snapshot = { stage: "starting-api", opaque: !events };
    window.__TAURI__ = {
      event: {
        listen: async (name, callback) => {
          if (!events) throw new Error("No event channel");
          if (name === "desktop-startup:state") window.update = (payload) => callback({ payload });
        },
      },
      core: {
        invoke: async (command) => {
          window.calls.push(command);
          if (command === "desktop_splash_ready") return window.snapshot;
          if (command === "desktop_splash_retry") {
            if (!window.acceptRetry) throw new Error("Retry was not delivered");
            window.snapshot = { stage: "mounting-ui", label: "Opening Control Room…" };
            return window.snapshot;
          }
        },
      },
    };
  }, events);
  await page.goto("https://tauri.localhost/splash.html");
  await page.waitForFunction(() => window.calls.includes("desktop_splash_ready"));
  return page;
}

test("a failed retry keeps the error visible until the window accepts another request", async (t) => {
  const page = await startup(t, { events: true, reducedMotion: "no-preference" });
  await page.locator("canvas[data-drawn]").waitFor({ state: "attached" });
  await page.evaluate(() => window.update({ stage: "failed", detail: "Window unavailable" }));
  const retry = page.getByRole("button", { name: "Retry" });
  await retry.click();
  await page.waitForFunction(() => window.calls.includes("desktop_splash_retry"));
  assert.equal(await retry.isVisible(), true);
  assert.equal(await retry.isEnabled(), true);
  assert.equal(await page.locator("[data-splash-error-detail]").textContent(), "Window unavailable");
  await page.evaluate(() => { window.acceptRetry = true; });
  await retry.click();
  await page.getByText("Opening Control Room…", { exact: true }).waitFor();
  await page.evaluate(() => window.update({ stage: "completing", progress: 100 }));
  await page.waitForFunction(() => window.calls.includes("desktop_splash_close_complete"));
  assert.equal(await page.evaluate(() => window.calls.filter((cmd) => cmd === "desktop_splash_close_complete").length), 1);
});

test("a boot failure remains actionable without an event listener", async (t) => {
  const page = await startup(t, { events: false, reducedMotion: "reduce" });
  await page.evaluate(() => { window.snapshot = { stage: "failed", detail: "Boot interrupted", opaque: true }; });
  await page.getByText("Boot interrupted", { exact: true }).waitFor();
  for (const name of ["Retry", "Quit"]) {
    const box = await page.getByRole("button", { name }).boundingBox();
    assert.ok(box && box.y >= 0 && box.y + box.height <= 362);
  }
  assert.equal(await page.locator("[data-splash-card]").getAttribute("data-act"), "logo");
  assert.equal(await page.getByRole("button", { name: "Open API log" }).isVisible(), false);
});
