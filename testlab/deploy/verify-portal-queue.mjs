import assert from "node:assert/strict";
import { expect } from "@playwright/test";

export function seedQueue(store) {
  const scenario_id = "portal-browser-ui";
  store.createScenarioDraft({
    scenario_id, title: "Test sterowania", goal: "Otwórz przestrzeń roboczą",
    mode: "ui", ui_scope: "interface_only", target: "app-ui", profile: "chromium-headless",
    steps: [{ step_id: "show", action: "Show queue" }],
    assertions: [{ assertion_id: "shown", step_id: "show", kind: "ui.visible",
      locator: { test_id: "queue-view" }, expected: true }],
    entrypoint_source: 'import { test, expect } from "@playwright/test";\n' +
      'test("queue", async ({ page }) => { await expect(page.getByTestId("queue-view")).toBeVisible(); });\n',
    package_files: { "fixtures/sample.txt": "fixture for the new version" },
  });
  const ids = [];
  for (let i = 0; i < 751; i++) {
    const { run } = store.enqueueRun({ scenario_id, environment_id: "env-app-ui", force_rerun: true });
    ids.push(run.lab_run_id);
  }
  return ids[0];
}

export async function verifyQueue(page, origin, oldest, show) {
  const width = page.viewportSize().width;
  const requests = [];
  const details = [];
  page.on("request", req => {
    const url = new URL(req.url());
    if (url.pathname === "/api/runs" && req.method() === "GET") requests.push(url);
    if (url.pathname === "/api/runs/" + oldest && req.method() === "GET") details.push(url);
  });
  await page.goto(origin + "/?view=queue");
  const rows = page.getByTestId("queue-row");
  await expect(rows).toHaveCount(50, { timeout: 20000 });
  await expect(page.getByTestId("run-pipeline-view")).toHaveCount(0);
  await show(page, "queue-" + width);
  const first = await rows.first().innerText();
  await page.getByRole("button", { name: "Starsze uruchomienia" }).click();
  await expect(page.getByText("Strona 2", { exact: true })).toBeVisible();
  await expect(rows).toHaveCount(50);
  assert.notEqual(await rows.first().innerText(), first);
  const search = page.getByRole("searchbox", { name: "Szukaj w historii uruchomień" });
  await search.fill(oldest);
  await expect(rows).toHaveCount(1, { timeout: 15000 });
  await expect(rows.first()).toContainText(oldest);
  assert.ok(requests.some(url => url.searchParams.has("cursor")));
  assert.ok(requests.some(url => url.searchParams.get("q") === oldest));
  assert.ok(requests.every(url => url.searchParams.get("limit") === "50"));
  assert.ok(requests.every(url => url.searchParams.get("view") === "summary"),
    "Queue pages must not load artifacts, evidence, cases or stages");
  assert.equal(details.length, 0);
  const cancel = rows.first().getByRole("button", { name: /Anuluj uruchomienie/ });
  await cancel.click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(cancel).toBeFocused();
  // A row summary must not masquerade as the full run when loading details fails.
  await page.route("**/api/runs/" + oldest, route => route.fulfill({
    status: 503, json: { error: "Przebieg chwilowo niedostępny" },
  }), { times: 1 });
  await rows.first().locator(".tl-run-row__open").press("Enter");
  const alert = page.getByTestId("queue-view").getByRole("alert");
  await expect(alert).toContainText("Przebieg chwilowo niedostępny");
  await expect(page.getByTestId("run-pipeline-view")).toHaveCount(0);
  await alert.getByRole("button", { name: "Spróbuj ponownie" }).click();
  await expect(page.getByTestId("run-pipeline-view")).toHaveAttribute("data-run-id", oldest, { timeout: 15000 });
  assert.equal(new URL(page.url()).searchParams.get("run"), oldest);
  assert.equal(details.length, 2);
  const listRequests = requests.length;
  await page.reload();
  await expect(page.getByTestId("run-pipeline-view")).toHaveAttribute("data-run-id", oldest, { timeout: 15000 });
  await expect(page.getByTestId("pipeline-verdict-badge")).toHaveText("W kolejce");
  assert.equal(requests.length, listRequests, "Deep links should fetch the selected run without the queue");
  const chrome = page.locator(".tl-browser-monitor__chrome");
  assert.ok(await chrome.evaluate(el => Array.from(el.children).every(child =>
    child.getBoundingClientRect().right <= el.getBoundingClientRect().right &&
    (child.classList.contains("tl-browser-url") || child.scrollWidth <= child.clientWidth + 2))),
  "The preview toolbar clips its status");
  await show(page, "attempt-" + width);
  await page.route("**/api/versions/*", route => route.fulfill({ status: 502, json: { error: "fixture" } }), { times: 1 });
  await page.getByRole("button", { name: "Otwórz inspektor" }).click();
  const panel = page.getByTestId("right-inspector-panel");
  await expect(panel.locator(".tl-inspector-identity")).toContainText("W kolejce");
  await expect(panel.locator(".tl-kv-row").filter({ hasText: "Wykonany SHA" })).toContainText("Brak potwierdzenia");
  await page.getByRole("button", { name: "Kontrakt", exact: true }).click();
  await expect(panel.getByRole("alert")).toContainText("Nie udało się pobrać wersji");
  await expect(panel).not.toContainText("Telemetria CPU");
  await panel.getByRole("button", { name: "Spróbuj ponownie" }).click();
  await expect(panel).toContainText("scenario.spec.ts");
  await expect(panel).not.toContainText("scenario.py");
  await show(page, "contract-" + width);
  if (await page.getByRole("dialog").count()) await page.keyboard.press("Escape");
  else await page.getByRole("button", { name: "Zamknij inspektor" }).click();
  await page.getByRole("button", { name: "Wszystkie uruchomienia" }).click();
  await expect(rows).toHaveCount(50);
  console.log("Queue", width, "751 runs, cursor, full search, confirmation and direct link passed");
}
