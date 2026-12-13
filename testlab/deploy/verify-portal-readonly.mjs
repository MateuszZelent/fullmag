import assert from "node:assert/strict";
import { expect } from "@playwright/test";
import { verifyReadOnlyStudio } from "./verify-portal-readonly-studio.mjs";
import { verifyReadOnlyExecution } from "./verify-portal-readonly-execution.mjs";

// Exercise the real Hub role checks in the disposable in-memory browser fixture.
export async function verifyReadOnly(page, origin, store, oldest, show) {
  const width = page.viewportSize().width;
  const user = store.upsertGitHubUser({ github_id: width, github_login: "reader-" + width });
  store.setUserRbacRole(user.user_id, "viewer");
  const session = store.createUserSession(user.user_id, 900);
  await page.context().addCookies([{
    url: origin, name: "fmv_session", value: session.rawToken, httpOnly: true, sameSite: "Strict",
  }]);
  page.setDefaultTimeout(20000);
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("response", response => {
    if (response.status() === 403) errors.push("Forbidden: " + new URL(response.url()).pathname);
  });
  await page.route("**/api/**", route => {
    const request = route.request();
    if (request.method() === "GET") return route.continue();
    errors.push(request.method() + " " + new URL(request.url()).pathname);
    return route.abort();
  });

  await page.goto(origin);
  const catalog = page.getByTestId("catalog-hub-dashboard");
  await expect(catalog.getByText("Tylko do odczytu")).toBeVisible();
  await expect(catalog.getByTestId("catalog-hub-new-study-btn")).toHaveCount(0);
  await expect(catalog.locator('[data-testid^="catalog-card-"]').first()).toBeVisible();
  await expect(page.getByRole("button", { name: /Synchronizuj/ })).toHaveCount(0);
  await page.keyboard.press("Control+k");
  const options = page.getByRole("option");
  await expect(options.filter({ hasText: "Otwórz kolejkę" })).toHaveCount(1);
  await expect(options.filter({ hasText: /Nowe badanie|Nowy test interfejsu|Synchronizuj zdalne/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByTestId("header-compact-menu-trigger").click();
  await expect(page.getByTestId("header-new-draft")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Synchronizuj/ })).toHaveCount(0);
  await expect(page.getByTestId("header-logout-button")).toBeVisible();
  await page.getByTestId("header-tokens-button").click();
  const tokens = page.getByTestId("api-tokens-modal");
  await expect(tokens.getByText("Brak wygenerowanych tokenów.", { exact: true })).toBeVisible();
  await expect(tokens.getByTestId("mint-token-submit")).toHaveCount(0);
  await page.keyboard.press("Escape");

  for (const view of ["draft", "wizard"]) {
    await page.goto(origin + "/?view=" + view);
    await expect(page.getByRole("heading", { name: "Tylko do odczytu" })).toBeVisible();
    await expect(page.locator("main form")).toHaveCount(0);
    await page.keyboard.press("Control+s");
    await page.getByRole("button", { name: "Przejdź do katalogu" }).click();
    await expect(catalog).toBeVisible();
  }
  await show(page, "viewer-" + width);
  await verifyReadOnlyStudio(page, origin);
  await verifyReadOnlyExecution(page, origin, oldest);
  // A role can change while the cookie and the tab stay open.
  const changeRole = async role => {
    store.setUserRbacRole(user.user_id, role);
    await page.getByTestId("header-compact-menu-trigger").click();
    await page.getByRole("button", { name: "Odśwież dane" }).click();
  };
  await page.goto(origin + "/?view=ui");
  const create = catalog.getByTestId("catalog-hub-new-study-btn");
  await expect(catalog.getByText("Tylko do odczytu")).toBeVisible();
  await changeRole("member");
  await expect(create).toBeVisible();
  await changeRole("viewer");
  await expect(catalog.getByText("Tylko do odczytu")).toBeVisible();
  await expect(create).toHaveCount(0);
  await changeRole("member");
  await create.click();
  const title = page.getByTestId("draft-title");
  await title.fill("Lokalny szkic");
  await changeRole("viewer");
  await expect(page.getByTestId("portal-notice")).toContainText("tylko do odczytu");
  await expect(title).toHaveValue("Lokalny szkic");
  await expect(page.getByTestId("draft-save-button")).toBeDisabled();
  await page.keyboard.press("Control+s");
  await page.getByTestId("scenario-draft-form").getByRole("button", { name: "Anuluj", exact: true }).click();
  await page.getByRole("button", { name: "Porzuć zmiany" }).click();
  await expect(catalog.getByText("Tylko do odczytu")).toBeVisible();
  await expect(create).toHaveCount(0);
  await page.goto(origin + "/?scenario=anisenergy-parity-convergence&tab=criteria");
  await expect(page.getByRole("region", { name: "Kryteria scenariusza" })).toBeVisible();
  await changeRole("member");
  const addCriterion = page.getByTestId("definition-add-assertion-btn");
  await addCriterion.click();
  const tolerance = page.locator('[data-testid^="def-atol-"]').last();
  await tolerance.fill("1.45e-");
  await expect(page.getByTestId("definition-unsaved-strip")).toBeVisible();
  await changeRole("viewer");
  await expect(page.getByTestId("portal-notice")).toContainText("tylko do odczytu");
  await expect(tolerance).toHaveValue("1.45e-");
  await expect(tolerance).not.toBeEditable();
  await expect(addCriterion).toHaveCount(0);
  await expect(page.getByTestId("definition-run-dry-eval-btn")).toHaveCount(0);
  await expect(page.getByTestId("definition-save-new-version-btn")).toHaveCount(0);
  await expect(page.locator(".tl-criteria-table :is(input:not([readonly]), select:enabled, button)")).toHaveCount(0);
  await changeRole("member");
  await expect(tolerance).toBeEditable();
  await expect(tolerance).toHaveValue("1.45e-");
  assert.deepEqual(errors, [], "Viewer navigation must work without writes, permission errors or page exceptions");
  console.log("Viewer", width, "browsed scripts, results, jobs and schedules without writes or forbidden requests");
}
