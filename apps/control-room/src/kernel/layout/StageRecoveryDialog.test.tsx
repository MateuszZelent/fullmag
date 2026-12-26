import { act, type ComponentProps, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  StageExecutionResource,
  StageRecoveryNotice,
  StageRecoveryResource,
  StageRecoveryRetryResource,
} from "../api/apiTypes";
import { KernelContext } from "../KernelContext";
import type { StageRecoveryResourceState } from "../resources/stageRecoveryResources";
import {
  sessionRequestScopeKey,
  sessionResourceIdentityKey,
  type SessionResourceIdentity,
} from "../resources/sessionResourceIdentity";
import type { ResourceResult } from "../resources/resourceTypes";
import type { KernelApi } from "../types";
import { StageRecoveryDialogHost } from "./StageRecoveryDialog";
import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestElement,
} from "./simulationPreparationTestDom.test-support";
import { subscribeStageRecoverySettingsRequest } from "./stageRecoveryDialogRequest";

vi.mock("@/shared/ui/Dialog", async () => {
  const React = await import("react");
  const DialogContext = React.createContext<{
    onOpenChange: (open: boolean) => void;
    open: boolean;
  }>({
    onOpenChange: () => undefined,
    open: false,
  });

  return {
    Dialog: ({
      children,
      onOpenChange,
      open,
    }: {
      children: ReactNode;
      onOpenChange: (open: boolean) => void;
      open: boolean;
    }) => (
      <DialogContext.Provider value={{ onOpenChange, open }}>
        {children}
      </DialogContext.Provider>
    ),
    DialogContent: ({
      children,
      onOpenAutoFocus,
      onInteractOutside,
      ...props
    }: ComponentProps<"section"> & {
      onInteractOutside?: (event: { preventDefault: () => void }) => void;
      onOpenAutoFocus?: (event: { preventDefault: () => void }) => void;
    }) => {
      void onOpenAutoFocus;
      void onInteractOutside;
      const context = React.useContext(DialogContext);
      return context.open ? (
        <section {...props}>
          {children}
        </section>
      ) : null;
    },
    DialogDescription: (props: ComponentProps<"p">) => <p {...props} />,
    DialogFooter: (props: ComponentProps<"div">) => <div {...props} />,
    DialogHeader: (props: ComponentProps<"div">) => <div {...props} />,
    DialogTitle: (props: ComponentProps<"h2">) => <h2 {...props} />,
  };
});

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly reject: (error: unknown) => void;
  readonly resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, reject, resolve };
}

const identityA: SessionResourceIdentity = {
  requestScopeEpoch: "api-instance:scope-a",
  sessionEpoch: "session-a@1700000000000",
  sessionId: "session-a",
};

const identityB: SessionResourceIdentity = {
  requestScopeEpoch: "api-instance:scope-b",
  sessionEpoch: "session-b@1700000000000",
  sessionId: "session-b",
};

const noticeA: StageRecoveryNotice = {
  can_retry: true,
  catalog_revision: 17,
  failure_id: "failure-a",
  last_completed_stage_id: "stage-1",
  last_completed_stage_kind: "relax",
  message: "The solver stopped after a numerical error.",
  phase: "execution",
  stage_id: "stage-2",
  stage_kind: "eigenmodes",
};

function recoveryResource(
  identity: SessionResourceIdentity,
  notice: StageRecoveryNotice | null = noticeA,
  runId: string | null = "run-a",
): StageRecoveryResourceState {
  const data = {
    request_scope_epoch: identity.requestScopeEpoch,
    run_id: runId,
    session_epoch: identity.sessionEpoch,
    session_id: identity.sessionId,
    notice,
  } as StageRecoveryResource;
  return {
    activeRunId: runId,
    data,
    error: null,
    refetch: vi.fn(),
    revision: notice?.catalog_revision ?? null,
    sessionIdentity: identity,
    sessionIdentityKey: sessionResourceIdentityKey(identity),
    status: "ready",
  };
}

function stageExecution(
  identity: SessionResourceIdentity,
  status = "failed",
  runId = "run-a",
): ResourceResult<StageExecutionResource | null> {
  return {
    data: {
      active_stage_index: null,
      completed_stage_indexes: [0],
      request_scope_epoch: identity.requestScopeEpoch,
      revision: 6,
      run_id: runId,
      runtime_state: "failed",
      session_epoch: identity.sessionEpoch,
      session_id: identity.sessionId,
      stage_statuses: ["completed", status],
      stages: [
        { index: 0, stage_id: "stage-1", status: "completed" },
        { index: 1, stage_id: "stage-2", status },
      ],
      total_stages: 2,
    } as StageExecutionResource,
    error: null,
    refetch: vi.fn(),
    revision: 6,
    status: "ready",
  };
}

function makeKernel(retry: ReturnType<typeof vi.fn>): KernelApi {
  return {
    api: {
      simulation: {
        stageRecovery: { retry },
      },
    },
  } as unknown as KernelApi;
}

function button(container: TestElement, label: string): TestElement {
  return findElement(
    container,
    (element) =>
      element.tagName === "BUTTON" && element.textContent.trim() === label,
    `button ${label}`,
  );
}

function dialog(container: TestElement): TestElement | undefined {
  return findElements(
    container,
    (element) => element.getAttribute("role") === "alertdialog",
  )[0];
}

function installTimersOnTestWindow(): void {
  const testWindow = globalThis.window as unknown as {
    clearInterval?: typeof clearInterval;
    setInterval?: typeof setInterval;
  };
  testWindow.clearInterval = globalThis.clearInterval.bind(globalThis);
  testWindow.setInterval = globalThis.setInterval.bind(globalThis);
}

afterEach(() => vi.restoreAllMocks());

describe("StageRecoveryDialogHost", () => {
  it("shows a readable Armijo alert, keeps the solver record and waits for a decision", async () => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const retry = vi.fn();
    const kernel = makeKernel(retry);
    const message = "projected-gradient BB relaxation failed Armijo line search after 20 backtracks; previous state restored; armijo_reason=non_descent accepted_step=22";
    const resource = recoveryResource(identityA, { ...noticeA, stage_kind: "relax", message });
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <StageRecoveryDialogHost preparation={null} resource={resource} stageExecution={stageExecution(identityA)} />
          </KernelContext.Provider>,
        );
      });
      const alert = findElements(container, (e) => e.getAttribute("role") === "alert")[0];
      expect(alert?.textContent).toContain("step was 22");
      expect(alert?.textContent).not.toContain("armijo_reason");
      expect(container.textContent).toContain("Technical details");
      expect(container.textContent).toContain(message);
      expect(retry).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("opens once for the exact failure, focuses the safe choice, and can be reopened", async () => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const props = {
      preparation: null,
      resource: recoveryResource(identityA),
      stageExecution: stageExecution(identityA),
    };
    const kernel = makeKernel(vi.fn());

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <StageRecoveryDialogHost {...props} />
          </KernelContext.Provider>,
        );
      });
      await act(async () => Promise.resolve());

      expect(dialog(container)).toBeTruthy();
      expect(container.textContent).toContain("The solver stopped after a numerical error.");
      expect(container.textContent).toContain("Eigensolve · stage-2");
      expect(container.textContent).toContain("Relax · stage-1");
      expect(container.textContent).not.toContain("failure-a");
      const safeAction = button(container, "Leave paused");
      expect(dom.document.activeElement).toBe(safeAction);

      await act(async () => safeAction.click());
      expect(dialog(container)).toBeUndefined();
      expect(container.textContent).toContain("Review failure");

      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <StageRecoveryDialogHost {...props} />
          </KernelContext.Provider>,
        );
      });
      expect(dialog(container)).toBeUndefined();

      await act(async () => button(container, "Review failure").click());
      expect(dialog(container)).toBeTruthy();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("retries only the failed stage in its session scope and waits through a cleared notice", async () => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const retryResponse = deferred<StageRecoveryRetryResource>();
    const retry = vi.fn((_body: unknown, _options: unknown) => retryResponse.promise);
    const kernel = makeKernel(retry);
    const resource = recoveryResource(identityA);
    const execution = stageExecution(identityA);
    let props = { preparation: null, resource, stageExecution: execution };

    try {
      const render = async () => {
        await act(async () => {
          root.render(
            <KernelContext.Provider value={kernel}>
              <StageRecoveryDialogHost {...props} />
            </KernelContext.Provider>,
          );
        });
      };
      await render();
      await act(async () => button(container, "Retry failed stage").click());

      expect(retry).toHaveBeenCalledTimes(1);
      expect(retry).toHaveBeenCalledWith(
        {
          run_id: "run-a",
          failure_id: "failure-a",
          expected_catalog_revision: 17,
        },
        expect.objectContaining({
          priority: "high",
          sessionScopeKey: sessionRequestScopeKey(identityA),
          signal: expect.any(AbortSignal),
        }),
      );

      await act(async () => {
        retryResponse.resolve({
          disposition: "accepted",
          failure_id: "failure-a",
          run_id: "run-a",
        });
        await retryResponse.promise;
      });
      expect(container.textContent).toContain("waiting for the backend to begin this stage");
      expect(button(container, "Hide progress")).toBeTruthy();
      expect(button(container, "Change settings").hasAttribute("disabled")).toBe(true);
      expect(resource.refetch).toHaveBeenCalled();
      expect(execution.refetch).toHaveBeenCalled();

      props = {
        ...props,
        resource: recoveryResource(identityA, null),
      };
      await render();
      expect(dialog(container)).toBeTruthy();
      expect(container.textContent).toContain("Eigensolve · stage-2");

      props = {
        ...props,
        stageExecution: stageExecution(identityA, "pending"),
      };
      await render();
      expect(button(container, "Hide progress")).toBeTruthy();

      props = { ...props, stageExecution: stageExecution(identityA, "running") };
      await render();
      await act(async () => Promise.resolve());
      expect(dialog(container)).toBeUndefined();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("hands settings to the host and restores the same failure when settings close", async () => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const kernel = makeKernel(vi.fn());
    const request: {
      current: { failureId: string; onClosed: () => void } | null;
    } = { current: null };
    const unsubscribe = subscribeStageRecoverySettingsRequest((next) => {
      request.current = next;
    });

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <StageRecoveryDialogHost
              preparation={null}
              resource={recoveryResource(identityA)}
              stageExecution={stageExecution(identityA)}
            />
          </KernelContext.Provider>,
        );
      });
      await act(async () => Promise.resolve());
      await act(async () => button(container, "Change settings").click());

      expect(dialog(container)).toBeUndefined();
      expect(request.current?.failureId).toBe("failure-a");
      await act(async () => request.current?.onClosed());
      expect(dialog(container)).toBeTruthy();
      expect(container.textContent).toContain("The solver stopped after a numerical error.");
    } finally {
      unsubscribe();
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it.each([
    ["the session changes", identityB],
    ["another run replaces it", identityA],
  ] as const)("aborts a retry and clears its failure when %s", async (_reason, nextIdentity) => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const pendingRetry = deferred<StageRecoveryRetryResource>();
    const retry = vi.fn(
      (_body: unknown, _options: unknown) => pendingRetry.promise,
    );
    const kernel = makeKernel(retry);
    let props = {
      preparation: null,
      resource: recoveryResource(identityA),
      stageExecution: stageExecution(identityA),
    };

    try {
      const render = async () => {
        await act(async () => {
          root.render(
            <KernelContext.Provider value={kernel}>
              <StageRecoveryDialogHost {...props} />
            </KernelContext.Provider>,
          );
        });
      };
      await render();
      await act(async () => button(container, "Retry failed stage").click());
      const requestOptions = retry.mock.calls[0]?.[1] as { signal: AbortSignal };
      expect(requestOptions.signal.aborted).toBe(false);

      props = {
        preparation: null,
        resource: recoveryResource(nextIdentity, null, "run-b"),
        stageExecution: stageExecution(nextIdentity, "idle", "run-b"),
      };
      await render();
      expect(requestOptions.signal.aborted).toBe(true);
      expect(dialog(container)).toBeUndefined();
      expect(container.textContent).not.toContain("The solver stopped after a numerical error.");

      await act(async () => {
        pendingRetry.resolve({
          disposition: "accepted",
          failure_id: "failure-a",
          run_id: "run-a",
        });
        await pendingRetry.promise;
      });
      expect(dialog(container)).toBeUndefined();
      expect(container.textContent).not.toContain("The solver stopped after a numerical error.");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it.each([
    ["Resume from step 37", true],
    ["Restart stage", false],
  ] as const)("keeps the operator choice explicit for %s", async (label, resume) => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const pending = deferred<StageRecoveryRetryResource>();
    const retry = vi.fn((_body: unknown, _options: unknown) => pending.promise);
    const digest = "a".repeat(64);
    const resource = recoveryResource(identityA, {
      ...noticeA,
      stage_kind: "dynamics",
      checkpoint_step: 37,
      checkpoint_time_s: 3.7e-11,
      checkpoint_sha256: digest,
    });
    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={makeKernel(retry)}>
            <StageRecoveryDialogHost
              preparation={null}
              resource={resource}
              stageExecution={stageExecution(identityA)}
            />
          </KernelContext.Provider>,
        );
      });
      expect(container.textContent).toContain("Step 37");
      expect(container.textContent).toContain("Earlier samples stay in the previous attempt");
      expect(retry).not.toHaveBeenCalled();
      await act(async () => {
        button(container, label).click();
        button(container, label).click();
      });
      expect(retry).toHaveBeenCalledTimes(1);
      expect(retry.mock.calls[0]?.[0]).toEqual({
        run_id: "run-a",
        failure_id: "failure-a",
        expected_catalog_revision: 17,
        ...(resume ? { resume_checkpoint_sha256: digest } : {}),
      });
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("shows a failed POST inline and leaves the exact failure retryable", async () => {
    const dom = installSimulationPreparationTestDom();
    installTimersOnTestWindow();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const retry = vi.fn(
      (_body: unknown, _options: unknown) =>
        Promise.reject(new Error("catalog revision changed")),
    );
    const kernel = makeKernel(retry);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <StageRecoveryDialogHost
              preparation={null}
              resource={recoveryResource(identityA)}
              stageExecution={stageExecution(identityA)}
            />
          </KernelContext.Provider>,
        );
      });
      await act(async () => button(container, "Retry failed stage").click());
      await act(async () => Promise.resolve());

      expect(dialog(container)).toBeTruthy();
      expect(container.textContent).toContain("catalog revision changed");
      expect(button(container, "Retry failed stage").hasAttribute("disabled")).toBe(false);
      expect(container.textContent).not.toContain("diagnostics");

      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <StageRecoveryDialogHost
              preparation={null}
              resource={recoveryResource(identityA, null)}
              stageExecution={stageExecution(identityA, "running")}
            />
          </KernelContext.Provider>,
        );
      });
      expect(dialog(container)).toBeUndefined();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
