import { expect } from "@playwright/test";

export async function verifyReadOnlyStudio(page, origin) {
  const absent = async (...ids) => {
    for (const id of ids) await expect(page.getByTestId(id)).toHaveCount(0);
  };
  const tab = name => page.getByTestId("scenario-subtab-" + name).click();
  const code = page.getByTestId("study-definition-tab").locator(".cm-content");
  await page.goto(origin + "/?scenario=anisenergy-parity-convergence&tab=definition");
  await expect(code.first()).toHaveAttribute("aria-readonly", "true");
  await expect(page.getByTestId("study-definition-tab").locator('.cm-content[contenteditable="true"]')).toHaveCount(0);
  await absent("card-enqueue-run-btn", "card-delete-scenario-btn", "study-tree-launch-cta", "study-header-revision-chip",
    "definition-save-new-version-btn", "def-translate-mx3-btn", "def-attach-mx3-btn", "def-right-fem-btn");
  await tab("oracle");
  await expect(page.getByTestId("definition-oracle-calibration-card")).toBeVisible();
  await absent("definition-run-mumax-calibration-btn", "definition-apply-oracle-parity-btn");
  await tab("criteria");
  await expect(page.getByRole("region", { name: "Kryteria scenariusza" })).toBeVisible();
  await absent("definition-add-assertion-btn", "definition-run-dry-eval-btn");
  await tab("variants");
  await expect(page.getByTestId("saved-study-variants")).toBeVisible();
  await absent("study-save-variants-version-btn", "study-launch-campaign-btn");
  await page.getByTestId("saved-study-variants").getByRole("button", { name: "Wyniki" }).click();
  await expect(page.getByTestId("scenario-subtab-results")).toHaveAttribute("aria-selected", "true");
  await tab("dag");
  await expect(page.getByTestId("dag-empty-state").or(page.getByTestId("three-part-verdict-strip"))).toBeVisible();
  await absent("dag-launch-first-campaign", "dag-configure-campaign-btn", "dag-configure-new-campaign-btn", "dag-rerun-campaign-btn");
  await tab("history");
  await expect(page.getByTestId("regression-summary-callout")).toBeVisible();
  await expect(page.getByTestId("scenario-history-table")).toBeVisible();
  await absent("trends-rerun-candidate-btn", "history-repeat-commit-btn", "history-run-current-branch-btn");
  await tab("yaml");
  await expect(page.getByTestId("yaml-tab-editor").locator(".cm-content")).toHaveAttribute("contenteditable", "false");
  await page.goto(origin + "/?scenario=portal-browser-ui&tab=definition");
  await expect(page.getByTestId("ui-stage-studio-tab").locator(".cm-content").first()).toHaveAttribute("aria-readonly", "true");
  await page.getByRole("button", { name: "Działania na wersji" }).click();
  await expect(page.getByTestId("card-toggle-diff-btn")).toBeVisible();
  await absent("card-new-version-btn", "card-enqueue-run-btn", "definition-save-new-version-btn",
    "card-verify-version-btn", "card-activate-version-btn", "card-rollback-version-btn");
}
