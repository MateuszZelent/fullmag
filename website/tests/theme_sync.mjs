import assert from "node:assert/strict";
import { readFile, stat } from "node:fs/promises";
import { resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const website = "https://fullmag.mzelent.pl";
const docs = "https://docs.fullmag.mzelent.pl";
const forum = "https://forum.fullmag.mzelent.pl";
const cookieName = "__Secure-fullmag-theme";
const source = resolve(
  fileURLToPath(new URL("../../public_docs/site/_static/", import.meta.url)),
);
const forumThemeRoot = resolve(
  fileURLToPath(new URL("../../forum/theme/fullmag-discourse-theme/", import.meta.url)),
);
const forumHeadTag = await readFile(resolve(forumThemeRoot, "common/head_tag.html"), "utf8");
const forumHeaderHtml = await readFile(resolve(forumThemeRoot, "common/header.html"), "utf8");
const websiteRoot = resolve(
  process.env.FULLMAG_WEBSITE_PREVIEW_DIR ||
    fileURLToPath(new URL("../dist/", import.meta.url)),
);
const docsRoot = process.env.FULLMAG_DOCS_PREVIEW_DIR
  ? resolve(process.env.FULLMAG_DOCS_PREVIEW_DIR)
  : null;

// Run the shipped theme initializer with the same modes and events as Discourse.
// Auto mode emits both palette names, so the service's selected mode is authoritative.
const forumInitializer = await readFile(
  resolve(forumThemeRoot, "javascripts/discourse/api-initializers/fullmag-color.js"), "utf8",
);
const forumApi = `
  export function apiInitializer(start) {
    let changed = () => {};
    const colors = {
      selectorAvailable: !location.search.includes("singlePalette"),
      colorMode: "light",
      setMode(mode, media) {
        this.colorMode = mode;
        document.querySelector("link.dark-scheme").media = media;
      },
      forceDarkMode() { this.setMode("dark", "all"); changed("dark"); },
      forceLightMode() { this.setMode("light", "none"); changed("light"); },
      useAutoMode() {
        this.setMode("auto", "(prefers-color-scheme: dark)");
        changed("light"); changed("dark");
      },
    };
    start({
      container: { lookup: name => name === "service:interface-color" ? colors : null },
      onPageChange(fn) { fn(); },
      onAppEvent(name, fn) { if (name === "interface-color:changed") changed = fn; },
    });
    window.forumColors = colors;
  }
`;

// Use the docs adapter fixture when there is no Sphinx output.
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
  await context.addCookies([{ name: "fullmag-cookie-choice-v1", value: "essential-only", url: website }]);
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
    if (url.origin === forum) {
      if (url.pathname === "/fullmag-color.js") {
        return route.fulfill({ contentType: "text/javascript", body: forumInitializer });
      }
      if (url.pathname === "/api.js") {
        return route.fulfill({ contentType: "text/javascript", body: forumApi });
      }
      if (url.pathname === "/dark-scheme.css") {
        return route.fulfill({ contentType: "text/css", body: "" });
      }
      return route.fulfill({
        contentType: "text/html",
        body: `<!doctype html><html><head>
          <link class="dark-scheme" rel="stylesheet" media="(prefers-color-scheme: dark)" href="/dark-scheme.css">
          ${forumHeadTag}
          <script type="importmap">{"imports":{"discourse/lib/api":"/api.js"}}</script>
          <script type="module" src="/fullmag-color.js"></script>
        </head><body>${forumHeaderHtml}</body></html>`,
      });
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

async function productChrome(page) {
  await page.evaluate(() => document.fonts.ready);
  return page.locator(".fm-product-header").evaluate((header) => {
    const row = header.querySelector(".header-inner");
    const brand = header.querySelector(".brand");
    return {
      background: getComputedStyle(document.documentElement).backgroundColor,
      font: getComputedStyle(header).fontFamily,
      brandSize: getComputedStyle(brand).fontSize,
      gutter: row.getBoundingClientRect().left,
      height: header.getBoundingClientRect().height,
      links: [...header.querySelectorAll("#navigation a")].map((link) =>
        link.textContent.trim(),
      ),
    };
  });
}

async function assertScientificContent(page) {
  await page.goto(docs + "/physics/interactions/exchange/index.html");
  await assertDocs(page, "dark");
  const supportTable = page.locator(".table-wrapper").first();
  assert.ok(await supportTable.evaluate((table) =>
    table.scrollWidth <= table.clientWidth + 1
  ), "prose cells wrap to fit the desktop article");

  await page.setViewportSize({ width: 390, height: 900 });
  const overflowingTable = page.locator(".table-wrapper[data-fm-scrollable]").first();
  await overflowingTable.waitFor({ state: "visible" });
  assert.equal(await overflowingTable.getAttribute("tabindex"), "0");
  assert.ok(await overflowingTable.evaluate((table) => {
    table.scrollLeft = 100;
    return table.scrollLeft > 0;
  }), "wide scientific tables retain local scrolling");
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1));

  await page.goto(docs + "/tutorials/control-room-magnonic-crystal-fmr.html");
  const chart = page.locator(".fm-doc-fig");
  const canvas = chart.locator("canvas");
  await canvas.waitFor({ state: "visible" });
  const readBackground = () => canvas.evaluate((element) =>
    [...element.getContext("2d").getImageData(0, 0, 1, 1).data]
  );
  assert.deepEqual(await readBackground(), [13, 21, 35, 255]);
  const active = chart.getByRole("tab", { name: "FMR Spectra & Eigenmodes" });
  assert.equal(await active.evaluate((element) => getComputedStyle(element).backgroundColor),
    "rgb(40, 98, 212)", "active chart controls use the dark product action color");

  await chart.getByRole("tab", { name: "Frequency Shifts Δf" }).click();
  const stage = chart.locator(".fm-doc-fig__stage");
  await page.waitForFunction(() => {
    const element = document.querySelector(".fm-doc-fig__stage");
    return element?.scrollWidth > element?.clientWidth + 1 &&
      element.hasAttribute("data-fm-scrollable");
  });
  assert.equal(await stage.getAttribute("tabindex"), "0");
  assert.ok(await stage.evaluate((element) => {
    element.scrollLeft = 100;
    return element.scrollLeft > 0;
  }), "multi-panel comparisons scroll without clipping labels");

  await page.getByRole("button", { name: "Switch to light theme" }).click();
  await assertDocs(page, "light");
  await page.waitForFunction(() => {
    const canvas = document.querySelector(".fm-doc-fig canvas");
    if (!canvas) return false;
    const pixel = canvas.getContext("2d").getImageData(0, 0, 1, 1).data;
    return pixel[0] === 255 && pixel[1] === 255 && pixel[2] === 255;
  });
  await page.getByRole("button", { name: "Switch to dark theme" }).click();
  await assertDocs(page, "dark");
  await page.setViewportSize({ width: 1440, height: 980 });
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
  const websiteChrome = await productChrome(page);
  await page
    .locator("nav")
    .getByRole("link", { name: "Documentation" })
    .click();
  await page.waitForLoadState("load");
  assert.equal(new URL(page.url()).origin, docs);
  await assertDocs(page, "dark");

  if (docsRoot) {
    assert.deepEqual(await productChrome(page), websiteChrome);
    assert.equal(
      await page
        .locator('#navigation a[aria-current="page"]')
        .innerText()
        .then((text) => text.trim()),
      "Documentation",
    );
    assert.ok(await page.locator(".fm-doc-home-grid").isVisible());
    assert.ok(await page.locator(".fm-doc-global").isVisible());
    assert.ok(await page.locator(".fm-doc-local").isVisible());
    for (const width of [320, 390, 768, 1024, 1440, 1920]) {
      await page.setViewportSize({ width, height: 900 });
      assert.ok(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth + 1,
        ),
        `Docs fit at ${width}px`,
      );
    }
    await page.setViewportSize({ width: 390, height: 844 });
    assert.ok(await page.locator(".menu-toggle .menu-icon").isVisible());
    await page.getByRole("button", { name: "Menu" }).click();
    assert.ok(await page.locator("#navigation").isVisible());
    await page.keyboard.press("Escape");
    await page.locator("#navigation").waitFor({ state: "hidden" });
    await page.locator('label[for="primary-drawer"]').first().click();
    assert.ok(await page.locator("#primary-drawer").isChecked());
    await page.waitForFunction(() => {
      const menu = document.querySelector(".drawer-side .global-toc");
      const bounds = menu?.getBoundingClientRect();
      return bounds && bounds.right > 0 && bounds.left < innerWidth;
    });
    await page.setViewportSize({ width: 1440, height: 980 });
    await page.goto(docs + "/getting-started/index.html");
    await assertDocs(page, "dark");
    assert.equal(
      await page
        .locator('#navigation a[aria-current="location"]')
        .innerText()
        .then((text) => text.trim()),
      "Documentation",
    );
    await page.getByRole("button", { name: "Search documentation" }).click();
    await page.waitForFunction(
      () => document.getElementById("searchModal").open,
    );
    await page.keyboard.press("Escape");
    await page.waitForFunction(
      () => !document.getElementById("searchModal").open,
    );
    await page.goto(docs + "/version-changes/index.html");
    await assertDocs(page, "dark");
    assert.ok(await page.locator(".fm-product-header").isVisible());
    await assertScientificContent(page);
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
  await page.goto(forum);
  assert.equal(await page.evaluate(() => window.forumColors.colorMode), "auto");
  assert.equal(await page.locator("link.dark-scheme").getAttribute("media"), "(prefers-color-scheme: dark)");
  const forumToggle = page.locator("[data-fullmag-forum-theme-toggle]");
  assert.equal(await forumToggle.getAttribute("title"), "Switch to light theme");
  await forumToggle.click();
  assert.equal(await page.evaluate(() => window.forumColors.colorMode), "light");
  await assertCookie(context, "light");
  assert.equal(await page.locator("link.dark-scheme").getAttribute("media"), "none");
  await page.goto(website);
  await assertWebsite(page, "light");
  const forumTab = await context.newPage();
  await forumTab.emulateMedia({ colorScheme: "dark" });
  await forumTab.goto(forum);
  assert.equal(await forumTab.evaluate(() => window.forumColors.colorMode), "light");
  const button = forumTab.locator("[data-fullmag-forum-theme-toggle]");
  await button.click();
  await assertCookie(context, "system");
  await button.click();
  await assertCookie(context, "light");
  await page.getByRole("button", { name: "Switch to dark theme" }).click();
  await forumTab.evaluate(() => window.dispatchEvent(new Event("focus")));
  assert.equal(await forumTab.evaluate(() => window.forumColors.colorMode), "auto");
  await forumTab.evaluate(() => window.forumColors.forceDarkMode());
  await assertCookie(context, "dark");
  await forumTab.evaluate(() => window.forumColors.useAutoMode());
  await assertCookie(context, "system");
  assert.equal(
    await forumTab.locator("link.dark-scheme").getAttribute("media"),
    "(prefers-color-scheme: dark)",
  );
  // The navigation remains usable even with no alternate Discourse palette.
  await forumTab.goto(forum + "/?singlePalette");
  assert.ok(await button.isHidden());
  const menu = forumTab.getByRole("button", { name: "Menu" });
  await menu.click();
  assert.equal(await menu.getAttribute("aria-expanded"), "true");
  await forumTab.keyboard.press("Escape");
  assert.equal(await menu.getAttribute("aria-expanded"), "false");
  assert.equal(await menu.evaluate((el) => el === document.activeElement), true);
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
  if (docsRoot) {
    assert.ok(await frame.locator("#main-header").isHidden());
    assert.ok(await frame.locator(".fm-doc-embedded-footer").isVisible());
    assert.equal(
      await frame
        .locator("html")
        .evaluate((root) =>
          getComputedStyle(root).getPropertyValue("--fm-docs-bg-app").trim(),
        ),
      "#1e1e2e",
    );
  }
  await assertCookie(embedded, "dark");
  await embedded.close();

  console.log(
    `Public theme sync passed (${docsRoot ? "rendered Sphinx" : "docs adapter fixture"}).`,
  );
} finally {
  await browser.close();
}
