import { test } from "@testlab/playwright";

test("ui-template", async ({ page, lab }) => {
  await test.step("s1", async () => {
    await page.goto("/");
    await page.getByTestId("action-under-test").click();
    await lab.check("a1");
  });
});
