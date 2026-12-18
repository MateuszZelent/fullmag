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
  assert.equal(await page.locator("#motion").innerText(), "Play motion");
  const canvas = page.locator("#field");
  const initial = await canvas.evaluate((element) => element.toDataURL());
  assert.ok(initial.length > 10000, "canvas has visible content");
  await page.getByRole("button", { name: "Vortex", exact: true }).click();
  assert.equal(await page.locator("#field-title").innerText(), "Vortex");
  assert.notEqual(
    await canvas.evaluate((element) => element.toDataURL()),
    initial,
  );
  await page.getByRole("button", { name: "Spin wave" }).click();
  assert.equal(await page.locator("#field-title").innerText(), "Spin wave");
  const wave = await canvas.evaluate((element) => element.toDataURL());
  await canvas.focus();
  await page.keyboard.press("ArrowRight");
  assert.notEqual(
    await canvas.evaluate((element) => element.toDataURL()),
    wave,
  );
  await page.getByRole("button", { name: "Reset view" }).click();
  assert.equal(await canvas.evaluate((element) => element.toDataURL()), wave);
  await page.getByRole("button", { name: "Play motion" }).click();
  assert.equal(await page.locator("#motion").innerText(), "Pause motion");
  await page.getByRole("button", { name: "Pause motion" }).click();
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
  assert.deepEqual(errors, []);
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
  console.log("Desktop and mobile browser smoke checks passed.");
} finally {
  await browser.close();
}
