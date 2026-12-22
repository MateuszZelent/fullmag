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

// Use a disposable catalog entry. The edited reference, Python and criteria stay local to the page.
async function verifyMx3Draft(page, origin, show) {
  const id = name => page.getByTestId(name);
  await page.goto(origin + "/?scenario=anisenergy-parity-convergence&tab=criteria");
  const tolerance = id("def-atol-1");
  await tolerance.fill("9.876e-6");
  await id("scenario-subtab-definition").click();
  await id("def-layout-split").click();
  const manual = "def compute_observables(results):\n    return {'manual_metric': 1}\n";
  const axes = ["x", "y", "z"];
  const mx3 = [
    "setgridsize(2, 2, 2)", "setcellsize(1e-9, 1e-9, 1e-9)", "Msat = 1 / mu0",
    ...axes.flatMap(axis => [
      `m = uniform(${axes.map(a => Number(a === axis)).join(", ")})`,
      ...axes.map((a, i) => `expect("k${axis}${a}", B_demag.Average()[${i}], ${a === axis ? "-1./3." : 0}, 5e-4)`),
    ]),
  ].join("\n");
  const script = id("definition-code-editor").locator(".cm-content");
  const isTranslation = request => request.method() === "POST"
    && new URL(request.url()).pathname === "/api/studies/translate-mx3";
  const sources = [];
  const track = request => {
    if (isTranslation(request)) sources.push(request.postDataJSON().mx3_source);
  };
  page.on("request", track);
  async function requestTranslation(button, source) {
    // The local AST process may cold-start. Wait for this source's HTTP result
    // before applying the UI assertion timeout to rendering.
    const [response] = await Promise.all([
      page.waitForResponse(res => isTranslation(res.request()) && res.request().postDataJSON().mx3_source === source),
      id(button).click(),
    ]);
    assert.equal(response.status(), 200);
    const { translation } = await response.json();
    assert.equal(translation.translator_source, "fullmag_importer");
  }
  await editCode(page, "definition-code-editor", manual, true);
  const bad = mx3 + '\nexpect("bad", B_demag.Average()[4], 0, 1e-4)';
  await editCode(page, "def-mx3-textarea", bad, true);
  await requestTranslation("def-translate-mx3-btn", bad);
  await expect(id("mx3-import-error")).toContainText("Linia 16 · Indeks 4 jest poza zakresem");
  await expect(id("mx3-import-error")).toContainText("0, 1 lub 2");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(script).toContainText("manual_metric");

  await editCode(page, "def-mx3-textarea", mx3, true);
  await expect(id("mx3-import-error")).toHaveCount(0);
  const summary = id("mx3-import-summary");
  await expect(summary).toHaveCount(0);
  await requestTranslation("def-analyze-mx3-btn", mx3);
  await expect(summary).toContainText("Odczyty statyczne · 3");
  await expect(summary).toContainText("Porównywalne kryteria · 9 z 9");
  await expect(summary).toContainText("Kryteria w szkicu · 4");
  await expect(summary).toContainText("W zapisanej wersji · 4");
  await expect(id("def-undo-translation-btn")).toHaveCount(0);
  await expect(script).toContainText("manual_metric");
  const details = id("def-translation-diagnostics").locator("summary");
  await details.scrollIntoViewIfNeeded();
  await show(page, "mx3-" + page.viewportSize().width);
  await details.click();
  const expressions = id("def-translation-diagnostics").locator(".tl-mx3-expects li");
  await expect(expressions).toHaveCount(9);
  await expect(expressions.last()).toContainText("kzz");
  await details.click();

  const dialog = page.getByRole("dialog", { name: "Zastąpić kod w scenario.py?" });
  await id("def-translate-mx3-btn").click();
  await expect(dialog.getByTestId("confirm-dialog-cancel")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(script).toContainText("manual_metric");
  await expect(summary).toContainText("Kryteria w szkicu · 4");

  await id("def-translate-mx3-btn").click();
  await dialog.getByTestId("confirm-dialog-confirm").click();
  await expect(script).toContainText("add_static_probe");
  await expect(script).not.toContainText("manual_metric");
  await expect(summary).toContainText("Kryteria w szkicu · 13");
  page.off("request", track);
  assert.deepEqual(sources, [bad, mx3], "Apply the reviewed script without repeated translation after cancellation");
  await expect(summary).toContainText("W zapisanej wersji · 4");
  await id("def-undo-translation-btn").click();
  await expect(script).toContainText("manual_metric");
  await expect(id("def-mx3-textarea")).toContainText("kxx");
  await id("scenario-subtab-criteria").click();
  await expect(page.locator('[data-testid^="def-atol-"]')).toHaveCount(4);
  await expect(tolerance).toHaveValue("9.876e-6");
}

// Exercise the real read-only planner and translator against the disposable server.
// Finish on the summary. Never create a study or enqueue a job.
export async function verifyWizard(page, origin, show) {
  await verifyMx3Draft(page, origin, show);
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

  await editCode(page, "wizard-tr-py-editor", "# keep manual Python\n");
  await id("retranslate-btn").click();
  const confirm = page.getByRole("dialog", { name: "Zastąpić kod w scenario.py?" });
  await confirm.getByTestId("confirm-dialog-cancel").click();
  await expect(id("tr-py-editor")).toContainText("# keep manual Python");
  await expect(tolerance).toHaveValue("1e-4");
  await id("retranslate-btn").click();
  await confirm.getByTestId("confirm-dialog-confirm").click();
  await expect(id("tr-py-editor")).not.toContainText("# keep manual Python");
  await expect(tolerance).toHaveValue("1e-4");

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
