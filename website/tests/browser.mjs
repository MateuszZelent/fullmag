import { chromium } from "playwright";
import assert from "node:assert/strict";

const base = process.env.FULLMAG_WEBSITE_PREVIEW_URL || "http://127.0.0.1:4180";
const browser = await chromium.launch({ headless: true });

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
  await page.goto(base, { waitUntil: "networkidle" });
  await page.evaluate(() => document.fonts.ready);
  await page.waitForFunction(
    () => document.querySelector("#field").width > 300,
  );
  assert.equal(
    await page.locator("#motion").getAttribute("aria-label"),
    "Play motion",
  );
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
  assert.deepEqual(errors, []);
  const autoplay = await browser.newPage({
    viewport: { width: 1440, height: 1000 },
    reducedMotion: "no-preference",
  });
  await autoplay.goto(base, { waitUntil: "networkidle" });
  await autoplay.waitForFunction(() => phase > 0.1);
  assert.equal(
    await autoplay.locator("#motion").getAttribute("aria-label"),
    "Pause motion",
  );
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
  await mobile.goto(base, { waitUntil: "networkidle" });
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
  for (const width of [320, 768, 1024, 1920]) {
    await mobile.setViewportSize({ width, height: 900 });
    assert.ok(
      await mobile.evaluate(
        () =>
          document.documentElement.scrollWidth <= innerWidth &&
          document.querySelector("table").getBoundingClientRect().right <=
            innerWidth,
      ),
      `The page and benchmark must fit at ${width}px`,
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
  await mobileAutoplay.locator("#field").scrollIntoViewIfNeeded();
  await mobileAutoplay.waitForFunction(() => phase > 0.1);
  assert.equal(
    await mobileAutoplay.locator("#motion").getAttribute("aria-label"),
    "Pause motion",
  );
  console.log("Desktop and mobile browser smoke checks passed.");
} finally {
  await browser.close();
}
