import assert from "node:assert/strict";
import { resolve } from "node:path";

export async function qualifyStageRecovery({ page, workspaceUrl, outputDir, sessionStatus, normalizePath, fulfillJson }) {
  const runId = "inspector-run";
  const resume = process.env.CONTROL_ROOM_INSPECTOR_RESUME_STEP === "1";
  const digest = "b".repeat(64);
  const stageKind = resume ? "time_evolution" : "eigenmodes";
  const failureId = resume ? "stage-resume-llg-fixture" : "stage-retry-eigen-fixture";
  const stageId = "script-execution-" + "a".repeat(64);
  const rawMessage = resume ? "worker exited with signal: 9 (SIGKILL)" : "cudss_peak_memory_budget_exceeded";
  const message = resume
    ? "The solver process was killed by the system or another process. Check the available memory and resource limits before continuing."
    : "cuDSS needs more GPU memory than the current budget allows. Check free VRAM and the GPU memory limit before retrying.";
  const scope = {
    session_id: sessionStatus.session.session_id,
    session_epoch: sessionStatus.session.session_epoch,
    request_scope_epoch: sessionStatus.session.request_scope_epoch,
  };
  const recoveryPath = "/v2/sessions/current/simulation/stage-recovery";
  let retryAccepted = false;
  let projectorAdvanced = false;
  let exactRetryRequests = 0;
  let clearedNoticeReads = 0;
  let recordingActions = false;
  const unintendedActions = [];

  await page.route("**/v2/**", async (route) => {
    const request = route.request();
    const path = normalizePath(new URL(request.url()).pathname);
    if (path === recoveryPath) {
      if (retryAccepted) clearedNoticeReads += 1;
      return fulfillJson(route, {
        ...scope,
        run_id: runId,
        ...(!retryAccepted && {
          notice: {
            can_retry: true,
            catalog_revision: 20,
            failure_id: failureId,
            last_completed_stage_id: "relax-equilibrium",
            last_completed_stage_kind: "relax",
            message: rawMessage,
            phase: "execution",
            stage_id: stageId,
            stage_kind: stageKind,
            ...(resume && { checkpoint_step: 37, checkpoint_time_s: 3.7e-11, checkpoint_sha256: digest }),
          },
        }),
      });
    }
    if (path === `${recoveryPath}/retry` && request.method() === "POST") {
      assert.deepEqual(request.postDataJSON(), {
        run_id: runId,
        failure_id: failureId,
        expected_catalog_revision: 20,
        ...(resume && { resume_checkpoint_sha256: digest }),
      });
      exactRetryRequests += 1;
      retryAccepted = true;
      return fulfillJson(route, {
        disposition: "accepted", failure_id: failureId, run_id: runId,
      }, 202);
    }
    if (path === "/v2/sessions/current/status") {
      return fulfillJson(route, {
        ...sessionStatus,
        run: { ...sessionStatus.run, run_id: runId, status: projectorAdvanced ? "running" : "failed" },
        lifecycle: { ...sessionStatus.lifecycle, solver: projectorAdvanced ? "running" : "awaiting_command" },
        solver: { ...sessionStatus.solver, state: projectorAdvanced ? "running" : "awaiting_command" },
      });
    }
    if (path === "/v2/sessions/current/simulation/stages/execution") {
      const state = projectorAdvanced ? "running" : "failed";
      return fulfillJson(route, {
        ...scope,
        active_stage_index: 1,
        active_stage_kind: stageKind,
        completed_stage_indexes: [0],
        revision: projectorAdvanced ? 21 : 20,
        run_id: runId,
        runtime_state: projectorAdvanced ? "running" : "failed",
        stage_statuses: ["completed", state],
        stages: [
          { artifact_refs: ["relax-handoff"], index: 0, kind: "relax", stage_id: "relax-equilibrium", status: "completed" },
          { index: 1, kind: stageKind, stage_id: stageId, status: state },
        ],
        total_stages: 2,
      });
    }
    if (recordingActions && path.endsWith("/simulation/commands") && request.method() === "POST") {
      unintendedActions.push(`${request.method()} ${path}`);
    }
    return route.fallback();
  });

  const bytesPerGiB = 1024 ** 3;
  const limit = {
    id: "modal_artifact_bytes", category: "storage_artifacts", label: "Modal result size",
    description: "Maximum logical bytes in one modal result.", unit: "bytes",
    default_value: 2 * bytesPerGiB, current_value: 2 * bytesPerGiB,
    min_value: bytesPerGiB, max_value: 8 * bytesPerGiB,
    default_enforcement_mode: "warn_and_ask", enforcement_mode: "warn_and_ask",
    allowed_enforcement_modes: ["warn_and_ask", "allow_with_warning"],
    editable: true, allows_unlimited: true, requires_restart: false, scope: "workspace",
  };
  let policyRevision = 1;
  await page.route("**/v2/workspace/limits", async (route) => {
    if (route.request().method() === "PATCH") {
      const body = route.request().postDataJSON();
      assert.equal(body.expected_revision, policyRevision);
      assert.equal(body.changes[0].id, limit.id);
      assert.equal(body.changes[0].value, 3 * bytesPerGiB);
      limit.current_value = body.changes[0].value;
      policyRevision += 1;
    }
    return fulfillJson(route, { revision: policyRevision, limits: [limit], storage_free_bytes: 16 * bytesPerGiB });
  });

  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(String(error).slice(0, 500)));

  // Keep the same workspace mounted through the error, settings, and retry.
  await page.goto(workspaceUrl, { waitUntil: "domcontentloaded", timeout: 60_000 });
  const viewport = page.locator('[data-slot-id="viewport-main"]');
  await viewport.waitFor({ state: "attached", timeout: 30_000 });
  await viewport.evaluate((element) => { element.dataset.stageRecoveryCanary = "original"; });
  const dialog = page.getByRole("alertdialog", { name: "Simulation stage failed" });
  const activeDiagnosticsTab = page
    .locator('[aria-selected="true"], [aria-pressed="true"], [aria-current="page"]')
    .filter({ hasText: /^\s*Diagnostics\s*$/ });
  const preparationDiagnosticsDock = page.locator(".fm-simulation-startup__diagnostics-dock");
  const assertWorkspaceView = async () => {
    assert.equal(await activeDiagnosticsTab.count(), 0);
    assert.equal(await preparationDiagnosticsDock.isVisible(), false);
  };
  await dialog.getByText(message, { exact: true }).waitFor();
  await dialog.getByText("Relax · relax-equilibrium", { exact: true }).waitFor();
  recordingActions = true;
  const leavePaused = dialog.getByRole("button", { name: "Leave paused" });
  assert.equal(await leavePaused.evaluate((element) => element === document.activeElement), true);
  await dialog.screenshot({ path: resolve(outputDir, "stage-recovery-failure.png") });
  const details = dialog.locator("details");
  const summary = details.locator("summary");
  await dialog.getByText(resume ? "Time evolution" : "Eigensolve", { exact: true }).waitFor();
  if (resume) {
    await dialog.getByText(/^Step 37 at /).waitFor();
    await dialog.getByRole("button", { name: "Restart stage" }).waitFor();
  }
  assert.equal(await details.getByText(rawMessage, { exact: true }).isVisible(), false);
  await summary.press("Enter");
  await Promise.all([rawMessage, stageId, runId].map((value) =>
    details.getByText(value, { exact: true }).waitFor(),
  ));
  assert.equal(await dialog.evaluate((element) => element.scrollWidth <= element.clientWidth), true);
  await summary.press("Space");
  await details.getByText(rawMessage, { exact: true }).waitFor({ state: "hidden" });
  await leavePaused.click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal(exactRetryRequests, 0);
  assert.equal(await viewport.getAttribute("data-stage-recovery-canary"), "original");
  await assertWorkspaceView();

  await page.getByRole("button", { name: "Review failure", exact: true }).click();
  await dialog.getByRole("button", { name: "Change settings" }).click();
  const settings = page.getByRole("dialog", { name: "Limits & Budgets" });
  await settings.waitFor();
  await assertWorkspaceView();
  assert.equal(await dialog.isVisible(), false);
  const budgetRow = settings.getByRole("article", { name: limit.label });
  await budgetRow.getByText(/^Current:\s*2 GiB\b/).waitFor();
  await budgetRow.getByRole("spinbutton").fill("3");
  const policyUpdated = page.waitForResponse((response) =>
    normalizePath(new URL(response.url()).pathname) === "/v2/workspace/limits" &&
    response.request().method() === "PATCH",
  );
  await budgetRow.getByRole("button", { name: "Save changes" }).click();
  assert.equal((await policyUpdated).status(), 200);
  await budgetRow.getByText(/^Current:\s*3 GiB\b/).waitFor();
  assert.equal(policyRevision, 2);
  await page.keyboard.press("Escape");
  await dialog.getByText(message, { exact: true }).waitFor();

  if (resume) await dialog.getByText(/Earlier samples stay in the previous attempt/).waitFor();
  const noticeCleared = page.waitForResponse(async (response) =>
    normalizePath(new URL(response.url()).pathname) === recoveryPath &&
    response.request().method() === "GET" &&
    response.ok() &&
    !(await response.json()).notice,
  );
  await dialog.getByRole("button", { name: resume ? "Resume from step 37" : "Retry failed stage" }).press("Enter");
  await dialog.getByText(/waiting for the backend/i).waitFor();
  await noticeCleared;
  assert.ok(clearedNoticeReads > 0);
  assert.equal(await dialog.isVisible(), true);
  projectorAdvanced = true;
  await dialog.waitFor({ state: "hidden", timeout: 15_000 });
  assert.equal(exactRetryRequests, 1);
  assert.equal(await viewport.getAttribute("data-stage-recovery-canary"), "original");
  await assertWorkspaceView();
  assert.deepEqual(unintendedActions, []);
  assert.deepEqual(pageErrors, []);
  console.log(JSON.stringify({ result: "stage-recovery-browser-passed", resume, exactRetryRequests, policyRevision }));
}
