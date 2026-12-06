import { test } from "@testlab/playwright";

test("fullmag-control-room-smoke", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/workspace", { waitUntil: "domcontentloaded", timeout: 120_000 });
    await page.waitForSelector("main.fm-workspace-shell", { timeout: 60_000 });
    await lab.check("a1");
  });

  await test.step("s2", async () => {
    const searchBtn = page.getByRole("button", { name: /Command search/i });
    await searchBtn.waitFor({ state: "visible", timeout: 20_000 });
    await lab.check("a2");
    await searchBtn.click();
    await page.waitForTimeout(600);
    await page.keyboard.press("Escape");
  });
});
