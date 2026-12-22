import assert from "node:assert/strict";
import { resolve } from "node:path";

// budget() already reserves shutdown time. Leave at least a quarter for the
// live coupon, even on a short run. Cap the isolated multi-step check at 4 min.
export function preparationProbeTimeout(remainingMs) {
  return Math.min(240_000, Math.floor(remainingMs * 0.75));
}

// Only the first line reaches the receipt. Never attach a child command,
// Playwright stack, URL, response body or the raw child output to that line.
export function preparationProbeFailure(error, elapsedMs, limitMs) {
  const stderr = String(error.stderr ?? "");
  const steps = stderr.matchAll(/^fullmag-preparation:(navigation|http-[1-5]\d\d|viewport|dialog|screenshot|details|reopen|retry|notice|stale|advance|hide|verified)\r?$/gm);
  const step = [...steps].at(-1)?.[1] ?? "startup";
  const signal = /^SIG[A-Z0-9]{1,10}$/.test(error.signal) ? error.signal : "none";
  const code = Number.isInteger(error.code) ? error.code : "none";
  const cause = error.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER" ? "output-limit"
    : error.killed && signal === "SIGTERM" && elapsedMs >= limitMs ? "timeout"
    : signal !== "none" ? "signal" : code === "none" ? "spawn-error" : "exit";
  const hint = /\bTimeoutError\b/.test(stderr) ? "timeout"
    : /\bAssertionError\b/.test(stderr) ? "assertion" : "none";
  return `${cause} step=${step} elapsed_ms=${elapsedMs} limit_ms=${limitMs} ` +
    `code=${code} signal=${signal} killed=${error.killed === true} hint=${hint}`;
}

// Sanitized accepted FEM preparation exit. The process failed before a
// solver step, so no completed stage or checkpoint may be inferred.
const preparationMessage = "FEM preparer exited with code 1\n" +
  "preparation launch validation deadline elapsed: open host resource ledger " +
  "for accepted FEM preparation: session store writer is busy";
const preparationReason = "FEM preparation timed out during launch validation. " +
  "The last check found the resource ledger busy. The solver did not start. " +
  "Wait for writes to finish before retrying this stage.";

function preparationFixture(advanced) {
  const phase = "domain_preparation";
  return {
    preparation_id: advanced ? "fixture-retry" : "fixture-first",
    revision: advanced ? 2 : 1,
    status: advanced ? "running" : "failed",
    started_at_unix_ms: advanced ? 3000 : 1000,
    completed_at_unix_ms: advanced ? null : 2000,
    active_stage_id: advanced ? phase : null,
    requested_execution: { backend: "fem", device: "cpu", mode: "strict", precision: "double" },
    stages: [
      "runtime_startup", "script_materialization", "validation", "planning", phase,
      "meshing", "mesh_postprocessing", "solver_initialization", "ready",
    ].map((id) => ({
      id, label: id === phase ? "Preparation process" : id.replaceAll("_", " "),
      status: id === phase ? (advanced ? "active" : "failed") : "pending",
      detail: id === phase ? "FEM preparation" : "No stage timing available.",
    })),
    log_tail: [],
    failure: advanced ? null : {
      error_code: "accepted_preparation_process_failed",
      stage_id: phase,
      summary: "Preparation failed for stage relax. See stage recovery for the recorded attempt.",
      detail: preparationMessage,
    },
  };
}

export async function qualifyStageRecovery({
  page, workspaceUrl, outputDir, sessionStatus, normalizePath, fulfillJson, preparationRecovery = false,
}) {
  const progress = (step) => {
    if (preparationRecovery && process.env.CONTROL_ROOM_BROWSER_QA_SCENARIO === "woodpile") {
      process.stderr.write(`fullmag-preparation:${step}\n`);
    }
  };
  const runId = "inspector-run";
  const resume = !preparationRecovery && process.env.CONTROL_ROOM_INSPECTOR_RESUME_STEP === "1";
  const digest = "b".repeat(64);
  const stageKind = preparationRecovery ? "relax" : resume ? "time_evolution" : "eigenmodes";
  const failureId = preparationRecovery ? "stage-retry-preparation-fixture"
    : resume ? "stage-resume-llg-fixture" : "stage-retry-eigen-fixture";
  const stageId = preparationRecovery ? "relax" : "script-execution-" + "a".repeat(64);
  const rawMessage = preparationRecovery ? preparationMessage
    : resume ? "worker exited with signal: 9 (SIGKILL)" : "cudss_peak_memory_budget_exceeded";
  const message = preparationRecovery ? preparationReason : resume
    ? "The solver process was killed by the system or another process. Check the available memory and resource limits before continuing."
    : "cuDSS needs more GPU memory than the current budget allows. Check free VRAM and the GPU memory limit before retrying.";
  const catalogRevision = preparationRecovery ? 1 : 20;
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
  let recordingActions = preparationRecovery;
  const unintendedActions = [];
  const preparationPath = "/v2/sessions/current/simulation/preparation";
  let retryRequested = false;
  let automaticRetries = 0;
  let scoped = false;
  let staleKept = false;
  if (preparationRecovery) {
    // Page routes below and the Inspector fixture own every v2 request. Any
    // unhandled request or WebSocket must fail here, never reach a live session.
    await page.context().route("**/v2/**", (route) => {
      unintendedActions.push("unhandled v2 request");
      return route.abort("blockedbyclient");
    });
    await page.context().routeWebSocket("**/v2/**", (socket) => {
      unintendedActions.push("unexpected v2 socket");
      return socket.close();
    });
  }

  await page.route("**/v2/**", async (route) => {
    const request = route.request();
    const path = normalizePath(new URL(request.url()).pathname);
    if (path === recoveryPath) {
      assert.equal(request.method(), "GET");
      if (retryAccepted) clearedNoticeReads += 1;
      return fulfillJson(route, {
        ...scope,
        run_id: runId,
        ...(!retryAccepted && {
          notice: {
            can_retry: true,
            catalog_revision: catalogRevision,
            failure_id: failureId,
            ...(!preparationRecovery && {
              last_completed_stage_id: "relax-equilibrium",
              last_completed_stage_kind: "relax",
            }),
            message: rawMessage,
            phase: preparationRecovery ? "preparation" : "execution",
            stage_id: stageId,
            stage_kind: stageKind,
            ...(resume && { checkpoint_step: 37, checkpoint_time_s: 3.7e-11, checkpoint_sha256: digest }),
          },
        }),
      });
    }
    if (path === `${recoveryPath}/retry` && request.method() === "POST") {
      if (!retryRequested) automaticRetries++;
      if (preparationRecovery) {
        assert.equal(request.headers()["x-fullmag-session-scope"], new URLSearchParams({
          session: scope.session_id, epoch: scope.session_epoch, request_scope_epoch: scope.request_scope_epoch,
        }).toString());
        scoped = true;
      }
      assert.deepEqual(request.postDataJSON(), {
        run_id: runId,
        failure_id: failureId,
        expected_catalog_revision: catalogRevision,
        ...(resume && { resume_checkpoint_sha256: digest }),
      });
      exactRetryRequests += 1;
      retryAccepted = true;
      return fulfillJson(route, {
        disposition: "accepted", failure_id: failureId, run_id: runId,
      }, 202);
    }
    if (preparationRecovery && path === preparationPath) {
      assert.equal(request.method(), "GET");
      return fulfillJson(route, preparationFixture(projectorAdvanced));
    }
    if (path === "/v2/sessions/current/status") {
      if (preparationRecovery) {
        const revision = projectorAdvanced ? 2 : 1;
        return fulfillJson(route, {
          ...sessionStatus,
          run: { ...sessionStatus.run, run_id: runId, stage_label: stageKind, solver_steps: 0 },
          resources: { ...sessionStatus.resources, stages_revision: revision, simulation_preparation_revision: revision },
          lifecycle: { ...sessionStatus.lifecycle, solver: "awaiting_command" },
          solver: { ...sessionStatus.solver, state: "awaiting_command" },
        });
      }
      return fulfillJson(route, {
        ...sessionStatus,
        run: { ...sessionStatus.run, run_id: runId, status: projectorAdvanced ? "running" : "failed" },
        lifecycle: { ...sessionStatus.lifecycle, solver: projectorAdvanced ? "running" : "awaiting_command" },
        solver: { ...sessionStatus.solver, state: projectorAdvanced ? "running" : "awaiting_command" },
      });
    }
    if (path === "/v2/sessions/current/simulation/stages/execution") {
      if (preparationRecovery) {
        const state = projectorAdvanced ? "pending" : "failed";
        return fulfillJson(route, {
          ...scope, run_id: runId, revision: projectorAdvanced ? 2 : 1,
          completed_stage_indexes: [], total_stages: 1, runtime_state: "waiting_for_compute",
          stage_statuses: [state],
          stages: [{ index: 0, kind: stageKind, stage_id: stageId, status: state, converged: false }],
        });
      }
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
  if (preparationRecovery) page.setDefaultTimeout(30_000);
  progress("navigation");
  const navigation = await page.goto(workspaceUrl, { waitUntil: "domcontentloaded", timeout: 60_000 });
  if (preparationRecovery && !navigation?.ok()) {
    progress(`http-${navigation?.status()}`);
    throw new Error("Inspector workspace did not return a successful document");
  }
  progress("viewport");
  const viewport = page.locator('[data-slot-id="viewport-main"]');
  await viewport.waitFor({ state: "attached", timeout: 30_000 });
  await viewport.evaluate((element) => { element.dataset.stageRecoveryCanary = "original"; });
  const dialog = page.getByRole("alertdialog", {
    name: preparationRecovery ? "Simulation preparation failed" : "Simulation stage failed", exact: true,
  });
  const activeDiagnosticsTab = page
    .locator('[aria-selected="true"], [aria-pressed="true"], [aria-current="page"]')
    .filter({ hasText: /^\s*Diagnostics\s*$/ });
  const preparationDiagnosticsDock = page.locator(".fm-simulation-startup__diagnostics-dock");
  const assertWorkspaceView = async () => {
    assert.equal(await activeDiagnosticsTab.count(), 0);
    assert.equal(await preparationDiagnosticsDock.isVisible(), false);
  };
  progress("dialog");
  await dialog.getByText(message, { exact: true }).waitFor();
  if (preparationRecovery) {
    assert.equal(await dialog.locator("#fm-stage-recovery-message").textContent(), message);
    await dialog.getByText("Relax · relax", { exact: true }).waitFor();
    assert.equal(await dialog.getByText("Last completed stage", { exact: true }).count(), 0);
    await dialog.getByRole("button", { name: "Change settings", exact: true }).waitFor();
    await dialog.getByRole("button", { name: "Retry failed stage", exact: true }).waitFor();
    assert.equal(await dialog.getByRole("button", { name: /Resume from step|Restart stage/ }).count(), 0);
  } else {
    await dialog.getByText("Relax · relax-equilibrium", { exact: true }).waitFor();
  }
  recordingActions = true;
  const leavePaused = dialog.getByRole("button", { name: "Leave paused" });
  assert.equal(await leavePaused.evaluate((element) => element === document.activeElement), true);
  progress("screenshot");
  await dialog.screenshot({ path: resolve(outputDir, "stage-recovery-failure.png") });
  progress("details");
  const details = dialog.locator("details");
  const summary = details.locator("summary");
  if (!preparationRecovery) await dialog.getByText(resume ? "Time evolution" : "Eigensolve", { exact: true }).waitFor();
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

  progress("reopen");
  await page.getByRole("button", { name: "Review failure", exact: true }).click();
  if (!preparationRecovery) {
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
  }
  await dialog.getByText(message, { exact: true }).waitFor();

  if (resume) await dialog.getByText(/Earlier samples stay in the previous attempt/).waitFor();
  progress("retry");
  const noticeCleared = page.waitForResponse(async (response) =>
    normalizePath(new URL(response.url()).pathname) === recoveryPath &&
    response.request().method() === "GET" &&
    response.ok() &&
    !(await response.json()).notice,
  );
  const preparationRead = status => page.waitForResponse(async response =>
    normalizePath(new URL(response.url()).pathname) === preparationPath &&
    response.request().method() === "GET" && retryAccepted && response.ok() &&
    (await response.json()).status === status,
  );
  const staleRead = preparationRecovery && preparationRead("failed");
  assert.equal(exactRetryRequests, 0);
  assert.deepEqual(unintendedActions, []);
  retryRequested = true;
  await dialog.getByRole("button", { name: resume ? "Resume from step 37" : "Retry failed stage" }).press("Enter");
  await dialog.getByText(/waiting for the backend/i).waitFor();
  progress("notice");
  await noticeCleared;
  assert.ok(clearedNoticeReads > 0);
  if (preparationRecovery) {
    progress("stale");
    await staleRead;
    await dialog.getByRole("status").filter({ hasText: /waiting for the backend/i }).waitFor();
    staleKept = await dialog.isVisible();
    assert.equal(staleKept, true);
    assert.equal(await dialog.getByRole("button", { name: "Retry failed stage" }).count(), 0);
  }
  assert.equal(await dialog.isVisible(), true);
  progress("advance");
  const advancedRead = preparationRecovery && preparationRead("running");
  projectorAdvanced = true;
  if (preparationRecovery) await advancedRead;
  progress("hide");
  await dialog.waitFor({ state: "hidden", timeout: 15_000 });
  assert.equal(await page.getByRole("complementary", { name: "Simulation stage recovery" }).count(), 0);
  assert.equal(automaticRetries, 0);
  assert.equal(exactRetryRequests, 1);
  assert.equal(await viewport.getAttribute("data-stage-recovery-canary"), "original");
  await assertWorkspaceView();
  assert.deepEqual(unintendedActions, []);
  assert.deepEqual(pageErrors, []);
  progress("verified");
  console.log(JSON.stringify(preparationRecovery ? {
    phase: "preparation", stage_id: stageId, cause: "host-ledger-busy",
    automatic_retries: automaticRetries, retry_requests: exactRetryRequests,
    command_requests: unintendedActions.length, scoped, stale_kept: staleKept, cleared: true,
  } : { result: "stage-recovery-browser-passed", resume, exactRetryRequests, policyRevision }));
}
