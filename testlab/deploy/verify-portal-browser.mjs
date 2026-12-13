// End-to-end portal controls on a real HTTP server with a disposable SQLite catalog.
// No worker, hosted credentials, production DB, external URL or browser profile.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { verifyDock, verifyLogin, verifyStartup, verifyViews, verifyWorkspace } from "./verify-portal-workspace.mjs";
import { verifyReadOnly } from "./verify-portal-readonly.mjs";
import { verifyResults } from "./verify-portal-results.mjs";
import { verifyWizard } from "./verify-portal-wizard.mjs";
import { seedQueue, verifyQueue } from "./verify-portal-queue.mjs";
import { chromium } from "@playwright/test";
import { TestLabStore } from "@testlab/orchestration";
import { createPortalServer, loadDeclarativeCatalogFromFile } from "../portal/api/dist/index.js";

const dir = mkdtempSync(path.join(os.tmpdir(), "portal-browser-"));
const store = new TestLabStore({ dbPath: ":memory:", artifactsDir: path.join(dir, "artifacts") });
const catalogEntries = loadDeclarativeCatalogFromFile(path.resolve("catalog/repo-suites.json"));
store.syncDeclarativeCatalog(catalogEntries);
const oldest = seedQueue(store);
const server = createPortalServer({ store, catalogEntries, webDistDir: path.resolve("portal/web/dist") });
let browser;

// Keep screenshots comfortably inside the bounded CI output channel.
let remainingCapture = 6_800_000;
async function show(page, name) {
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const stats = await page.evaluate(() => {
    const center = document.querySelector(".tl-center-scroll");
    const dock = document.querySelector(".tl-dock-bottom");
    const shown = el => el.getClientRects().length && el.checkVisibility() && !el.closest("[hidden]");
    const controls = Array.from(document.querySelectorAll("button,input,textarea,select,a[href],summary")).filter(shown);
    const unlabeled = controls.filter(el => !el.getAttribute("aria-label") && !el.getAttribute("aria-labelledby") &&
      !el.title && !el.labels?.length && (el.tagName === "SELECT" || !el.innerText?.trim()));
    const small = controls.filter(el => !el.matches(".fm-skip-link:not(:focus)") && el.matches("button,select,a,summary,input:not([type=checkbox],[type=radio])") &&
      (el.offsetHeight < 44 || el.offsetWidth < 44));
    const describe = els => Array.from(new Set(els.map(el => el.dataset.testid || el.className ||
      el.getAttribute("name") || el.tagName))).slice(0, 10);
    return {
      overflow: Math.max(document.documentElement.scrollWidth - innerWidth, center ? center.scrollWidth - center.clientWidth : 0),
      dock: dock ? Math.round(innerHeight - dock.getBoundingClientRect().bottom) : null,
      unlabeled: describe(unlabeled), small: matchMedia("(pointer: coarse)").matches
        ? small.slice(0, 10).map(el => [el.dataset.testid || el.getAttribute("aria-label") || el.innerText?.trim().slice(0, 30) || el.className,
          el.offsetWidth, el.offsetHeight]) : [],
    };
  });
  console.log("Geometry", name, JSON.stringify(stats));
  assert.ok(stats.overflow <= 2, name + " exceeds the available workspace width");
  assert.ok(stats.dock === null || Math.abs(stats.dock) <= 1, name + " clips the status bar");
  assert.deepEqual(stats.unlabeled, [], name + " has controls without labels");
  assert.deepEqual(stats.small, [], name + " has undersized touch targets");
  // Keep the main workflows at both sizes. Secondary dialogs only need one capture.
  const secondary = /^(tokens|update|draft|schedules|suites|sources|target|login)-1440$/.test(name);
  if (process.env.PORTAL_CAPTURE && !secondary && [390, 1440].includes(page.viewportSize().width)) {
    const data = await page.screenshot({ animations: "disabled" });
    const output = data.toString("base64");
    if (output.length <= remainingCapture) {
      console.log("CAPTURE", name, output);
      remainingCapture -= output.length;
    } else {
      console.log("Omitted screenshot", name, "to stay within the CI output budget");
    }
  }
}

try {
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const origin = "http://127.0.0.1:" + server.address().port;
  browser = await chromium.launch({ args: ["--disable-dev-shm-usage"] });
  for (const [width, height, theme] of [[320, 680, "light"], [768, 1024, "light"], [1280, 800, "dark"], [390, 844, "dark"], [1440, 900, "light"]]) {
    const touch = width < 960;
    const options = { viewport: { width, height }, reducedMotion: "reduce",
      isMobile: touch, hasTouch: touch, locale: "pl-PL" };
    const page = await browser.newPage(options);
    const requests = [];
    const observe = request => requests.push(new URL(request.url()));
    page.on("request", observe);
    page.setDefaultTimeout(20000);
    const errors = [];
    page.on("pageerror", e => { console.error("Page error", e.message); errors.push(e.message); });
    await page.addInitScript(value => localStorage.setItem("testlab.theme.v1", value), theme);
    await page.goto(origin);
    await page.getByTestId("catalog-hub-dashboard").waitFor();
    await show(page, "catalog-" + width);
    page.off("request", observe);
    await verifyStartup(page, requests);
    await verifyDock(page, origin, show);
    const card = page.locator('[data-testid^="catalog-card-"]').first();
    assert.ok(await card.isVisible());
    await page.goto(origin + "/?scenario=anisenergy-parity-convergence&tab=definition");
    await page.getByTestId("scenario-card").waitFor();
    await page.locator(".cm-editor").first().waitFor();
    await show(page, "studio-" + width);
    await verifyViews(page, origin, show);
    if (width === 390 || width === 1440) {
      await verifyWorkspace(page, origin, show);
      await verifyLogin(page, origin, show);
      await verifyQueue(page, origin, oldest, show);
      await verifyResults(page, origin, show);
      await verifyWizard(page, origin, show);
    }
    assert.deepEqual(errors, []);
    await page.close();
    if (width === 390 || width === 1440) {
      const viewer = await browser.newPage(options);
      try {
        await viewer.addInitScript(value => localStorage.setItem("testlab.theme.v1", value), theme);
        await verifyReadOnly(viewer, origin, store, oldest, show);
      } finally {
        await viewer.close();
      }
    }
  }
} finally {
  await browser?.close();
  server.closeAllConnections();
  await new Promise(resolve => server.close(resolve));
  store.close();
  rmSync(dir, { recursive: true, force: true });
}
