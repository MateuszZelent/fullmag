import { expect } from "@playwright/test";

export async function verifyReadOnlyExecution(page, origin, oldest) {
  await page.goto(origin + "/?view=queue");
  const rows = page.getByTestId("queue-row");
  await expect(rows).toHaveCount(50, { timeout: 20000 });
  await expect(rows.getByRole("button", { name: /^(Anuluj|Ponów) uruchomienie/ })).toHaveCount(0);
  const search = page.getByRole("searchbox", { name: "Szukaj w historii uruchomień" });
  await search.fill(oldest);
  await expect(rows).toHaveCount(1, { timeout: 15000 });
  await rows.locator(".tl-run-row__open").press("Enter");
  const run = page.getByTestId("run-pipeline-view");
  await expect(run).toHaveAttribute("data-run-id", oldest, { timeout: 15000 });
  await expect(run.getByTestId("pipeline-verdict-badge")).toHaveText("W kolejce");
  await expect(run.getByRole("button", { name: "Anuluj" })).toHaveCount(0);
  await page.getByRole("button", { name: "Wszystkie uruchomienia" }).click();
  await expect(search).toHaveValue(oldest);
  await expect(rows).toHaveCount(1);

  await page.goto(origin + "/?view=matrix");
  const matrix = page.getByTestId("regression-matrix-view");
  await matrix.getByTestId("kpi-needs-rerun").click();
  await expect(matrix.getByRole("button", { name: /Pokaż wszystkie statusy/ })).toBeVisible();
  await expect(matrix.getByTestId("matrix-sync-remote-btn")).toHaveCount(0);
  await expect(matrix.getByTestId("matrix-rerun-impacted-btn")).toHaveCount(0);
  await expect(matrix.getByRole("checkbox", { name: "Uwzględnij też testy bez wyniku" })).toHaveCount(0);

  await page.goto(origin + "/?view=suites");
  const suites = page.getByTestId("suites-pipelines-view");
  await expect(suites.getByRole("heading", { name: /Zestawy testów/ })).toBeVisible();
  await expect(suites.getByRole("button", { name: /^(Zapisz|Uruchom|Synchronizuj|Dodaj)/ })).toHaveCount(0);
  await expect(suites.getByRole("textbox", { name: /^Nazwa (zestawu|pipeline)/ })).toHaveCount(0);
  await expect(suites.getByTestId("target-force-rerun-checkbox")).toHaveCount(0);
  await suites.getByTestId("target-mode-branch").click();
  await expect(suites.getByTestId("target-branch-input")).toBeVisible();

  await page.goto(origin + "/?view=schedules");
  const schedules = page.getByTestId("schedules-view");
  await expect(schedules.getByRole("heading", { name: "Harmonogramy cykliczne" })).toBeVisible();
  await expect(schedules.getByRole("button")).toHaveCount(0);
  await expect(schedules.getByLabel("Nazwa harmonogramu")).toHaveCount(0);
}
