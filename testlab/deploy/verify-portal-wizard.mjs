import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { expect } from "@playwright/test";

const reference = new URL("../adapters/fullmag-scenarios/anisenergy-parity-convergence/reference.mx3", import.meta.url);

async function checkWidth(page) {
  const clipped = await page.getByTestId("study-wizard").evaluate(root => {
    const spaces = [root, ...root.querySelectorAll(".tl-wizard-body, .tl-plan-section, .tl-fieldset, .tl-criteria-table-wrap")];
    return spaces.filter(node => node.scrollWidth > node.clientWidth + 2)
      .map(node => [node.className, node.clientWidth, node.scrollWidth]);
  });
  assert.deepEqual(clipped, [], `Overflow in the study wizard at ${page.viewportSize().width}px`);
}

async function editCode(page, editor, code, replace = false) {
  const input = page.getByTestId(editor).locator(".cm-content");
  await input.focus();
  await input.press(replace ? "Control+a" : "Control+Home");
  await page.keyboard.insertText(code);
  await expect(input).toBeFocused();
}

// Exercise the real read-only planner and translator against the disposable server.
// Finish on the summary. Never create a study or enqueue a job.
export async function verifyWizard(page, origin, show) {
  const viewport = page.viewportSize();
  const id = name => page.getByTestId(`wizard-${name}`);
  const next = id("next-btn");
  await page.goto(origin + "/?view=wizard");
  await id("panel-source").waitFor();
  await page.locator("#wiz-title").fill("Test kreatora");
  await id("observables-tab").click();
  await editCode(page, "wizard-observables-editor", "# observables draft");
  await id("main-source-tab").click();
  await editCode(page, "wizard-source-editor", await readFile(reference, "utf8"), true);
  await id("observables-tab").click();
  await expect(id("observables-editor")).toContainText("# observables draft");
  await id("main-source-tab").click();
  await checkWidth(page);
  await next.click();
  await id("panel-translate").waitFor();
  const energy = page.locator('[data-testid^="wizard-criterion-row-"]').filter({ hasText: "energy_ratio_R" });
  const tolerance = energy.getByRole("textbox", { name: /^rtol / });
  await tolerance.fill("1e-4");
  await editCode(page, "wizard-tr-mx3-editor", "// moved by one line\n");
  await id("stale-criteria").waitFor();
  await expect(tolerance).toHaveValue("1e-4");
  await id("retranslate-btn").click();
  await expect(id("stale-criteria")).toHaveCount(0);
  await expect(tolerance).toHaveValue("1e-4");
  await checkWidth(page);

  await next.click();
  await id("panel-variants").waitFor();
  await id("variant-fem-gpu-robin").getByRole("checkbox").check();
  const hmax = page.locator("#wiz-ab-hmax");
  await hmax.fill("");
  await expect(hmax).toHaveValue("");
  await expect(next).toBeDisabled();
  await hmax.fill("6,5");
  await hmax.press("Enter");
  await expect(hmax).toHaveValue("6.5");
  await id("integrator").selectOption("rk45");
  await id("sweep-custom").check();
  const values = page.locator("#wiz-sw-vals");
  await values.fill("25, x, 5");
  await expect(values).toHaveAttribute("aria-invalid", "true");
  await expect(next).toBeDisabled();
  const rendered = page.waitForResponse(response => response.url() === origin + "/api/studies/render-variants" &&
    response.request().postDataJSON().sweep_points?.length === 2);
  await values.fill("25, 5");
  const response = await rendered;
  assert.ok(response.ok(), "The planner should accept the user-entered values");
  const request = response.request().postDataJSON();
  assert.equal(request.include_mumax3_oracle, true);
  assert.deepEqual(request.sweep_points.map(point => point.value), [25, 5]);
  const fem = request.variants.find(variant => variant.variant_id === "fem-gpu-robin");
  assert.equal(fem.spec.integrator, "rk45");
  assert.equal(fem.spec.fem_airbox.hmax_nm, 6.5);
  const { plan } = await response.json();
  await expect(next).toBeEnabled();
  await checkWidth(page);
  await id("step-variants").evaluate(button => button.closest("nav").scrollIntoView({ block: "start" }));
  await show(page, "wizard-" + page.viewportSize().width);

  await editCode(page, "wizard-variant-script-editor", "# keep edited variant\n");
  await expect(next).toBeEnabled();
  await expect(id("variant-script-editor").locator(".cm-content")).toBeFocused();
  await id("variants-compare-btn").click();
  assert.notEqual(await id("compare-left-select").inputValue(), await id("compare-right-select").inputValue());
  await expect(id("compare-right-editor")).toContainText("# keep edited variant");
  await checkWidth(page);
  if (viewport.width < 500) {
    await page.setViewportSize({ width: 320, height: viewport.height });
    await checkWidth(page);
    await page.setViewportSize(viewport);
  }

  await next.click();
  await id("panel-queue").waitFor();
  const queue = id("campaign-queue-card");
  await expect(queue.locator(".tl-plan-stats dd")).toHaveText([
    plan.total_simulations, plan.runnable_simulations, plan.blocked_simulations,
    plan.capabilities.filter(cell => !cell.supported).length,
  ].map(String));
  const groups = await queue.locator(".tl-plan-workers li span").allTextContents();
  assert.equal(groups.length, plan.worker_summary.length);
  assert.equal(new Set(groups).size, groups.length);
  for (const name of ["Fullmag CPU", "Fullmag GPU", "MuMax3 Oracle"]) {
    assert.ok(groups.some(label => label.startsWith(name + " · ")), `Missing environment ${name}`);
  }
  await expect(id("save-only-btn")).toBeEnabled();
  await expect(id("launch-campaign-btn")).toBeEnabled();
  await checkWidth(page);
  await id("step-variants").click();
  await expect(hmax).toHaveValue("6.5");
  await expect(values).toHaveValue("25, 5");
  await expect(id("variant-script-editor")).toContainText("# keep edited variant");
  await next.click();
  await id("panel-queue").waitFor();
}
