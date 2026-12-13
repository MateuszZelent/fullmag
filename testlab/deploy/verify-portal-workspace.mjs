import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { expect } from "@playwright/test";

const study = "anisenergy-parity-convergence";
const ui = "portal-browser-ui";

export async function verifyStartup(page, requests) {
  const scriptPaths = new Set(requests.filter(u => u.pathname.endsWith(".js")).map(u => u.pathname));
  let bytes = 0;
  for (const script of scriptPaths) {
    assert.match(script, /^\/assets\/[\w.-]+\.js$/);
    assert.doesNotMatch(script, /CodeEditor|Wizard|Charts|DagGraph/);
    bytes += gzipSync(readFileSync(path.join("portal/web/dist", script))).length;
  }
  assert.ok(bytes > 0 && bytes < 180_000, "Initial portal scripts (gzip): " + bytes);
  for (const path of ["/api/runs", "/api/events", "/api/nodes"]) {
    assert.ok(requests.every(url => url.pathname !== path), path + " was requested by the catalog");
  }
  assert.ok(requests.some(url => url.pathname === "/api/stream" && url.searchParams.get("snapshot") === "0"));
  console.log("Catalog", bytes, "bytes of initial JavaScript (gzip), no run history or editor");
}

export async function verifyDock(page, origin, show) {
  const width = page.viewportSize().width;
  const dock = page.getByTestId("bottom-dock");
  const journal = dock.getByRole("button", { name: "Dziennik zdarzeń" });
  await page.route("**/api/events?*", route => route.fulfill({ status: 503, json: { error: "fixture" } }), { times: 1 });
  await journal.click();
  const region = dock.getByRole("region", { name: "Dziennik zdarzeń" });
  await expect(region.getByRole("alert")).toContainText("Nie udało się odświeżyć dziennika");
  await expect(region).not.toContainText("Brak zarejestrowanych");
  await region.getByRole("button", { name: "Spróbuj ponownie" }).click();
  const events = region.locator(".tl-log-row");
  await expect(events).toHaveCount(80);
  await expect(region.getByRole("alert")).toHaveCount(0);
  assert.ok(await region.evaluate(el => el.scrollWidth <= el.clientWidth + 2));
  await show(page, "journal-" + width);
  await journal.click();
  await expect(region).toHaveCount(0);
  await expect(page.getByTestId("catalog-hub-dashboard")).toBeVisible();

  if (width === 1440) {
    let release;
    const delayed = new Promise(resolve => { release = resolve; });
    const slow = async route => { await delayed; await route.fulfill({ status: 502, json: { error: "fixture" } }); };
    await page.route("**/api/provisioner/checkouts", slow, { times: 1 });
    try {
      await page.goto(origin);
      await expect(page.getByTestId("catalog-card-" + study)).toBeVisible();
    } finally { release(); }
    const notice = page.getByTestId("portal-notice").filter({ hasText: "stacje robocze" });
    await expect(notice).toHaveClass(/tl-alert--warn/);
    await notice.getByRole("button", { name: "Spróbuj ponownie" }).click();
    await expect(notice).toHaveCount(0);
    await expect(page.getByTestId("catalog-card-" + study)).toBeVisible();
  }
}

export async function verifyViews(page, origin, show) {
  const width = page.viewportSize().width;
  for (const [view, testId] of [
    ["matrix", "regression-matrix-view"], ["suites", "suites-pipelines-view"],
    ["schedules", "schedules-view"], ["environments", "environments-view"],
    ["draft", "scenario-draft-form"],
  ]) {
    await page.goto(origin + "/?view=" + view);
    await page.getByTestId(testId).waitFor();
    await expect(page.getByTestId("bottom-dock")).toContainText("751");
    await show(page, view + "-" + width);
  }
  await page.goto(origin + "/?scenario=" + ui + "&tab=definition");
  await page.getByTestId("study-definition-tab").waitFor();
  await page.locator(".cm-editor").first().waitFor();
  await expect(page.getByTestId("study-definition-tab")).toContainText("TypeScript");
  await expect(page.getByTestId("def-attach-mx3-btn")).toHaveCount(0);
  await expect(page.getByTestId("definition-oracle-calibration-card")).toHaveCount(0);
  await show(page, "typescript-" + width);
}

// Simulate a lost response after a successful save, then a different author's edit.
// Both writes stay in the local, disposable server created for this browser gate.
async function verifyVersionRetry(page, origin) {
  const width = page.viewportSize().width;
  const endpoint = origin + "/api/scenarios/" + ui + "/versions";
  const editor = page.locator(".cm-content[contenteditable=true]").first();
  const marker = "// revision for " + width;
  await page.goto(origin + "/?scenario=" + ui + "&tab=definition");
  await editor.waitFor();
  await editor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.insertText(marker + "\n");
  const save = page.getByTestId("definition-save-new-version-btn").filter({ visible: true }).first();
  const keys = [];
  let pinned;
  let later;
  const intercept = async route => {
    const request = route.request();
    if (request.method() !== "POST") return route.fallback();
    const input = request.postDataJSON();
    keys.push(request.headers()["idempotency-key"]);
    const response = await route.fetch();
    const reply = await response.json();
    if (!response.ok()) return route.fulfill({ response });
    if (keys.length > 1) return route.fulfill({ response });
    pinned = reply.version.version_id;
    const second = await page.request.post(endpoint, {
      data: { ...input, title: "Zmiana drugiego autora", entrypoint_source: "// other author\n" },
    });
    later = (await second.json()).version?.version_id;
    await route.fulfill({ status: 503, json: { error: "Przerwane połączenie z Hubem" } });
  };
  await page.route(endpoint, intercept);
  try {
    await save.click();
    await expect(page.getByText("Przerwane połączenie z Hubem", { exact: true })).toBeVisible();
    await expect(editor).toContainText(marker);
    assert.ok(pinned && later && pinned !== later);
    await save.click();
    await expect.poll(() => new URL(page.url()).searchParams.get("version")).toBe(pinned);
    assert.ok(keys[0]);
    assert.deepEqual(keys, [keys[0], keys[0]]);
    await page.reload();
    await expect(editor).toContainText(marker);
    const companion = await page.request.get(origin + "/api/versions/" + encodeURIComponent(pinned) + "/files/fixtures/sample.txt");
    assert.equal((await companion.json()).file.content, "fixture for the new version");
    const detail = await page.request.get(origin + "/api/scenarios/" + ui);
    assert.equal((await detail.json()).scenario.latest_version_id, later);
    console.log("Save", width, "exact version and companion file preserved after retry, intervening edit and reload");
  } finally {
    await page.unroute(endpoint, intercept);
  }
}

async function verifyEnvironmentSelection(page, origin, show) {
  const width = page.viewportSize().width;
  const path = "/home/operator/worktrees/same-name-on-distinct-nodes/";
  const checkouts = ["east", "west"].map((id, i) => ({
    checkout_id: "master", node_id: id, commit_sha: (i ? "b" : "a").repeat(40),
    compose_project: "fullmag-master", path: path + id, branch: "master", label: "Fullmag master",
    running: true, healthy: true, dirty: Boolean(i), frontend_port: 3197,
  }));
  const nodes = checkouts.map(co => ({
    node_id: co.node_id, display_name: "Stacja " + co.node_id, status: "online", checkouts: [co],
    main_repo: path, gpu_available: true, gpu_devices: [{ model: "GPU lokalne", uuid: "gpu-" + "0".repeat(36) }],
  }));
  const targets = /\/api\/(nodes|provisioner\/checkouts)$/;
  const status = route => route.fulfill({ json: { nodes, checkouts, available: true } });
  await page.route(targets, status);
  try {
    await page.goto(origin + "/?view=environments");
    const view = page.getByTestId("environments-view");
    const east = view.getByRole("button", { name: /Wybierz źródła.*east/ });
    const west = view.getByRole("button", { name: /Wybierz źródła.*west/ });
    await expect(east).toHaveAttribute("aria-pressed", "false");
    await west.click();
    await expect(west).toHaveAttribute("aria-pressed", "true");
    await expect(east).toHaveAttribute("aria-pressed", "false");
    await show(page, "sources-" + width);
    await page.keyboard.press("Control+k");
    const search = page.getByRole("combobox", { name: "Szukaj scenariuszy i poleceń" });
    await search.fill(ui);
    await search.press("Enter");
    await page.getByTestId("study-header-revision-chip").click();
    const card = page.getByTestId("scenario-card");
    await expect(card.getByTestId("target-node-select")).toHaveValue("west");
    await expect(card.getByTestId("target-worktree-dirty-badge")).toBeVisible();
    await card.getByTestId("target-node-select").selectOption("east");
    await expect(card.getByTestId("target-worktree-dirty-badge")).toHaveCount(0);
    await show(page, "target-" + width);
    console.log("Sources", width, "checkout identity and dirty state isolated by node");
  } finally {
    await page.unroute(targets, status);
  }
}

export async function verifyWorkspace(page, origin, show) {
  const width = page.viewportSize().width;
  await page.goto(origin);
  const dashboard = page.getByTestId("catalog-hub-dashboard");
  const card = page.getByTestId("catalog-card-" + study);
  await expect(card).toBeVisible();
  const search = page.getByRole("searchbox", { name: "Szukaj w katalogu" });
  await search.fill("anisenergy convergence");
  await expect(page.locator(".tl-catalog-row")).toHaveCount(1);

  await page.route("**/api/scenarios/" + study + "?*", route => route.fulfill({
    status: 502, json: { error: "fixture" },
  }), { times: 1 });
  await card.click();
  const alert = page.getByTestId("portal-notice");
  await expect(alert).toHaveAttribute("role", "alert");
  await expect(alert).toHaveClass(/tl-alert--danger/);
  await alert.getByRole("button", { name: "Spróbuj ponownie" }).click();
  const editor = page.locator(".cm-content").first();
  await editor.waitFor();
  await expect(alert).toHaveCount(0);
  const url = new URL(page.url());
  assert.equal(url.searchParams.get("scenario"), study);
  assert.ok(url.searchParams.has("version"));
  if (width >= 1280) {
    const [left, right] = await page.locator(".tl-split-editor .cm-editor").evaluateAll(els =>
      els.map(el => el.getBoundingClientRect()));
    assert.ok(left.width > 310 && right.left >= left.right && Math.abs(right.top - left.top) < 60);
    assert.ok(Math.max(left.top, right.top) < page.viewportSize().height - 240);
  }

  const inspector = page.getByRole("button", { name: "Otwórz inspektor" });
  await inspector.click();
  const panel = page.getByTestId("right-inspector-panel");
  await expect(panel).toBeVisible();
  await expect(panel.locator(".tl-fact-tile").filter({ hasText: "Kryteria" })).toHaveText("Kryteria2");
  await expect(panel.getByTestId("right-inspector-context-card")).toContainText("Ukończenie obliczeń1");
  await expect(panel.getByTestId("right-inspector-context-card")).toContainText("Kryteria liczbowe1");
  await expect(panel.locator(".tl-inspector-identity")).toContainText("Aktywna");
  await show(page, "inspector-" + width);
  if (await page.getByRole("dialog").count()) {
    await page.keyboard.press("Escape");
    await expect(inspector).toBeFocused();
  } else {
    await page.getByRole("button", { name: "Zamknij inspektor" }).click();
  }
  await editor.focus();
  await page.keyboard.press("Tab");
  await expect(editor).not.toBeFocused();
  await editor.focus();
  await page.keyboard.press("Control+Home");
  await page.keyboard.insertText("// unsaved\n");
  await expect(editor).toContainText("// unsaved");
  await expect(page.locator(".tl-studio-header .tl-edited")).toBeVisible();
  await page.goBack();
  await page.getByRole("dialog", { name: /Porzucić niezapisane zmiany/ }).waitFor();
  await page.keyboard.press("Escape");
  await expect(editor).toContainText("// unsaved");
  assert.equal(page.url(), url.href);
  await page.goBack();
  await page.getByRole("dialog").getByRole("button", { name: "Porzuć zmiany" }).click();
  await expect(dashboard).toBeVisible();
  await expect(search).toHaveValue("anisenergy convergence");
  await page.goForward();
  await editor.waitFor();
  await expect(editor).not.toContainText("// unsaved");
  await page.getByTestId("def-layout-split").click();
  const fem = page.getByTestId("def-right-fem-btn");
  const [preview] = await Promise.all([
    page.waitForResponse(response => response.url() === origin + "/api/studies/render-variants" &&
      response.request().postDataJSON().variants?.[0]?.variant_id === "fem-gpu-robin"),
    fem.click(),
  ]);
  assert.ok(preview.ok(), "Selecting the FEM comparison must still render the preview");
  await expect(fem).toHaveAttribute("aria-pressed", "true");
  await page.getByTestId("scenario-subtab-criteria").click();
  await page.getByRole("region", { name: "Tabela asercji i wartości oczekiwanych" }).waitFor();
  await show(page, "criteria-" + width);
  await page.reload();
  await expect(page.getByTestId("scenario-subtab-criteria")).toHaveAttribute("aria-selected", "true");
  await page.getByTestId("scenario-subtab-yaml").click();
  await expect(page.getByTestId("yaml-tab-editor").locator(".cm-content")).toHaveAttribute("contenteditable", "false");

  await page.keyboard.press("Control+k");
  const box = page.getByRole("combobox", { name: "Szukaj scenariuszy i poleceń" });
  await expect(box).toBeFocused();
  const selected = await box.getAttribute("aria-activedescendant");
  await box.press("ArrowDown");
  await expect(box).not.toHaveAttribute("aria-activedescendant", selected);
  await box.press("ArrowUp");
  await expect(box).toHaveAttribute("aria-activedescendant", selected);
  await box.fill(ui);
  await box.press("Enter");
  await expect(page.getByTestId("scenario-card")).toHaveAttribute("data-scenario-id", ui);
  await verifyEnvironmentSelection(page, origin, show);
  await verifyVersionRetry(page, origin);
  console.log("Workspace", width, "retry, panels, draft protection, history traversal and command palette passed");
}

async function verifyManagementDialogs(page, show) {
  const width = page.viewportSize().width;
  const account = page.getByTestId("header-compact-menu-trigger");
  let pendingComparison = false;
  const mutations = [];
  const fixture = async route => {
    const req = route.request();
    if (req.method() !== "GET") {
      mutations.push(req.method());
      return route.fulfill({ status: 405 });
    }
    const pathname = new URL(req.url()).pathname;
    if (pathname === "/api/auth/tokens") {
      return route.fulfill({ json: { tokens: [{
        label: "Stacja testowa", token_id: "fixture", token_prefix: "demo", scopes: ["reporter"],
        allowed_environment_ids: [], created_at: "2026-10-10T00:00:00Z", last_used_at: null,
      }] } });
    }
    return route.fulfill({ json: { update: {
      supported: true, update_available: true, in_progress: false, target_branch: "master",
      installed_commit_sha: "1".repeat(40), remote_commit_sha: "2".repeat(40), installed_branch: "master",
      installed_built_at: "2026-10-10T00:00:00Z", remote_commit_title: "Update test portal",
      testlab_files_changed: ["testlab/portal/web/src/components/StudyVariantsCampaignTab.tsx"],
      testlab_files_changed_total: 1, commits_behind: 1,
      update_reason: pendingComparison ? "Hub czeka na pełną listę zmian." : "Zmieniono kod portalu.",
      auto_update_enabled: true, auto_update_only_when_idle: true, queue_pending: 0, queue_running: 0,
      updater_state: pendingComparison ? "idle" : "rolled_back",
      diff_status: pendingComparison ? "unknown" : "ahead",
      last_error: pendingComparison ? null : "Nowa wersja nie przeszła testu startowego.",
      log_tail: "Previous version restored",
    } } });
  };
  const endpoints = /\/api\/(auth\/tokens|admin\/hub-update)(\/.*)?$/;
  await page.route(endpoints, fixture);
  const close = async dialog => {
    const dismiss = dialog.locator(".tl-tokens-dialog__head button");
    await dismiss.focus();
    await page.keyboard.press("Shift+Tab");
    await expect.poll(() => dialog.evaluate(el =>
      el.contains(document.activeElement) && !document.activeElement?.closest(".tl-tokens-dialog__head"),
    )).toBe(true);
    await page.keyboard.press("Tab");
    await expect(dismiss).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(account).toBeFocused();
  };
  await account.click();
  await page.getByTestId("header-tokens-button").click();
  const tokens = page.getByTestId("api-tokens-modal");
  await expect(tokens).toContainText("Stacja testowa");
  await show(page, "tokens-" + width);
  await tokens.getByRole("button", { name: /Unieważnij token/ }).click();
  await expect(page.getByTestId("confirm-dialog-cancel").filter({ visible: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(tokens).toBeVisible();
  await close(tokens);

  await account.click();
  await page.getByTestId("header-compact-menu-popover").getByRole("button", { name: /aktualizacja Hubu/i }).click();
  const update = page.getByTestId("hub-update-modal");
  await expect(update.getByRole("status")).toHaveText("Przywrócono poprzednią wersję");
  await update.locator("summary").click();
  await expect(update.locator(".tl-update-files")).toContainText("StudyVariantsCampaignTab.tsx");
  await show(page, "update-" + width);
  await update.getByTestId("hub-update-trigger-btn").click();
  await expect(page.getByRole("dialog", { name: "Zaktualizować Hub?" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(update.getByTestId("hub-update-trigger-btn")).toBeFocused();
  pendingComparison = true;
  await update.getByRole("button", { name: "Odśwież", exact: true }).click();
  await expect(update.getByRole("status")).toHaveText("Oczekiwanie na porównanie Git");
  await expect(update.locator(".tl-update-files summary")).toContainText("Niepełna lista");
  await close(update);
  await page.unroute(endpoints, fixture);
  assert.deepEqual(mutations, []);
}

export async function verifyLogin(page, origin, show) {
  const width = page.viewportSize().width;
  let authenticated = false;
  const authStatus = route => route.fulfill({ json: {
    auth_mode: "github_oauth", authenticated, is_admin: authenticated,
    user: authenticated ? { github_login: "test-user" } : null,
    public_origin: origin, github_repo: "example/project",
  } });
  await page.route("**/api/auth/status", authStatus);
  await page.route("**/api/auth/github/start", route => {
    authenticated = true;
    return route.fulfill({ status: 302, headers: { location: origin + "/" } });
  }, { times: 1 });
  await page.goto(origin + "/?scenario=" + study + "&tab=criteria&extra=ignore");
  const signIn = page.getByTestId("github-login-button");
  await signIn.waitFor();
  await show(page, "login-" + width);
  await signIn.click();
  await expect(page.getByTestId("scenario-subtab-criteria")).toHaveAttribute("aria-selected", "true");
  assert.equal(new URL(page.url()).searchParams.get("scenario"), study);
  assert.equal(new URL(page.url()).searchParams.has("extra"), false);
  await page.goto(origin);
  await page.getByTestId("catalog-hub-dashboard").waitFor();
  await verifyManagementDialogs(page, show);
  await page.unroute("**/api/auth/status", authStatus);
  console.log("Login", width, "the original criteria view is restored once with an isolated authorization fixture");
}
