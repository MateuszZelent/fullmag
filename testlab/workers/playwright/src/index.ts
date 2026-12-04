import { appendFileSync, readFileSync } from "node:fs";

import { expect, test as base, type Locator, type Page } from "@playwright/test";
import type {
  ScenarioAssertion,
  ScenarioManifestV1,
  UiLocator,
} from "@testlab/contracts";

export interface ObservedAssertionLogEntry {
  readonly assertion_id: string;
  readonly producer_id: "runner-ui-observer";
  readonly target_execution_id: string | null;
  readonly kind: ScenarioAssertion["kind"];
  readonly artifact_path: string | null;
  readonly artifact_sha256: string | null;
  readonly reference_id: string | null;
  readonly expected: unknown;
  readonly observed: unknown;
  readonly deviation: Record<string, unknown> | null;
  readonly passed: boolean;
  readonly observed_at: string;
}

export interface LabFixture {
  readonly sessionId: string;
  readonly manifest: ScenarioManifestV1;
  check(assertionId: string): Promise<void>;
}

function loadPinnedManifest(): ScenarioManifestV1 {
  const manifestPath = process.env.TESTLAB_MANIFEST_JSON_PATH;
  if (!manifestPath) {
    throw new Error("TESTLAB_MANIFEST_JSON_PATH is not set by runner-ui supervisor.");
  }
  return JSON.parse(readFileSync(manifestPath, "utf8")) as ScenarioManifestV1;
}

function appendObserverEntry(entry: ObservedAssertionLogEntry): void {
  const logPath = process.env.TESTLAB_OBSERVER_LOG_PATH;
  if (!logPath) {
    throw new Error("TESTLAB_OBSERVER_LOG_PATH is not set by runner-ui supervisor.");
  }
  appendFileSync(logPath, `${JSON.stringify(entry)}\n`, "utf8");
}

function resolveLocator(page: Page, locator: UiLocator): Locator {
  if ("test_id" in locator) {
    return page.getByTestId(locator.test_id);
  }
  return page.getByRole(
    locator.role as Parameters<Page["getByRole"]>[0],
    locator.name ? { name: locator.name } : undefined,
  );
}

async function waitForObservedSolver(
  observerBaseUrl: string,
  sessionId: string,
  timeoutMs: number,
): Promise<{
  target_execution_id: string | null;
  status: string | null;
  resolved_profile: string | null;
}> {
  const deadline = Date.now() + timeoutMs;
  const endpoint = `${observerBaseUrl.replace(/\/+$/, "")}/api/testlab/executions/latest?session=${encodeURIComponent(sessionId)}`;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(endpoint, { headers: { Accept: "application/json" } });
      if (res.ok) {
        const body = (await res.json()) as {
          execution?: {
            target_execution_id?: string | null;
            status?: string | null;
            resolved_profile?: string | null;
          } | null;
        };
        const exec = body.execution;
        if (exec && exec.target_execution_id && (exec.status === "completed" || exec.status === "failed")) {
          return {
            target_execution_id: exec.target_execution_id,
            status: exec.status,
            resolved_profile: exec.resolved_profile ?? null,
          };
        }
      }
    } catch {
      // Target observer may still be processing the compute request.
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  return { target_execution_id: null, status: null, resolved_profile: null };
}

export const test = base.extend<{ lab: LabFixture }>({
  lab: async ({ page }, use) => {
    const manifest = loadPinnedManifest();
    const sessionId = process.env.TESTLAB_BROWSER_SESSION_ID ?? `sess-${Date.now()}`;
    const assertionTimeoutMs = Math.max(
      2000,
      Math.min(15_000, Number(process.env.TESTLAB_ASSERTION_TIMEOUT_MS ?? "10000")),
    );

    // Attach trusted session correlation header to browser context so the target system
    // links UI-triggered solver executions back to this exact attempt.
    await page.context().setExtraHTTPHeaders({
      "X-TestLab-Session": sessionId,
    });

    const assertionsById = new Map<string, ScenarioAssertion>(
      manifest.assertions.map((a) => [a.assertion_id, a]),
    );

    const lab: LabFixture = {
      sessionId,
      manifest,
      async check(assertionId: string): Promise<void> {
        const assertion = assertionsById.get(assertionId);
        if (!assertion) {
          throw new Error(
            `Asercja '${assertionId}' nie istnieje w przypiętym manifeście scenariusza '${manifest.scenario_id}'.`,
          );
        }

        const now = new Date().toISOString();

        if (assertion.kind === "ui.visible") {
          const loc = resolveLocator(page, assertion.locator);
          let passed = false;
          let observed = false;
          try {
            if (assertion.expected) {
              await expect(loc).toBeVisible({ timeout: assertionTimeoutMs });
              observed = true;
              passed = true;
            } else {
              await expect(loc).toBeHidden({ timeout: assertionTimeoutMs });
              observed = false;
              passed = true;
            }
          } catch {
            observed = await loc.isVisible().catch(() => false);
            passed = observed === assertion.expected;
          }

          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: null,
            kind: assertion.kind,
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: assertion.expected,
            observed,
            deviation: passed ? null : { reason: "VISIBILITY_MISMATCH" },
            passed,
            observed_at: now,
          });

          if (!passed) {
            throw new Error(
              `Asercja ${assertion.assertion_id} (ui.visible) niezaliczona: oczekiwano ${String(assertion.expected)}, zaobserwowano ${String(observed)}.`,
            );
          }
          return;
        }

        if (assertion.kind === "ui.text") {
          const loc = resolveLocator(page, assertion.locator);
          let passed = false;
          let observed = "";
          try {
            await expect(loc).toContainText(assertion.expected, { timeout: assertionTimeoutMs });
            observed = ((await loc.textContent()) ?? "").trim();
            passed = true;
          } catch {
            observed = ((await loc.textContent().catch(() => "")) ?? "").trim();
            passed = observed.includes(assertion.expected);
          }

          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: null,
            kind: assertion.kind,
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: assertion.expected,
            observed,
            deviation: passed ? null : { reason: "TEXT_MISMATCH" },
            passed,
            observed_at: now,
          });

          if (!passed) {
            throw new Error(
              `Asercja ${assertion.assertion_id} (ui.text) niezaliczona: oczekiwano '${assertion.expected}', zaobserwowano '${observed}'.`,
            );
          }
          return;
        }

        if (assertion.kind === "ui.value") {
          const loc = resolveLocator(page, assertion.locator);
          const expectedStr = String(assertion.expected);
          let passed = false;
          let observed = "";
          try {
            await expect(loc).toHaveValue(expectedStr, { timeout: assertionTimeoutMs });
            observed = await loc.inputValue();
            passed = true;
          } catch {
            observed = await loc.inputValue().catch(() => "");
            passed = observed === expectedStr;
          }

          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: null,
            kind: assertion.kind,
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: assertion.expected,
            observed,
            deviation: passed ? null : { reason: "VALUE_MISMATCH" },
            passed,
            observed_at: now,
          });

          if (!passed) {
            throw new Error(
              `Asercja ${assertion.assertion_id} (ui.value) niezaliczona: oczekiwano '${expectedStr}', zaobserwowano '${observed}'.`,
            );
          }
          return;
        }

        if (assertion.kind === "solver.completed") {
          const observerUrl = process.env.TESTLAB_TARGET_OBSERVER_URL;
          if (!observerUrl) {
            // Supervisor will resolve solver linkage independently after spec finishes.
            return;
          }
          const observedSolver = await waitForObservedSolver(
            observerUrl,
            sessionId,
            assertionTimeoutMs,
          );
          if (!observedSolver.target_execution_id) {
            // Do not forge evidence; runner-ui supervisor & portal will record MISSING_TARGET_EXECUTION_ID -> incomplete.
            return;
          }
          const profileOk =
            !assertion.expected_profile ||
            observedSolver.resolved_profile === assertion.expected_profile;
          const passed = observedSolver.status === "completed" && profileOk;
          appendObserverEntry({
            assertion_id: assertion.assertion_id,
            producer_id: "runner-ui-observer",
            target_execution_id: observedSolver.target_execution_id,
            kind: "solver.completed",
            artifact_path: null,
            artifact_sha256: null,
            reference_id: null,
            expected: {
              completed: true,
              ...(assertion.expected_profile ? { profile: assertion.expected_profile } : {}),
            },
            observed: observedSolver,
            deviation: passed ? null : { reason: "SOLVER_STATUS_OR_PROFILE_MISMATCH" },
            passed,
            observed_at: now,
          });
          return;
        }
      },
    };

    await use(lab);
  },
});

export { expect };
