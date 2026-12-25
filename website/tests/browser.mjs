import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.env.FULLMAG_WEBSITE_PREVIEW_URL || "http://127.0.0.1:4180";
const browser = await chromium.launch({ headless: true });
const choiceCookie = "fullmag-cookie-choice-v1";
const introCookie = "fullmag-intro-day";

async function selectCookieChoice(page, label) {
  await page.getByRole("button", { name: label, exact: true }).click();
  await page.locator("#cookie-notice").waitFor({ state: "hidden" });
}

async function getCookie(page, name) {
  return (await page.context().cookies()).find((cookie) => cookie.name === name);
}

async function assertMobileHeroControls(page) {
  const examples = page.getByRole("link", { name: "Browse examples" });
  assert.ok(await examples.isVisible(), "the examples link remains visible on mobile");
  assert.equal(
    new URL(await examples.getAttribute("href"), base).pathname,
    "/tutorials/index.html",
  );
  const controls = await page.locator(".field-controls button").evaluateAll(
    (buttons) => buttons.map((button) => {
      const rect = button.getBoundingClientRect();
      return {
        label: button.getAttribute("aria-label") || button.textContent.trim(),
        width: rect.width,
        height: rect.height,
        insideViewport: rect.left >= 0 && rect.right <= innerWidth,
      };
    }),
  );
  assert.equal(controls.length, 5);
  for (const control of controls) {
    assert.ok(
      control.width >= 44 && control.height >= 44 && control.insideViewport,
      `Mobile magnetization control must have a 44 px touch target inside the viewport: ${JSON.stringify(control)}`,
    );
  }
}

try {
  const page = await browser.newPage({
    viewport: { width: 1440, height: 1000 },
    reducedMotion: "reduce",
  });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("response", (response) => {
    if (response.status() >= 400)
      errors.push(`${response.status()} ${response.url()}`);
  });
  await page.goto(base + "/?intro=0", { waitUntil: "networkidle" });
  const cookieNotice = page.locator("#cookie-notice");
  assert.ok(await cookieNotice.getByRole("heading", { name: "We use cookies" }).isVisible());
  assert.ok(await cookieNotice.getByRole("button", { name: "Accept all", exact: true }).isVisible());
  assert.ok(await cookieNotice.getByRole("button", { name: "Reject optional", exact: true }).isVisible());
  assert.equal(await cookieNotice.getByRole("checkbox").count(), 0);
  assert.equal(await getCookie(page, choiceCookie), undefined);
  assert.equal(await getCookie(page, introCookie), undefined);
  await selectCookieChoice(page, "Reject optional");
  await page.evaluate(() => document.fonts.ready);
  await page.waitForFunction(
    () => document.querySelector("#field").width > 300,
  );
  assert.equal(
    await page.locator("#motion").getAttribute("aria-label"),
    "Pause motion",
  );
  await page.waitForFunction(() => phase > 0.05);
  await page.getByRole("button", { name: "Pause motion" }).click();
  assert.equal(
    await page.locator("#motion").getAttribute("aria-label"),
    "Play motion",
  );
  await page.getByRole("button", { name: "Reset view" }).click();
  const canvas = page.locator("#field");
  const initial = await canvas.evaluate((element) => element.toDataURL());
  assert.ok(initial.length > 10000, "canvas has visible content");
  assert.equal(
    await page.locator("[data-texture=vortex]").getAttribute("aria-pressed"),
    "true",
  );
  await page.getByRole("button", { name: "Skyrmion", exact: true }).click();
  assert.equal(await page.locator("#field-title").innerText(), "Skyrmion");
  assert.notEqual(
    await canvas.evaluate((element) => element.toDataURL()),
    initial,
  );
  assert.equal(
    await page.locator("#field-mode").innerText(),
    "Gyrotropic mode",
  );
  for (const texture of ["Vortex", "Skyrmion"]) {
    await page.getByRole("button", { name: texture, exact: true }).click();
    const before = await page.evaluate(() => ({
      rotation,
      tilt,
      phase,
      field: document.querySelector("#field").toDataURL(),
    }));
    await page.getByRole("button", { name: "Play motion" }).click();
    await page.waitForFunction(
      (initialPhase) => phase > initialPhase + 0.1,
      before.phase,
    );
    await page.getByRole("button", { name: "Pause motion" }).click();
    const after = await page.evaluate(() => ({
      rotation,
      tilt,
      field: document.querySelector("#field").toDataURL(),
    }));
    assert.equal(
      after.rotation,
      before.rotation,
      "animation must not rotate the camera",
    );
    assert.equal(after.tilt, before.tilt, "animation must not tilt the camera");
    assert.notEqual(
      after.field,
      before.field,
      "the magnetization field must change",
    );
  }
  await page.getByRole("button", { name: "Spin wave" }).click();
  assert.equal(await page.locator("#field-mode").innerText(), "Traveling wave");
  assert.equal(await page.locator("#field-title").innerText(), "Spin wave");
  const wave = await canvas.evaluate((element) => element.toDataURL());
  await canvas.focus();
  const level = await page.evaluate(() => tilt);
  await page.keyboard.press("ArrowUp");
  assert.ok((await page.evaluate(() => tilt)) < level);
  await page.keyboard.press("ArrowDown");
  assert.equal(await page.evaluate(() => tilt), level);
  await page.keyboard.press("ArrowRight");
  assert.notEqual(
    await canvas.evaluate((element) => element.toDataURL()),
    wave,
  );
  await page.keyboard.press("ArrowDown");
  await page.getByRole("button", { name: "Reset view" }).click();
  assert.equal(await page.evaluate(() => tilt), level);
  assert.equal(await canvas.evaluate((element) => element.toDataURL()), wave);
  await page.getByRole("button", { name: "Play motion" }).click();
  assert.equal(
    await page.locator("#motion").getAttribute("aria-label"),
    "Pause motion",
  );
  await page.getByRole("button", { name: "Pause motion" }).click();
  await page.getByRole("link", { name: "Product tour" }).click();
  const tour = page.getByRole("dialog");
  assert.ok(await tour.isVisible());
  assert.equal(await tour.locator("h3").innerText(), "01 Mesh the device");
  assert.ok(await tour.getByRole("button", { name: "Previous" }).isDisabled());
  await tour.getByRole("button", { name: "Next" }).click();
  assert.match(await tour.locator("img").getAttribute("src"), /spectrum\.png$/);
  await page.keyboard.press("ArrowRight");
  assert.match(
    await tour.locator("img").getAttribute("src"),
    /workspace\.png$/,
  );
  await tour.locator("img").evaluate((image) => image.decode());
  assert.equal(
    await tour.locator("#open-shot").getAttribute("href"),
    await tour.locator("img").getAttribute("src"),
  );
  await tour.getByRole("button", { name: "Finish" }).click();
  assert.equal(await tour.isVisible(), false);
  assert.equal(
    await page.evaluate(() => document.activeElement.id),
    "tour-launch",
  );
  await page.getByRole("button", { name: "02 Measure the response" }).click();
  assert.ok(await page.locator("#view-spectrum").isVisible());
  assert.equal(await page.locator("#view-mesh").isVisible(), false);
  await page
    .getByRole("button", { name: "Enlarge view — Measure the response" })
    .click();
  assert.equal(await tour.locator("h3").innerText(), "02 Measure the response");
  await page.keyboard.press("Escape");
  assert.equal(await tour.isVisible(), false);

  await page.getByRole("button", { name: "Copy", exact: true }).click();
  await page.waitForFunction(() =>
    ["Copied!", "Text selected"].includes(
      document.querySelector('[data-copy="install-command"]').textContent,
    ),
  );
  await page.evaluate(async () => {
    for (const image of document.images) {
      image.loading = "eager";
      await image.decode();
    }
  });
  assert.equal(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
  );
  const zenodo = "https://zenodo.org/doi/10.5281/zenodo.24697660";
  assert.equal(
    await page.locator(".hero-meta a").last().getAttribute("href"),
    zenodo,
  );
  await page.locator("nav").getByRole("link", { name: "Authors" }).click();
  await page.waitForSelector("#citation");
  assert.equal(
    await page.locator('nav [aria-current="page"]').innerText(),
    "Authors",
  );
  assert.equal(await page.locator(".authors-list li").count(), 4);
  assert.equal(
    await page.locator("#citation .button").getAttribute("href"),
    zenodo,
  );
  await page.getByRole("button", { name: "Copy BibTeX" }).click();
  await page.waitForFunction(() =>
    ["Copied!", "Text selected"].includes(
      document.querySelector('[data-copy="bibtex"]').textContent,
    ),
  );
  if (
    (await page.locator('[data-copy="bibtex"]').textContent()) ===
    "Text selected"
  ) {
    assert.match(
      await page.evaluate(() => getSelection().toString()),
      /@misc\{fullmag/,
    );
  }
  await page.locator("nav").getByRole("link", { name: "Technology" }).click();
  await page.waitForSelector("#engines");
  assert.equal(new URL(page.url()).hash, "#engines");
  for (const [label, target] of [["Research", "capabilities"], ["Benchmarks", "benchmarks"]]) {
    await page.getByRole("navigation", { name: "Main navigation" }).getByRole("link", { name: label, exact: true }).click();
    assert.equal(new URL(page.url()).hash, `#${target}`);
    assert.ok(await page.locator(`#${target}`).getByRole("heading", { level: 2 }).isVisible());
  }
  const evidencePlots = page.locator(".evidence-figure img");
  assert.equal(await evidencePlots.count(), 6);
  for (const plot of await evidencePlots.all()) {
    await plot.scrollIntoViewIfNeeded();
    await plot.evaluate((image) => image.decode());
  }
  const hpcProtocol = page.locator(".evidence-hpc summary");
  await hpcProtocol.click();
  assert.ok(await page.locator(".evidence-hpc ol").isVisible());
  assert.deepEqual(errors, []);
  const autoplay = await browser.newPage({
    viewport: { width: 1440, height: 1000 },
    reducedMotion: "no-preference",
  });
  const introErrors = [];
  autoplay.on("pageerror", (error) => introErrors.push(error.message));
  autoplay.on("response", (response) => {
    if (response.status() >= 400)
      introErrors.push(`${response.status()} ${response.url()}`);
  });
  await autoplay.goto(base, { waitUntil: "domcontentloaded" });
  await autoplay.locator("#fm-intro").waitFor({ state: "visible" });
  assert.equal(
    await autoplay.locator("#fm-intro .fm-intro__brand span").innerText(),
    "FullMag",
  );
  assert.equal(
    await autoplay.locator("#fm-intro-title").innerText(),
    "Finite differences or finite elements",
  );
  await autoplay.waitForFunction(
    () => (window.__FULLMAG_SITE_INTRO__?.getState?.()?.renderedFrames ?? 0) >= 2,
  );
  const earlyState = await autoplay.evaluate(() =>
    window.__FULLMAG_SITE_INTRO__.getState(),
  );
  assert.ok(earlyState.active);
  assert.equal(earlyState.act, "build");
  assert.ok(earlyState.renderedFrames >= 2);
  assert.equal(await getCookie(autoplay, introCookie), undefined, "no optional storage before consent");
  await autoplay.waitForFunction(
    () =>
      document.querySelector("#fm-intro")?.dataset.act === "morph",
    { timeout: 14000 },
  );
  await autoplay.waitForFunction(
    () =>
      document.querySelector("#fm-intro")?.dataset.act === "premiere",
    { timeout: 14000 },
  );
  assert.equal(
    await autoplay.locator(".fm-intro__premiere-eyebrow").innerText(),
    "WE ARE PLEASED TO INTRODUCE",
  );
  assert.equal(
    await autoplay.locator(".fm-intro__premiere-brand").innerText(),
    "FullMag",
  );
  await autoplay.waitForFunction(
    () =>
      document.querySelector("#fm-intro")?.hasAttribute("data-credits-visible"),
    { timeout: 6000 },
  );
  assert.ok(
    await autoplay.evaluate(() => {
      const logo = document.querySelector(".fm-intro__premiere-logo").getBoundingClientRect();
      const eyebrow = document.querySelector(".fm-intro__premiere-eyebrow").getBoundingClientRect();
      return logo.bottom <= eyebrow.top + 1;
    }),
    "premiere logo container must not overlap the premiere eyebrow",
  );
  assert.equal(
    await autoplay.locator(".fm-intro__authors li").count(),
    4,
  );
  await autoplay.locator("#fm-intro").waitFor({ state: "detached", timeout: 10000 });
  assert.equal(await getCookie(autoplay, introCookie), undefined);
  await selectCookieChoice(autoplay, "Accept all");
  const marker = await getCookie(autoplay, introCookie);
  assert.equal(marker.value, "1");
  assert.equal(marker.sameSite, "Lax");
  assert.ok(marker.expires > Date.now() / 1000 + 86360);
  assert.ok(marker.expires <= Date.now() / 1000 + 86401);
  assert.equal(await autoplay.evaluate(() => localStorage.getItem("fullmag-intro-seen")), null);
  assert.equal(
    await autoplay.evaluate(() => document.documentElement.dataset.intro ?? null),
    null,
  );
  assert.deepEqual(introErrors, []);

  // Reloading within 24 hours must go straight to the page without the intro.
  await autoplay.reload({ waitUntil: "networkidle" });
  assert.equal(await autoplay.locator("#fm-intro").count(), 0);
  await autoplay.waitForFunction(() => phase > 0.1);
  assert.equal(
    await autoplay.locator("#motion").getAttribute("aria-label"),
    "Pause motion",
  );

  // Explicit footer replay works on demand and can be dismissed with Escape.
  assert.equal(
    (await autoplay.locator("#fm-intro-replay").innerText()).trim(),
    "Intro animation",
  );
  await autoplay.locator("#fm-intro-replay").scrollIntoViewIfNeeded();
  await autoplay.locator("#fm-intro-replay").click();
  await autoplay.locator("#fm-intro").waitFor({ state: "visible" });
  await autoplay.waitForFunction(
    () => (window.__FULLMAG_SITE_INTRO__?.getState?.()?.renderedFrames ?? 0) >= 1,
  );
  await autoplay.keyboard.press("Escape");
  await autoplay.locator("#fm-intro").waitFor({ state: "detached" });
  assert.equal((await getCookie(autoplay, introCookie)).expires, marker.expires, "replay does not extend the daily marker");
  // Simulate expiration by deleting exactly the 24-hour marker, retaining consent.
  await autoplay.context().clearCookies({ name: introCookie });
  await autoplay.reload({ waitUntil: "domcontentloaded" });
  await autoplay.locator("#fm-intro").waitFor({ state: "visible" });
  await autoplay.locator("#fm-intro-skip").click();
  await autoplay.locator("#fm-intro").waitFor({ state: "detached" });
  assert.equal((await getCookie(autoplay, introCookie)).value, "1");

  // Reduced-motion users see a static welcome and can choose to replay the animation.
  const forcedReplay = await browser.newPage({
    viewport: { width: 1280, height: 800 },
    reducedMotion: "reduce",
  });
  await forcedReplay.goto(base, { waitUntil: "domcontentloaded" });
  await forcedReplay.locator("#fm-intro[data-reduced]").waitFor({ state: "visible" });
  const staticWelcome = await forcedReplay.evaluate(() => window.__FULLMAG_SITE_INTRO__.getState());
  assert.equal(staticWelcome.act, "premiere");
  assert.equal(staticWelcome.reduced, true);
  assert.equal(staticWelcome.renderedFrames, 0);
  assert.ok(await forcedReplay.getByRole("button", { name: "Play animation", exact: true }).isVisible());
  await forcedReplay.locator("#fm-intro-skip").click();
  await forcedReplay.locator("#fm-intro").waitFor({ state: "detached" });
  await selectCookieChoice(forcedReplay, "Reject optional");
  assert.equal((await getCookie(forcedReplay, choiceCookie)).value, "essential-only");
  assert.equal(await getCookie(forcedReplay, introCookie), undefined);
  await forcedReplay.reload({ waitUntil: "networkidle" });
  assert.equal(await forcedReplay.locator("#fm-intro").count(), 0);
  await forcedReplay.goto(base + "/?intro=1", { waitUntil: "domcontentloaded" });
  await forcedReplay.locator("#fm-intro").waitFor({ state: "visible" });
  await forcedReplay.waitForFunction(
    () => (window.__FULLMAG_SITE_INTRO__?.getState?.()?.renderedFrames ?? 0) >= 2,
  );
  await forcedReplay.locator("#fm-intro-skip").click();
  await forcedReplay.locator("#fm-intro").waitFor({ state: "detached" });
  assert.equal(await getCookie(forcedReplay, introCookie), undefined, "manual replay does not override refusal");
  await forcedReplay.getByRole("link", { name: "Animation preferences" }).click();
  const motionPreference = forcedReplay.locator("[data-full-motion-choice]");
  assert.ok(await motionPreference.isDisabled());
  await forcedReplay.getByRole("button", { name: "Open cookie settings" }).click();
  await selectCookieChoice(forcedReplay, "Accept all");
  assert.equal((await getCookie(forcedReplay, choiceCookie)).value, "daily-intro");
  assert.equal(await motionPreference.isChecked(), false);
  await motionPreference.check();
  assert.equal((await getCookie(forcedReplay, choiceCookie)).value, "daily-full");
  await forcedReplay.context().clearCookies({ name: introCookie });
  await forcedReplay.goto(base, { waitUntil: "domcontentloaded" });
  await forcedReplay.waitForFunction(() => (window.__FULLMAG_SITE_INTRO__?.getState?.()?.renderedFrames ?? 0) >= 2);
  assert.equal(await forcedReplay.evaluate(() => window.__FULLMAG_SITE_INTRO__.getState().reduced), false);
  await forcedReplay.locator("#fm-intro-skip").click();
  await forcedReplay.close();

  await autoplay.evaluate(() => window.scrollTo({ top: 0, behavior: "instant" }));
  await autoplay.getByRole("link", { name: "Product tour" }).click();
  await autoplay.waitForFunction(() => frame === 0);
  await autoplay.keyboard.press("Escape");
  await autoplay.waitForFunction(() => frame !== 0);
  assert.equal(await autoplay.evaluate(() => rotation), -0.65);
  assert.equal(await autoplay.evaluate(() => tilt), 0.62);

  await autoplay.evaluate(() =>
    window.scrollTo({
      top: document.documentElement.scrollHeight,
      behavior: "instant",
    }),
  );
  await autoplay.waitForFunction(() => !visible && frame === 0);
  const offscreenPhase = await autoplay.evaluate(() => phase);
  await autoplay.waitForTimeout(150);
  assert.equal(await autoplay.evaluate(() => phase), offscreenPhase);
  await autoplay.evaluate(() =>
    window.scrollTo({ top: 0, behavior: "instant" }),
  );
  await autoplay.waitForFunction(
    (previous) => visible && phase !== previous,
    offscreenPhase,
  );

  await autoplay.getByRole("button", { name: "Pause motion" }).click();
  const pausedPhase = await autoplay.evaluate(() => phase);
  await autoplay.waitForTimeout(150);
  assert.equal(await autoplay.evaluate(() => phase), pausedPhase);
  await autoplay.getByRole("button", { name: "Play motion" }).click();
  await autoplay.waitForFunction((previous) => phase !== previous, pausedPhase);
  await autoplay.emulateMedia({ reducedMotion: "reduce" });
  await autoplay.waitForFunction(() => !moving && frame === 0);
  assert.equal(
    await autoplay.locator("#motion").getAttribute("aria-label"),
    "Play motion",
  );

  const mobile = await browser.newPage({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
    reducedMotion: "reduce",
  });
  await mobile.goto(base + "/?intro=0", { waitUntil: "networkidle" });
  await selectCookieChoice(mobile, "Reject optional");
  await mobile.evaluate(() => document.fonts.ready);
  assert.equal(
    await mobile.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
  );
  assert.ok(
    await mobile.locator("h1").evaluate((element) => {
      const range = document.createRange();
      range.selectNodeContents(element);
      return range.getBoundingClientRect().right <= innerWidth;
    }),
    "mobile hero text fits the viewport",
  );
  await assertMobileHeroControls(mobile);
  await mobile.getByRole("button", { name: "Menu" }).click();
  assert.equal(
    await mobile
      .getByRole("button", { name: "Menu" })
      .getAttribute("aria-expanded"),
    "true",
  );
  await mobile.getByRole("link", { name: "Technology" }).click();
  assert.equal(
    await mobile
      .getByRole("button", { name: "Menu" })
      .getAttribute("aria-expanded"),
    "false",
  );
  await mobile.getByRole("link", { name: "Product tour" }).click();
  await mobile.getByRole("button", { name: "Next" }).click();
  await mobile.getByRole("button", { name: "Previous" }).click();
  assert.equal(await mobile.locator("#tour-index").textContent(), "1 / 3");
  await mobile.getByRole("button", { name: "Close tour" }).click();
  for (const width of [320, 390, 430, 768, 1024, 1920]) {
    await mobile.setViewportSize({ width, height: 900 });
    await assertMobileHeroControls(mobile);
    assert.ok(
      await mobile.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth &&
          document.querySelector("table").getBoundingClientRect().right <=
            innerWidth &&
          document.querySelector("#benchmarks table").getBoundingClientRect().right <= innerWidth,
      ),
      `The page and both benchmark tables must fit at ${width}px`,
    );
  }
  await mobile.setViewportSize({ width: 390, height: 844 });
  await mobile.getByRole("button", { name: "Menu" }).click();
  await mobile.locator("nav").getByRole("link", { name: "Authors" }).click();
  await mobile.locator("#citation summary").click();
  for (const width of [320, 390, 768, 1024, 1181, 1440]) {
    await mobile.setViewportSize({ width, height: 844 });
    assert.ok(
      await mobile.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
      `Authors must fit at ${width}px`,
    );
  }
  const staticPage = await browser.newPage({
    viewport: { width: 360, height: 800 },
    javaScriptEnabled: false,
  });
  await staticPage.goto(base);
  assert.ok(
    await staticPage.getByRole("link", { name: "Technology" }).isVisible(),
  );
  assert.equal(
    await staticPage.getByRole("button", { name: "Menu" }).count(),
    0,
  );
  assert.ok(await staticPage.locator(".model img").isVisible());
  assert.ok(await staticPage.locator("#fm-intro").isHidden());
  assert.ok(await staticPage.locator("#fm-intro-replay").isHidden());

  await staticPage
    .locator("nav")
    .getByRole("link", { name: "Authors" })
    .click();
  await staticPage.locator("summary").click();
  assert.ok(await staticPage.locator("#bibtex").isVisible());
  assert.ok(
    await staticPage.getByRole("link", { name: "Download .bib" }).isVisible(),
  );
  const mobileAutoplay = await browser.newPage({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
    reducedMotion: "no-preference",
  });
  await mobileAutoplay.goto(base, { waitUntil: "networkidle" });
  await mobileAutoplay.locator("#fm-intro").waitFor({ state: "visible" });
  assert.equal(
    await mobileAutoplay.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
    "mobile intro fits 390px viewport",
  );
  await mobileAutoplay.locator("#fm-intro-skip").click();
  await mobileAutoplay.locator("#fm-intro").waitFor({ state: "detached" });
  await selectCookieChoice(mobileAutoplay, "Reject optional");
  await mobileAutoplay.locator("#field").scrollIntoViewIfNeeded();
  await mobileAutoplay.waitForFunction(() => phase > 0.1);
  assert.equal(
    await mobileAutoplay.locator("#motion").getAttribute("aria-label"),
    "Pause motion",
  );
  // Theme follows the OS until a user chooses the opposite palette.
  const themeContext = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    colorScheme: "light",
    reducedMotion: "reduce",
  });
  await themeContext.addCookies([{ name: choiceCookie, value: "essential-only", url: base }]);
  const themed = await themeContext.newPage();
  const secondTab = await themeContext.newPage();
  const background = (page) =>
    page.evaluate(
      () => getComputedStyle(document.documentElement).backgroundColor,
    );
  const preference = (page) =>
    page.evaluate(() => localStorage.getItem("fullmag-color-scheme"));
  const renderedScheme = (page) =>
    page.locator('meta[name="color-scheme"]').getAttribute("content");
  await themed.goto(base);
  await secondTab.goto(base);
  assert.equal(await background(themed), "rgb(255, 255, 255)");
  assert.equal(await preference(themed), null);
  const model = themed.locator("#field");
  await themed.evaluate(() => document.fonts.ready);
  await themed.waitForFunction(
    () => document.querySelector("#field").width > 300,
  );
  await themed.getByRole("button", { name: "Pause motion" }).click();
  await themed.getByRole("button", { name: "Reset view" }).click();
  const beforeTheme = await model.evaluate((element) => element.toDataURL());
  await themed.getByRole("button", { name: "Switch to dark theme" }).click();
  assert.equal(await background(themed), "rgb(13, 21, 35)");
  assert.equal(await preference(themed), "dark");
  assert.notEqual(
    await model.evaluate((element) => element.toDataURL()),
    beforeTheme,
  );
  assert.equal(await themed.evaluate(() => phase), 0);
  assert.equal(await themed.evaluate(() => rotation), -0.65);
  await secondTab.waitForFunction(
    () =>
      document.querySelector('meta[name="color-scheme"]').content === "dark",
  );
  await themed.locator("nav").getByRole("link", { name: "Authors" }).click();
  await themed.waitForLoadState("load");
  assert.equal(await background(themed), "rgb(13, 21, 35)");
  await themed.reload();
  assert.equal(await renderedScheme(themed), "dark");
  await themed.emulateMedia({ colorScheme: "dark" });
  assert.equal(await preference(themed), "dark");
  await themed.emulateMedia({ colorScheme: "light" });
  await themed.getByRole("button", { name: "Switch to light theme" }).click();
  assert.equal(await preference(themed), null);
  assert.equal(await renderedScheme(themed), "light dark");
  await themed.emulateMedia({ colorScheme: "dark" });
  await themed.waitForFunction(
    () =>
      getComputedStyle(document.documentElement).backgroundColor ===
      "rgb(13, 21, 35)",
  );
  await themed.getByRole("button", { name: "Switch to light theme" }).click();
  assert.equal(await preference(themed), "light");
  assert.equal(await background(themed), "rgb(255, 255, 255)");
  await themed.getByRole("button", { name: "Switch to dark theme" }).click();
  assert.equal(await preference(themed), null);
  assert.equal(await background(themed), "rgb(13, 21, 35)");
  await themeContext.close();

  const systemDark = await browser.newPage({
    viewport: { width: 320, height: 568 },
    colorScheme: "dark",
    javaScriptEnabled: false,
  });
  await systemDark.goto(base);
  assert.equal(await background(systemDark), "rgb(13, 21, 35)");
  assert.ok(await systemDark.locator(".theme-toggle").isHidden());
  await systemDark.close();

  const narrowDark = await browser.newPage({
    viewport: { width: 320, height: 568 },
    colorScheme: "dark",
    reducedMotion: "no-preference",
    isMobile: true,
    hasTouch: true,
  });
  await narrowDark.goto(base);
  await narrowDark.locator("#fm-intro").waitFor({ state: "visible" });
  assert.equal(
    await narrowDark.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
    "narrow dark intro fits 320px viewport",
  );
  await narrowDark.locator("#fm-intro-skip").click();
  await narrowDark.locator("#fm-intro").waitFor({ state: "detached" });
  await selectCookieChoice(narrowDark, "Reject optional");
  await narrowDark.waitForFunction(() => phase > 0.1);
  assert.equal(await background(narrowDark), "rgb(13, 21, 35)");
  for (const width of [320, 390, 430, 768, 1024, 1121, 1181, 1440]) {
    await narrowDark.setViewportSize({ width, height: 900 });
    await assertMobileHeroControls(narrowDark);
    assert.ok(
      await narrowDark.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
      `Theme fits at ${width}px`,
    );
  }
  await narrowDark.getByRole("link", { name: "Product tour" }).click();
  assert.equal(
    await narrowDark
      .getByRole("dialog")
      .evaluate((dialog) => getComputedStyle(dialog).backgroundColor),
    "rgb(13, 21, 35)",
  );
  await narrowDark.keyboard.press("Escape");
  await narrowDark.close();
  const privacy = await browser.newPage({ viewport: { width: 390, height: 844 }, colorScheme: "dark" });
  await privacy.goto(base + "/privacy.html");
  assert.ok(await privacy.getByRole("heading", { name: "Privacy, cookies & website terms" }).isVisible());
  assert.equal(await getCookie(privacy, introCookie), undefined);
  await selectCookieChoice(privacy, "Accept all");
  assert.equal(await getCookie(privacy, introCookie), undefined, "consent alone doesn't mark an intro shown");
  await privacy.goto(base);
  await privacy.locator("#fm-intro").waitFor({ state: "visible" });
  await privacy.locator("#fm-intro-skip").click();
  await privacy.locator("#fm-intro").waitFor({ state: "detached" });
  assert.equal((await getCookie(privacy, introCookie)).value, "1");
  await privacy.locator(".footer-legal").getByRole("button", { name: "Cookie settings" }).click();
  assert.ok(await privacy.getByRole("heading", { name: "Cookie settings", exact: true }).count());
  assert.ok(await privacy.getByText("Current choice: all cookies accepted.", { exact: true }).isVisible());
  await selectCookieChoice(privacy, "Reject optional");
  assert.equal(await getCookie(privacy, introCookie), undefined, "withdrawal removes optional cookie");
  assert.equal((await getCookie(privacy, choiceCookie)).value, "essential-only");
  await privacy.goto(base + "/privacy.html#cookie-settings");
  assert.ok(await privacy.locator("#cookie-notice").isVisible());
  assert.ok(await privacy.getByText("Current choice: optional cookies rejected.", { exact: true }).isVisible());
  assert.ok(await privacy.locator("[data-full-motion-choice]").isDisabled());
  assert.ok(await privacy.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  // An expired or deleted consent record must also invalidate any leftover optional marker.
  await privacy.context().clearCookies({ name: choiceCookie });
  await privacy.context().addCookies([{ name: introCookie, value: "1", url: base }]);
  await privacy.reload();
  assert.equal(await getCookie(privacy, introCookie), undefined);
  await privacy.close();
  console.log("Desktop, mobile, theme and cookie browser smoke checks passed.");
} finally {
  await browser.close();
}
