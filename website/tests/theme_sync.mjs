import assert from "node:assert/strict";
import { readFile, stat } from "node:fs/promises";
import { resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const website = "https://fullmag.mzelent.pl";
const docs = "https://docs.fullmag.mzelent.pl";
const cookieName = "__Secure-fullmag-theme";
const source = resolve(
  fileURLToPath(new URL("../../public_docs/site/_static/", import.meta.url)),
);
const websiteRoot = resolve(
  process.env.FULLMAG_WEBSITE_PREVIEW_DIR ||
    fileURLToPath(new URL("../dist/", import.meta.url)),
);
const docsRoot = process.env.FULLMAG_DOCS_PREVIEW_DIR
  ? resolve(process.env.FULLMAG_DOCS_PREVIEW_DIR)
  : null;

// The website CI uses the real shared script and docs adapter in a small fixture.
// When a Sphinx output is available, the same browser test uses its actual pages.
const docsFixture = `<!doctype html>
<html><head><meta name="color-scheme" content="light dark">
<script>
 document.documentElement.dataset.theme = localStorage.getItem("theme") ||
   (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
 function updatePygmentsTheme(scheme) {
   const link = document.getElementById("pygments_dark_css");
   if (link) link.disabled = scheme !== "dark";
 }
</script>
<script src="/_static/fullmag-theme-preference.js"></script>
<script src="/_static/fullmag-docs-theme.js"></script>
<link id="pygments_dark_css" rel="stylesheet" href="/fixture.css">
</head><body>
<button data-fullmag-theme-toggle type="button" onclick="toggleMode()">
 <span data-theme-icon="light">Light</span>
 <span data-theme-icon="dark">Dark</span>
</button>
<script src="/_static/fullmag-embed.js"></script>
</body></html>`;

async function serveFile(route, root, pathname) {
  let target = resolve(root, "." + decodeURIComponent(pathname));
  assert.ok(target === root || target.startsWith(root + sep));
  try {
    if ((await stat(target)).isDirectory())
      target = resolve(target, "index.html");
    await route.fulfill({ path: target });
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    await route.fulfill({ status: 404, body: "Missing preview asset" });
  }
}

async function makeContext(browser, colorScheme = "light") {
  const context = await browser.newContext({
    colorScheme,
    reducedMotion: "reduce",
    viewport: { width: 1440, height: 980 },
  });
  // Keep the actual public HTTPS origins in the browser so Chromium evaluates
  // cookie domain scope normally. All responses come from local files.
  await context.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.origin === website) {
      return serveFile(route, websiteRoot, url.pathname);
    }
    if (url.origin === docs) {
      if (url.pathname === "/embed-test-parent.html") {
        return route.fulfill({
          contentType: "text/html",
          body: '<!doctype html><iframe title="Embedded docs" src="/"></iframe>',
        });
      }
      if (docsRoot) return serveFile(route, docsRoot, url.pathname);
      if (url.pathname.startsWith("/_static/")) {
        return serveFile(route, source, url.pathname.slice("/_static".length));
      }
      if (url.pathname === "/fixture.css")
        return route.fulfill({ contentType: "text/css", body: "" });
      return route.fulfill({ contentType: "text/html", body: docsFixture });
    }
    // Ignore external fonts, math or search services in the offline preview.
    return route.abort();
  });
  return context;
}

async function assertCookie(context, expected) {
  const cookie = (await context.cookies([website, docs])).find(
    (entry) => entry.name === cookieName,
  );
  assert.ok(cookie, "shared theme cookie exists");
  assert.equal(cookie.domain, ".fullmag.mzelent.pl");
  assert.equal(cookie.path, "/");
  assert.equal(cookie.secure, true);
  assert.equal(cookie.sameSite, "Lax");
  assert.equal(cookie.httpOnly, false);
  assert.equal(cookie.value, expected);
}

async function assertDocs(page, expected) {
  await page.waitForFunction(
    (scheme) => document.documentElement.dataset.theme === scheme,
    expected,
  );
  assert.equal(
    await page.evaluate(
      () => getComputedStyle(document.documentElement).colorScheme,
    ),
    expected,
  );
  const darkCss = page.locator("#pygments_dark_css");
  if (await darkCss.count()) {
    assert.equal(
      await darkCss.evaluate((element) => element.disabled),
      expected !== "dark",
    );
  }
}

async function assertWebsite(page, expected, effective = expected) {
  await page.waitForFunction(
    (scheme) =>
      document.querySelector('meta[name="color-scheme"]').content === scheme,
    expected,
  );
  assert.equal(
    await page.locator(".theme-toggle").getAttribute("title"),
    "Switch to " + (effective === "dark" ? "light" : "dark") + " theme",
  );
}

const browser = await chromium.launch({ headless: true });
try {
  const context = await makeContext(browser);
  const page = await context.newPage();
  const oldTab = await context.newPage();
  await page.goto(website);
  await oldTab.goto(website);
  assert.equal(
    (await context.cookies()).find((cookie) => cookie.name === cookieName),
    undefined,
  );

  // A saved choice from the previous website implementation migrates.
  await page.evaluate(() =>
    localStorage.setItem("fullmag-color-scheme", "dark"),
  );
  await page.reload();
  await assertWebsite(page, "dark");
  await assertCookie(context, "dark");
  await page
    .locator("nav")
    .getByRole("link", { name: "Documentation" })
    .click();
  await page.waitForLoadState("load");
  assert.equal(new URL(page.url()).origin, docs);
  await assertDocs(page, "dark");

  if (docsRoot) {
    await page.goto(docs + "/getting-started/index.html");
    await assertDocs(page, "dark");
    await page.goto(docs + "/version-changes/index.html");
    await assertDocs(page, "dark");
    await page.goto(docs);
    await assertDocs(page, "dark");
  }

  // Returning to the system preference must supersede the website's old
  // explicit local override. A previously open tab refreshes on focus.
  await page.getByRole("button", { name: "Switch to light theme" }).click();
  await assertDocs(page, "light");
  await assertCookie(context, "system");
  await oldTab.evaluate(() => window.dispatchEvent(new Event("focus")));
  await assertWebsite(oldTab, "light dark", "light");
  await page.goto(website + "/authors.html");
  await assertWebsite(page, "light dark", "light");
  assert.equal(
    await page.evaluate(() => localStorage.getItem("fullmag-color-scheme")),
    null,
  );

  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto(docs);
  await assertDocs(page, "dark");
  await page.getByRole("button", { name: "Switch to light theme" }).click();
  await assertCookie(context, "light");
  await page.goto(website);
  await assertWebsite(page, "light");
  await page.emulateMedia({ colorScheme: "light" });
  await page.emulateMedia({ colorScheme: "dark" });
  await assertWebsite(page, "light");
  await page.getByRole("button", { name: "Switch to dark theme" }).click();
  await assertCookie(context, "system");
  await page.goto(docs);
  await assertDocs(page, "dark");
  await context.close();

  // Existing documentation preferences are also migrated when it is visited first.
  const legacy = await makeContext(browser);
  const legacyPage = await legacy.newPage();
  await legacyPage.goto(docs);
  await legacyPage.evaluate(() => localStorage.setItem("theme", "dark"));
  await legacyPage.reload();
  await assertDocs(legacyPage, "dark");
  await assertCookie(legacy, "dark");
  await legacyPage.goto(website);
  await assertWebsite(legacyPage, "dark");
  await legacy.close();

  // A shared cookie is irrelevant inside the embedded Control Room docs.
  // The host message is still the authoritative theme and must not rewrite it.
  const embedded = await makeContext(browser);
  await embedded.addCookies([
    {
      name: cookieName,
      value: "dark",
      domain: ".fullmag.mzelent.pl",
      path: "/",
      secure: true,
      sameSite: "Lax",
    },
  ]);
  const parent = await embedded.newPage();
  await parent.goto(docs + "/embed-test-parent.html");
  const frame = parent.frameLocator("iframe");
  await frame
    .locator("html[data-fullmag-embedded]")
    .waitFor({ state: "attached" });
  await frame
    .locator('html[data-theme="light"]')
    .waitFor({ state: "attached" });
  await parent.evaluate(() => {
    document
      .querySelector("iframe")
      .contentWindow.postMessage(
        { source: "fullmag-app", type: "theme", theme: "dark" },
        location.origin,
      );
  });
  await frame.locator('html[data-theme="dark"]').waitFor({ state: "attached" });
  await assertCookie(embedded, "dark");
  await embedded.close();

  console.log(
    `Public theme sync passed (${docsRoot ? "rendered Sphinx" : "docs adapter fixture"}).`,
  );
} finally {
  await browser.close();
}
