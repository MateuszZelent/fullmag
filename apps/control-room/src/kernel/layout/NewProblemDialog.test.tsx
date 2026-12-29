import { act, type ComponentProps, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  MODEL_READINESS_PATH,
  MODEL_SCENE_PATH,
  PLATFORM_GPUS_PATH,
  SESSIONS_PATH,
  SESSION_CURRENT_PATH,
  PLATFORM_OUTPUT_STORAGE_PATH,
} from "../api/apiPaths";
import type {
  PlatformCapabilitiesResource,
  PlatformGpuInventoryResource,
} from "../api/apiTypes";
import { PendingFormRegistry } from "../authoring/PendingFormRegistry";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { KernelContext } from "../KernelContext";
import { SESSION_STATUS_RESOURCE_KEY } from "../resources/useSessionStatus";
import { sessionRequestScopeKey } from "../resources/sessionResourceIdentity";
import type { KernelApi } from "../types";
import {
  findElement,
  findElements,
  installSimulationPreparationTestDom,
  TestElement,
  TestEvent,
} from "./simulationPreparationTestDom.test-support";

import {
  cancelDomainSetupNavigation,
  pendingDomainSetupNavigation,
  pendingDomainSetupNavigationTarget,
} from "./domainSetupNavigation";
import { homeView } from "./homeView";
import { resetLocalViewStateForTests } from "./localViewState";
import { NewProblemDialog } from "./NewProblemDialog";
import {
  clearPendingTabSessionReplacement,
  consumePendingTabSessionReplacement,
} from "./tabRoutes";

const DEFAULT_STORAGE_RESOURCE = {
  data: {
    output_parent: "C:/simulations",
    temp_parent: "C:/simulations/.fullmag-tmp",
    data_format: "zarr" as const,
    cleanup: "on_success" as const,
    existing_output: "timestamp" as const,
    supported_formats: ["zarr"] as ("zarr" | "hdf5")[],
    hdf5_unavailable_reason: "HDF5 unavailable in this runtime",
  },
  status: "ready" as "ready" | "loading" | "error" | "idle",
  error: null as { message: string } | null,
  refetch: vi.fn(),
  revision: null as string | null,
};

const testMockState = vi.hoisted(() => ({
  identity: null as {
    requestScopeEpoch: string;
    sessionEpoch: string;
    sessionId: string;
  } | null,
  sessions: null as {
    schema_version: string;
    sessions: Array<{
      current: boolean;
      name: string;
      session_id: string;
      status: string;
    }>;
  } | null,
  storageDefaults: null as typeof DEFAULT_STORAGE_RESOURCE | null,
}));

vi.mock("@/shared/ui/Dialog", () => ({
  Dialog: ({ children }: { children: ReactNode }) => <>{children}</>,
  DialogClose: ({ children }: { children: ReactNode }) => <>{children}</>,
  DialogContent: ({ children, ...props }: ComponentProps<"section">) => (
    <section {...props}>{children}</section>
  ),
  DialogDescription: (props: ComponentProps<"p">) => <p {...props} />,
  DialogFooter: (props: ComponentProps<"footer">) => <footer {...props} />,
  DialogHeader: (props: ComponentProps<"header">) => <header {...props} />,
  DialogTitle: (props: ComponentProps<"h2">) => <h2 {...props} />,
}));

vi.mock("../resources/useOutputStorageDefaults", () => ({
  useOutputStorageDefaults: () => testMockState.storageDefaults ?? DEFAULT_STORAGE_RESOURCE,
}));

vi.mock("../resources/useSessionStatus", () => ({
  SESSION_STATUS_RESOURCE_KEY: "session:status",
  useSessionResourceIdentity: () => testMockState.identity,
}));

vi.mock("../resources/useSessionCollection", () => ({
  useSessionCollection: () => ({
    resource: {
      data: testMockState.sessions,
      error: null,
      refetch: vi.fn(),
      revision: null,
      status: testMockState.sessions ? "ready" : "loading",
    },
    state: testMockState.sessions ? "ready" : "loading",
  }),
}));

vi.mock("@/shared/ui/Select", () => ({
  Select: ({ children }: { children: ReactNode }) => <>{children}</>,
  SelectTrigger: (props: ComponentProps<"button">) => <button type="button" {...props} />,
  SelectValue: () => null,
  SelectContent: () => null,
  SelectItem: ({ children }: { children: ReactNode }) => <span>{children}</span>,
}));

afterEach(() => {
  vi.restoreAllMocks();
  resetLocalViewStateForTests();
  clearPendingTabSessionReplacement();
  testMockState.identity = null;
  testMockState.sessions = null;
  testMockState.storageDefaults = null;
});

describe("NewProblemDialog", () => {
  it("explains FEM domain setup and per-run device selection", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });

    try {
      expect(findElement(body, (item) => item.tagName === "SUMMARY" && item.textContent === "Output and storage",
        "Output settings disclosure")).toBeTruthy();
      await act(async () => findRadio(body, "FEM").click());

      expect(body.textContent).toContain(
        "Preparation preview · CPU · Double precision",
      );
      expect(body.textContent).toContain(
        "Configure Universe domain policy now or later; automatic bounds are derived after geometry is added.",
      );
      expect(body.textContent).toContain("Configure now opens the existing Universe Inspector after this simulation is created.");
      expect(body.textContent).toContain(
        "CPU and double precision are preparation defaults. Choose the device per run in Study > Execution.",
      );
    } finally {
      await dispose();
    }
  });

  it("offers FDM domain/grid setup now or later", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });

    try {
      expect(body.textContent).toContain(
        "Configure Universe bounds and grid settings now or later; automatic bounds are derived after geometry is added.",
      );
      expect(findRadio(body, "Configure later").getAttribute("aria-checked")).toBe("true");
      expect(findRadio(body, "Configure now").getAttribute("aria-checked")).toBe("false");
    } finally {
      await dispose();
    }
  });

  it("allows selecting Single (f32) for FDM, displays CPU/GPU availability, and submits GPU/single", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });

    try {
      expect(findRadio(body, "Double (f64)").getAttribute("aria-checked")).toBe("true");
      expect(findRadio(body, "Single (f32)").getAttribute("aria-checked")).toBe("false");

      await act(async () => findRadio(body, "Single (f32)").click());

      expect(body.textContent).toContain("Preparation preview · GPU · Single precision");
      expect(body.textContent).toContain("CPU solver supports Double (f64) only.");
      expect(body.textContent).toContain("Available · initial");

      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          backend: "fdm",
          device: "gpu",
          precision: "single",
        }),
      );
    } finally {
      await dispose();
    }
  });

  it("keeps FEM on available double precision and explains why f32 is unavailable", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });

    try {
      await act(async () => findRadio(body, "Single (f32)").click());
      await act(async () => findRadio(body, "FEM").click());

      const createButton = findButton(body, "Create simulation");
      expect(findRadio(body, "Double (f64)").getAttribute("aria-checked")).toBe("true");
      expect(findRadio(body, "Single (f32)").getAttribute("aria-disabled")).toBe("true");
      expect(body.textContent).toContain("Single precision (f32) is not available for FEM yet.");
      expect(createButton.disabled).toBe(false);

      await act(async () => findRadio(body, "FDM").click());
      expect(findRadio(body, "Single (f32)").getAttribute("aria-disabled")).not.toBe("true");
    } finally {
      await dispose();
    }
  });

  it("surfaces live runtime GPU unavailability when FDM Single (f32) is unavailable", async () => {
    const create = vi.fn(async () => createResponse(3));
    const capabilities: PlatformCapabilitiesResource = {
      profile_version: "2026-04-06",
      engines: [
        {
          backend: "fdm",
          device: "cpu",
          mode: "strict",
          precision: "double",
          public: true,
          runtime_family: "cpu-reference",
          runtime_version: "0.2.0",
          stability: "production",
          status: "available",
          status_reason: null,
          worker: "fdm-cpu",
        },
        {
          backend: "fdm",
          device: "gpu",
          mode: "strict",
          precision: "single",
          public: false,
          runtime_family: "fdm-cuda",
          runtime_version: "0.2.0",
          stability: "production",
          status: "unavailable",
          status_reason: "CUDA runtime driver not detected.",
          worker: "fdm-gpu",
        },
      ],
    };

    const { body, dispose } = await mountDialog({ capabilities, create });

    try {
      await act(async () => findRadio(body, "Single (f32)").click());

      expect(findButton(body, "Create simulation").disabled).toBe(true);
      expect(body.textContent).toContain("CUDA runtime driver not detected.");
      expect(findButton(body, "Switch to Double (f64)")).toBeTruthy();
    } finally {
      await dispose();
    }
  });

  it("keeps the storage fields open as a folder validation error clears", async () => {
    const { body, dispose } = await mountDialog({ create: vi.fn() });
    try {
      const storage = findElement(body, (item) => item.tagName === "DETAILS" &&
        item.getAttribute("class") === "fm-new-problem__storage", "Storage disclosure");
      const field = findElement(body, (item) => item.getAttribute("id") === "fm-new-problem-folder", "Project folder");
      storage.setAttribute("open", "");
      await act(async () => setInputValue(field, ""));
      expect(field.getAttribute("aria-invalid")).toBe("true");
      await act(async () => setInputValue(field, "r"));
      expect(field.getAttribute("aria-invalid")).toBe("false");
      expect(storage.hasAttribute("open")).toBe(true);
    } finally {
      await dispose();
    }
  });

  it("explains storage load failure clearly and unblocks creation when manual paths are entered", async () => {
    const refetch = vi.fn();
    testMockState.storageDefaults = {
      data: null as unknown as typeof DEFAULT_STORAGE_RESOURCE.data,
      status: "error",
      error: { message: "unable to open database file: /user-data/workspace.db" },
      refetch,
      revision: null,
    };
    const create = vi.fn(async () => createResponse(5));
    const { body, dispose } = await mountDialog({ create });

    try {
      const createButton = findButton(body, "Create simulation");
      expect(createButton.disabled).toBe(true);
      expect(body.textContent).toContain("Saved storage defaults could not be loaded.");
      expect(body.textContent).toContain("unable to open database file: /user-data/workspace.db");
      expect(body.textContent).toContain("Cannot create simulation yet");
      expect(body.textContent).toContain("Results directory is empty and saved storage defaults failed to load.");

      const outputInput = findElement(
        body,
        (element) => element.getAttribute("id") === "fm-new-problem-output",
        "Results directory input",
      );
      expect(outputInput.getAttribute("aria-invalid")).toBe("true");

      await act(async () => {
        setInputValue(outputInput, "/state/runs/projects");
      });

      expect(outputInput.getAttribute("aria-invalid")).toBe("false");
      expect(findButton(body, "Create simulation").disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          backend: "fdm",
          device: "cpu",
          precision: "double",
          output_storage: expect.objectContaining({
            data_format: "zarr",
            output_dir: expect.stringMatching(/^\/state\/runs\/projects\/.*\/results\.zarr$/),
            temp_dir: "/state/runs/projects/.fullmag-tmp",
          }),
        }),
      );
    } finally {
      await dispose();
    }
  });

  it("records Universe navigation at ACK when Configure now is selected", async () => {
    // The session connectors apply the request; the dialog itself may be
    // remounted while the workspace shell changes, so it never selects.
    const create = vi.fn(async () => createResponse(3));
    const { body, layout, selection, dispose } = await mountDialog({ create });
    cancelDomainSetupNavigation();

    try {
      await act(async () => findRadio(body, "Configure now").click());
      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(expect.objectContaining({ backend: "fdm" }));
      expect(pendingDomainSetupNavigation()).toBe("scratch-session");
      expect(pendingDomainSetupNavigationTarget()).toBe("universe");
      expect(layout.setPanelVisible).not.toHaveBeenCalled();
      expect(selection.set).not.toHaveBeenCalled();
    } finally {
      cancelDomainSetupNavigation();
      await dispose();
    }
  });

  it("records the model workspace navigation when setup is left for later", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });
    cancelDomainSetupNavigation();

    try {
      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalled();
      expect(pendingDomainSetupNavigation()).toBe("scratch-session");
      expect(pendingDomainSetupNavigationTarget()).toBe("model");
    } finally {
      await dispose();
    }
  });

  it("submits the default FDM CPU/double request and closes only after ACK", async () => {
    const request = deferred<CreateResponse>();
    const create = vi.fn(() => request.promise);
    const { body, invalidations, onOpenChange, dispose } = await mountDialog({ create });

    try {
      await act(async () => submitDialog(body));

      expect(create).toHaveBeenCalledWith({
        backend: "fdm",
        create_new_slot: true,
        device: "cpu",
        name: expect.stringMatching(/^Simulation /),
        output_storage: expect.objectContaining({
          output_dir: expect.stringMatching(/^C:\/simulations\/simulation_.*\/results\.zarr$/),
          temp_dir: "C:/simulations/.fullmag-tmp", data_format: "zarr", cleanup: "on_success", existing_output: "timestamp",
        }),
        precision: "double",
        replace_current: false,
      });
      expect(onOpenChange).not.toHaveBeenCalledWith(false);

      await act(async () => {
        request.resolve(createResponse(7));
        await request.promise;
      });

      expect(invalidations.invalidate.mock.calls).toEqual([
        [SESSIONS_PATH, "session:scratch-session"],
        [SESSION_STATUS_RESOURCE_KEY, "session:scratch-session"],
        [MODEL_SCENE_PATH, "session:scratch-session"],
        [MODEL_READINESS_PATH, "session:scratch-session"],
        [PLATFORM_OUTPUT_STORAGE_PATH, "saved:scratch-session"],
      ]);
      expect(invalidations.invalidatePrefix).toHaveBeenCalledWith(
        SESSION_CURRENT_PATH,
        "session:scratch-session",
      );
      expect(onOpenChange).toHaveBeenCalledWith(false);
    } finally {
      await dispose();
    }
  });

  it("submits FEM only with the fixed CPU/double execution", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });

    try {
      await act(async () => findRadio(body, "FEM").click());
      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith({
        backend: "fem",
        create_new_slot: true,
        device: "cpu",
        name: expect.stringMatching(/^Simulation /),
        output_storage: expect.objectContaining({
          output_dir: expect.stringMatching(/^C:\/simulations\/simulation_.*\/results\.zarr$/),
          temp_dir: "C:/simulations/.fullmag-tmp", data_format: "zarr", cleanup: "on_success", existing_output: "timestamp",
        }),
        precision: "double",
        replace_current: false,
      });
    } finally {
      await dispose();
    }
  });

  it("keeps the selected form open after a capability error", async () => {
    const create = vi.fn(async () => {
      throw new Error("FEM CPU is unavailable in this runtime");
    });
    const { body, onOpenChange, dispose } = await mountDialog({ create });

    try {
      await act(async () => findRadio(body, "FEM").click());
      await act(async () => submitDialog(body));
      await settle();

      expect(body.textContent).toContain("FEM CPU is unavailable in this runtime");
      expect(findRadio(body, "FEM").getAttribute("aria-checked")).toBe("true");
      expect(findButton(body, "Create simulation").disabled).toBe(false);
      expect(onOpenChange).not.toHaveBeenCalledWith(false);
    } finally {
      await dispose();
    }
  });

  it("creates a concurrent session slot by default when another session is active", async () => {
    testMockState.identity = {
      requestScopeEpoch: "api-1:4",
      sessionEpoch: "epoch-a",
      sessionId: "session-a",
    };
    const create = vi.fn(async () => createResponse(1, "session-b"));
    const { body, dispose } = await mountDialog({ create, hasActiveSession: true });

    try {
      const createButton = findButton(body, "Create simulation");
      expect(createButton.disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();
      expect(create).toHaveBeenCalledWith(expect.objectContaining({
        create_new_slot: true,
        replace_current: false,
      }));
      expect(create.mock.calls[0]?.[0]).not.toHaveProperty("replace_session_id");
      expect(create.mock.calls[0]?.[0]).not.toHaveProperty("replace_session_epoch");
      expect(consumePendingTabSessionReplacement("session-a", "session-b")).toBe(false);
    } finally {
      await dispose();
    }
  });

  it("requires explicit shared-checkbox confirmation and sends target session identity on targeted replacement", async () => {
    testMockState.identity = {
      requestScopeEpoch: "api-1:7",
      sessionEpoch: "epoch-active-7",
      sessionId: "session-active-b",
    };
    const create = vi.fn(async () => createResponse(9));
    const { body, dispose } = await mountDialog({ create, hasActiveSession: true });

    try {
      await act(async () => findRadio(body, "Replace current").click());

      const createButton = findButton(body, "Create simulation");
      const checkbox = findElements(
        body,
        (element) => element.tagName === "INPUT",
      ).at(-1)!;
      expect(checkbox).toBeTruthy();
      expect(createButton.disabled).toBe(true);
      expect(createButton.getAttribute("aria-describedby")).toBeTruthy();
      expect(body.textContent).toContain("Cannot create simulation yet");
      expect(body.textContent).toContain("Confirm replacing the active simulation to continue.");
      expect(body.textContent).toContain(
        "Use the “Replace the active simulation and its unsaved project changes” checkbox before creating a new simulation.",
      );
      const goToConfirmation = findButton(body, "Go to replacement confirmation");
      expect(goToConfirmation).toBeTruthy();
      await act(async () => goToConfirmation.click());
      expect(body.ownerDocument.activeElement?.getAttribute("id")).toBe(
        "fm-new-problem-replace",
      );

      Object.assign(checkbox!, { checked: true });
      await act(async () => {
        checkbox!.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(createButton.disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();
      expect(create).toHaveBeenCalledWith(expect.objectContaining({
        create_new_slot: false,
        replace_current: true,
        replace_session_id: "session-active-b",
        replace_session_epoch: 7,
      }));
      expect(consumePendingTabSessionReplacement("session-active-b", "scratch-session")).toBe(true);
      expect(consumePendingTabSessionReplacement("session-active-b", "scratch-session")).toBe(false);
    } finally {
      await dispose();
    }
  });

  it("invalidates a replacement by session identity when its state version resets", async () => {
    testMockState.identity = {
      requestScopeEpoch: "api-1:2",
      sessionEpoch: "epoch-prev",
      sessionId: "session-prev",
    };
    const create = vi.fn(async () => createResponse(0, "session-fem-replacement"));
    const { body, invalidations, dispose } = await mountDialog({
      create,
      hasActiveSession: true,
    });

    try {
      await act(async () => findRadio(body, "Replace current").click());

      const checkbox = findElements(
        body,
        (element) => element.tagName === "INPUT",
      ).at(-1)!;
      Object.assign(checkbox!, { checked: true });
      await act(async () => {
        checkbox!.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      await act(async () => submitDialog(body));
      await settle();

      expect(invalidations.invalidate).toHaveBeenCalledWith(
        SESSIONS_PATH,
        "session:session-fem-replacement",
      );
      expect(invalidations.invalidate).toHaveBeenCalledWith(
        SESSION_STATUS_RESOURCE_KEY,
        "session:session-fem-replacement",
      );
      expect(invalidations.invalidatePrefix).toHaveBeenCalledWith(
        SESSION_CURRENT_PATH,
        "session:session-fem-replacement",
      );
    } finally {
      await dispose();
    }
  });

  it("invalidates replace-current confirmation when the active session scope changes behind the open dialog", async () => {
    const scopeA1Identity = {
      requestScopeEpoch: "api-1:1",
      sessionEpoch: "epoch-a-1",
      sessionId: "session-active-a",
    };
    const scopeA2Identity = {
      requestScopeEpoch: "api-1:2",
      sessionEpoch: "epoch-a-2",
      sessionId: "session-active-a",
    };
    testMockState.identity = scopeA1Identity;
    const create = vi.fn(async () => createResponse(2, "session-new"));
    const { body, rerender, dispose } = await mountDialog({ create, hasActiveSession: true });

    try {
      await act(async () => findRadio(body, "Replace current").click());

      const createButton = findButton(body, "Create simulation");
      const getCheckbox = () =>
        findElements(body, (element) => element.tagName === "INPUT").at(-1)!;
      expect(createButton.disabled).toBe(true);

      // User confirms replacement of A@1.
      const checkboxBefore = getCheckbox();
      Object.assign(checkboxBefore, { checked: true });
      await act(async () => {
        checkboxBefore.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(createButton.disabled).toBe(false);

      // Active session advances from A@1 to A@2 while dialog stays open.
      testMockState.identity = scopeA2Identity;
      await rerender();
      await settle();

      // Prior consent MUST be invalidated: checkbox unchecked, submit disabled, and form submit blocked.
      expect((getCheckbox() as TestElement & { checked?: boolean }).checked).toBe(false);
      expect(createButton.disabled).toBe(true);

      await act(async () => submitDialog(body));
      await settle();
      expect(create).not.toHaveBeenCalled();

      // Re-confirming explicitly binds A@2 and submits exact A@2 scope/epoch.
      const checkboxAfter = getCheckbox();
      Object.assign(checkboxAfter, { checked: true });
      await act(async () => {
        checkboxAfter.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(createButton.disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();
      expect(create).toHaveBeenCalledTimes(1);
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          create_new_slot: false,
          replace_current: true,
          replace_session_id: "session-active-a",
          replace_session_epoch: 2,
          replace_session_scope: sessionRequestScopeKey(scopeA2Identity),
        }),
      );
    } finally {
      await dispose();
    }
  });

  it("preserves explicit Replace mode during transient null identity and permanently invalidates consent until re-checked", async () => {
    const scopeA1Identity = {
      requestScopeEpoch: "api-1:1",
      sessionEpoch: "epoch-a-1",
      sessionId: "session-active-a",
    };
    testMockState.identity = scopeA1Identity;
    const create = vi.fn(async () => createResponse(2, "session-new"));
    const { body, rerender, dispose } = await mountDialog({ create, hasActiveSession: true });

    try {
      await act(async () => findRadio(body, "Replace current").click());

      const createButton = findButton(body, "Create simulation");
      const getCheckbox = () =>
        findElement(
          body,
          (element) => element.getAttribute("id") === "fm-new-problem-replace",
          "replacement confirmation checkbox",
        );

      // 1. Confirm Replace for A@1.
      const checkbox1 = getCheckbox();
      Object.assign(checkbox1, { checked: true });
      await act(async () => {
        checkbox1.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(createButton.disabled).toBe(false);

      // 2. Transient identity loss (AND hasActiveSession dropping to false, matching AppMenuBar):
      //    MUST keep Replace mode, disable Create, and NEVER silently submit create_new_slot=true!
      testMockState.identity = null;
      await rerender({ hasActiveSession: false });
      await settle();

      expect(createButton.disabled).toBe(true);
      expect((getCheckbox() as TestElement & { checked?: boolean }).checked).toBe(false);
      await act(async () => submitDialog(body));
      await settle();
      expect(create).not.toHaveBeenCalled();

      // 3. Same A@1 identity returns: prior consent MUST STILL be permanently cleared until re-checked!
      testMockState.identity = scopeA1Identity;
      await rerender({ hasActiveSession: true });
      await settle();

      expect((getCheckbox() as TestElement & { checked?: boolean }).checked).toBe(false);
      expect(createButton.disabled).toBe(true);
      await act(async () => submitDialog(body));
      await settle();
      expect(create).not.toHaveBeenCalled();

      // 4. Explicitly re-checking consent for A@1 re-enables Create and submits Replace for A@1.
      const checkbox2 = getCheckbox();
      Object.assign(checkbox2, { checked: true });
      await act(async () => {
        checkbox2.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(createButton.disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();
      expect(create).toHaveBeenCalledTimes(1);
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          create_new_slot: false,
          replace_current: true,
          replace_session_id: "session-active-a",
          replace_session_epoch: 1,
          replace_session_scope: sessionRequestScopeKey(scopeA1Identity),
        }),
      );
    } finally {
      await dispose();
    }
  });

  it("renders name and replacement confirmation through shared primitives", async () => {
    const { body, dispose } = await mountDialog({
      create: async () => createResponse(1),
      hasActiveSession: true,
    });

    try {
      expect(findBySlot(body, "input")).toBeTruthy();
      expect(findBySlot(body, "checkbox")).toBeTruthy();
    } finally {
      await dispose();
    }
  });

  it("surfaces multi-GPU hardware banner and submits session_reserved GPU selection when reserved", async () => {
    const create = vi.fn(async () => createResponse(3, "session-gpu-reserved"));
    const gpus: PlatformGpuInventoryResource = {
      schema_version: "fullmag.platform_gpus.v1",
      status: "available",
      sample_time_unix_ms: 1_700_000_000_000,
      compiled_cuda_architectures: ["86-real"],
      devices: [
        {
          uuid: "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f",
          host_index: 0,
          cuda_ordinal: 0,
          name: "NVIDIA GeForce RTX 3080",
          pci_bus_id: "0000:09:00.0",
          compute_capability: "8.6",
          compute_capability_major: 8,
          compute_capability_minor: 6,
          memory_total_bytes: 10 * 1024 ** 3,
          memory_free_bytes: 9 * 1024 ** 3,
          memory_used_bytes: 1 * 1024 ** 3,
          utilization_gpu_percent: 2,
          utilization_memory_percent: 1,
          temperature_c: 42,
          arch_compatible: true,
          policy_allowed: true,
          eligibility: "available",
          eligibility_reason: "Eligible",
          score: 85,
        },
        {
          uuid: "GPU-29800bbf-865d-2464-c143-8caef386f74a",
          host_index: 1,
          cuda_ordinal: null,
          name: "NVIDIA GeForce RTX 2080 Ti",
          pci_bus_id: "0000:41:00.0",
          compute_capability: "7.5",
          compute_capability_major: 7,
          compute_capability_minor: 5,
          memory_total_bytes: 11 * 1024 ** 3,
          memory_free_bytes: 11 * 1024 ** 3,
          memory_used_bytes: 0,
          utilization_gpu_percent: 0,
          utilization_memory_percent: 0,
          temperature_c: 32,
          arch_compatible: false,
          arch_compatibility_reason: "sm_75 is incompatible with 86-real",
          policy_allowed: true,
          eligibility: "incompatible_architecture",
          eligibility_reason: "sm_75 is incompatible with 86-real",
          score: 0,
        },
      ],
      active_reservations: [],
      recommended_gpu_uuid: "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f",
      recommendation_reason: "Selected GPU 0 (RTX 3080)",
    };

    const { body, dispose, invalidations } = await mountDialog({ create, gpus });

    try {
      expect(body.textContent).toContain("2 NVIDIA GPUs detected (recommended: RTX 3080)");

      await act(async () => findButton(body, "Reserve GPU for session").click());

      expect(body.textContent).toContain("Preparation preview · GPU · Double precision");
      expect(body.textContent).toContain("RTX 3080");
      expect(body.textContent).toContain("sm_75 incompatible");

      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          backend: "fdm",
          device: "gpu",
          precision: "double",
          gpu_selection: expect.objectContaining({
            selector: "any_compatible",
            selection_policy: "auto",
            allocation_mode: "session_reserved",
          }),
        }),
      );
      expect(invalidations.invalidate).toHaveBeenCalledWith(
        PLATFORM_GPUS_PATH,
        "session:session-gpu-reserved",
      );
    } finally {
      await dispose();
    }
  });

  it("creates a concurrent session slot with explicit GPU selection without targeting active session replacement", async () => {
    testMockState.identity = {
      requestScopeEpoch: "api-1:4",
      sessionEpoch: "epoch-a",
      sessionId: "session-a",
    };
    const create = vi.fn(async () => createResponse(2, "session-concurrent-gpu"));
    const gpu0Uuid = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
    const gpu1Uuid = "GPU-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    const gpus: PlatformGpuInventoryResource = {
      schema_version: "fullmag.platform_gpus.v1",
      status: "available",
      sample_time_unix_ms: 1_700_000_000_000,
      compiled_cuda_architectures: ["86-real", "89-real"],
      devices: [
        {
          uuid: gpu0Uuid,
          host_index: 0,
          cuda_ordinal: 0,
          name: "NVIDIA GeForce RTX 3080",
          pci_bus_id: "0000:09:00.0",
          compute_capability: "8.6",
          compute_capability_major: 8,
          compute_capability_minor: 6,
          memory_total_bytes: 10 * 1024 ** 3,
          memory_free_bytes: 9 * 1024 ** 3,
          memory_used_bytes: 1 * 1024 ** 3,
          utilization_gpu_percent: 4,
          utilization_memory_percent: 2,
          temperature_c: 42,
          arch_compatible: true,
          policy_allowed: true,
          eligibility: "reserved_by_other",
          eligibility_reason: "Reserved by Session A",
          score: 0,
          reservation: {
            reservation_id: "res-a",
            gpu_uuid: gpu0Uuid,
            gpu_name: "NVIDIA GeForce RTX 3080",
            gpu_ordinal_hint: 0,
            owner_kind: "session",
            owner_id: "session-a",
            owner_label: "Session A",
            created_at_unix_ms: 1_700_000_000_000,
            heartbeat_at_unix_ms: 1_700_000_000_000,
            expires_at_unix_ms: 1_700_000_900_000,
          },
        },
        {
          uuid: gpu1Uuid,
          host_index: 1,
          cuda_ordinal: 1,
          name: "NVIDIA GeForce RTX 4090",
          pci_bus_id: "0000:41:00.0",
          compute_capability: "8.9",
          compute_capability_major: 8,
          compute_capability_minor: 9,
          memory_total_bytes: 24 * 1024 ** 3,
          memory_free_bytes: 23 * 1024 ** 3,
          memory_used_bytes: 1 * 1024 ** 3,
          utilization_gpu_percent: 1,
          utilization_memory_percent: 1,
          temperature_c: 35,
          arch_compatible: true,
          policy_allowed: true,
          eligibility: "available",
          eligibility_reason: "Eligible",
          score: 96,
        },
      ],
      active_reservations: [
        {
          reservation_id: "res-a",
          gpu_uuid: gpu0Uuid,
          gpu_name: "NVIDIA GeForce RTX 3080",
          gpu_ordinal_hint: 0,
          owner_kind: "session",
          owner_id: "session-a",
          owner_label: "Session A",
          created_at_unix_ms: 1_700_000_000_000,
          heartbeat_at_unix_ms: 1_700_000_000_000,
          expires_at_unix_ms: 1_700_000_900_000,
        },
      ],
      recommended_gpu_uuid: gpu1Uuid,
      recommendation_reason: "Selected GPU 1 (RTX 4090)",
    };

    const { body, dispose, invalidations } = await mountDialog({
      create,
      gpus,
      hasActiveSession: true,
    });

    try {
      await act(async () => findButton(body, "Reserve GPU for session").click());
      await act(async () => findRadio(body, "Specific GPU").click());

      expect(findButton(body, "Create simulation").disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          backend: "fdm",
          device: "gpu",
          precision: "double",
          create_new_slot: true,
          replace_current: false,
          gpu_selection: {
            selector: "required",
            device_uuids: [gpu1Uuid],
            selection_policy: "auto",
            allocation_mode: "session_reserved",
          },
        }),
      );
      expect(create.mock.calls[0]?.[0]).not.toHaveProperty("replace_session_id");
      expect(create.mock.calls[0]?.[0]).not.toHaveProperty("replace_session_epoch");
      expect(consumePendingTabSessionReplacement("session-a", "session-concurrent-gpu")).toBe(
        false,
      );
      expect(invalidations.invalidate).toHaveBeenCalledWith(
        PLATFORM_GPUS_PATH,
        "session:session-concurrent-gpu",
      );
    } finally {
      await dispose();
    }
  });

  it("submits targeted session replacement with GPU selection and allows self-replacing the session's reserved GPU", async () => {
    testMockState.identity = {
      requestScopeEpoch: "api-1:7",
      sessionEpoch: "epoch-active-7",
      sessionId: "session-active-b",
    };
    const create = vi.fn(async () => createResponse(4, "session-replaced-gpu"));
    const gpu0Uuid = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
    const gpus: PlatformGpuInventoryResource = {
      schema_version: "fullmag.platform_gpus.v1",
      status: "available",
      sample_time_unix_ms: 1_700_000_000_000,
      compiled_cuda_architectures: ["86-real"],
      devices: [
        {
          uuid: gpu0Uuid,
          host_index: 0,
          cuda_ordinal: 0,
          name: "NVIDIA GeForce RTX 3080",
          pci_bus_id: "0000:09:00.0",
          compute_capability: "8.6",
          compute_capability_major: 8,
          compute_capability_minor: 6,
          memory_total_bytes: 10 * 1024 ** 3,
          memory_free_bytes: 9 * 1024 ** 3,
          memory_used_bytes: 1 * 1024 ** 3,
          utilization_gpu_percent: 4,
          utilization_memory_percent: 2,
          temperature_c: 42,
          arch_compatible: true,
          policy_allowed: true,
          eligibility: "reserved_by_other",
          eligibility_reason: "Reserved by Session B",
          score: 0,
          reservation: {
            reservation_id: "res-b",
            gpu_uuid: gpu0Uuid,
            gpu_name: "NVIDIA GeForce RTX 3080",
            gpu_ordinal_hint: 0,
            owner_kind: "session",
            owner_id: "session-active-b",
            owner_label: "Session B",
            created_at_unix_ms: 1_700_000_000_000,
            heartbeat_at_unix_ms: 1_700_000_000_000,
            expires_at_unix_ms: 1_700_000_900_000,
          },
        },
      ],
      active_reservations: [
        {
          reservation_id: "res-b",
          gpu_uuid: gpu0Uuid,
          gpu_name: "NVIDIA GeForce RTX 3080",
          gpu_ordinal_hint: 0,
          owner_kind: "session",
          owner_id: "session-active-b",
          owner_label: "Session B",
          created_at_unix_ms: 1_700_000_000_000,
          heartbeat_at_unix_ms: 1_700_000_000_000,
          expires_at_unix_ms: 1_700_000_900_000,
        },
      ],
      recommended_gpu_uuid: null,
      recommendation_reason: "All compatible GPUs are currently reserved.",
    };

    const { body, dispose, invalidations } = await mountDialog({
      create,
      gpus,
      hasActiveSession: true,
    });

    try {
      // In concurrent mode, the sole GPU is held by session-active-b so creation is blocked.
      await act(async () => findButton(body, "Reserve GPU for session").click());
      expect(findButton(body, "Create simulation").disabled).toBe(true);

      // Switching to targeted replacement hands off session-active-b's GPU reservation.
      await act(async () => findRadio(body, "Replace current").click());
      await act(async () => findRadio(body, "Specific GPU").click());

      const replaceCheckbox = findElement(
        body,
        (element) => element.getAttribute("id") === "fm-new-problem-replace",
        "replacement confirmation checkbox",
      );
      expect(findButton(body, "Create simulation").disabled).toBe(true);

      Object.assign(replaceCheckbox, { checked: true });
      await act(async () => {
        replaceCheckbox.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(findButton(body, "Create simulation").disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          backend: "fdm",
          device: "gpu",
          precision: "double",
          create_new_slot: false,
          replace_current: true,
          replace_session_id: "session-active-b",
          replace_session_epoch: 7,
          replace_session_scope:
            "session=session-active-b&epoch=epoch-active-7&request_scope_epoch=api-1%3A7",
          gpu_selection: {
            selector: "required",
            device_uuids: [gpu0Uuid],
            selection_policy: "auto",
            allocation_mode: "session_reserved",
          },
        }),
      );
      expect(
        consumePendingTabSessionReplacement("session-active-b", "session-replaced-gpu"),
      ).toBe(true);
      expect(invalidations.invalidate).toHaveBeenCalledWith(
        PLATFORM_GPUS_PATH,
        "session:session-replaced-gpu",
      );
    } finally {
      await dispose();
    }
  });

  it("sends full replace_session_scope over a remote ControlRoomApi (expectedApiInstance: null) during targeted replace", async () => {
    const instUuid = "11111111-1111-4111-8111-111111111111";
    testMockState.identity = {
      requestScopeEpoch: `${instUuid}:1`,
      sessionEpoch: "epoch-remote-1",
      sessionId: "session-remote-a",
    };

    const postedBodies: Array<Record<string, unknown>> = [];
    const { ControlRoomApi } = await import("../api/ControlRoomApi");
    const remoteApi = new ControlRoomApi({
      allowLocalAuthoringPin: false,
      allowLocalBridgeCapability: false,
      baseUrl: "https://remote-hpc.example/backend",
      expectedApiInstance: null,
      sessionId: "session-remote-a",
      fetchImpl: async (url, init) => {
        const parsed = new URL(String(url));
        if (parsed.pathname.endsWith("/v2/sessions") && init?.method === "POST") {
          postedBodies.push(
            (await new Response(init.body ?? null).json()) as Record<string, unknown>,
          );
          return new Response(
            JSON.stringify({
              ...createResponse(2, "session-remote-new"),
              replaced_session_scope: `session=session-remote-a&epoch=epoch-remote-1&request_scope_epoch=${encodeURIComponent(`${instUuid}:1`)}`,
            }),
            {
              status: 201,
              headers: {
                "content-type": "application/json",
                "x-api-contract-version": "1.0.0",
                "x-fullmag-api-instance": instUuid,
              },
            },
          );
        }
        return new Response(JSON.stringify({}), {
          status: 200,
          headers: {
            "content-type": "application/json",
            "x-api-contract-version": "1.0.0",
            "x-fullmag-api-instance": instUuid,
          },
        });
      },
    });

    const { body, dispose } = await mountDialog({
      create: (input) => remoteApi.sessions.create(input as never) as Promise<CreateResponse>,
      hasActiveSession: true,
    });
    try {
      await act(async () => findRadio(body, "Replace current").click());
      const replaceCheckbox = findElement(
        body,
        (element) => element.getAttribute("id") === "fm-new-problem-replace",
        "replacement confirmation checkbox",
      );
      Object.assign(replaceCheckbox, { checked: true });
      await act(async () => {
        replaceCheckbox.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      await act(async () => submitDialog(body));
      await settle();

      expect(postedBodies).toHaveLength(1);
      expect(postedBodies[0]).toMatchObject({
        replace_current: true,
        replace_session_id: "session-remote-a",
        replace_session_epoch: 1,
        replace_session_scope: `session=session-remote-a&epoch=epoch-remote-1&request_scope_epoch=${encodeURIComponent(`${instUuid}:1`)}`,
      });
    } finally {
      await dispose();
    }
  });

  it("allows creating a concurrent session without replacement confirmation even when the active session project is unsaved", async () => {
    testMockState.identity = {
      requestScopeEpoch: "api-1:4",
      sessionEpoch: "epoch-a",
      sessionId: "session-a",
    };
    const create = vi.fn(async () => createResponse(2, "session-concurrent-b"));
    const { body, dispose } = await mountDialog({
      create,
      dirtyProject: true,
      hasActiveSession: true,
    });

    try {
      expect(
        findElements(body, (element) => element.getAttribute("id") === "fm-new-problem-replace").length,
      ).toBe(0);
      expect(findButton(body, "Create simulation").disabled).toBe(false);

      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          create_new_slot: true,
          replace_current: false,
        }),
      );
    } finally {
      await dispose();
    }
  });

  it("closes an open local Home overlay once a new simulation creation is accepted", async () => {
    const create = vi.fn(async () => createResponse(2, "session-from-home"));
    homeView.open("home");
    const { body, dispose } = await mountDialog({ create });

    try {
      expect(homeView.isOpen()).toBe(true);
      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledTimes(1);
      expect(homeView.isOpen()).toBe(false);
    } finally {
      await dispose();
    }
  });

  it("keeps Home open when simulation creation fails before acknowledgement", async () => {
    const create = vi.fn(async () => {
      throw new Error("backend busy");
    });
    homeView.open("home");
    const { body, dispose } = await mountDialog({ create });

    try {
      expect(homeView.isOpen()).toBe(true);
      await act(async () => submitDialog(body));
      await settle();

      expect(create).toHaveBeenCalledTimes(1);
      expect(homeView.isOpen()).toBe(true);
      expect(body.textContent).toContain("backend busy");
    } finally {
      await dispose();
    }
  });
});

interface CreateResponse {
  revisions: { scene_revision: number; state_version: number };
  scene_document: {
    objects: never[];
    revision: number;
    scene: null;
    schema_version: "0.3";
    version: null;
  };
  session_id: string;
  status: {
    effective_execution: { backend: "fdm"; device: "cpu"; precision: "double" };
    fallback: null;
    requested_execution: { backend: "fdm"; device: "cpu"; precision: "double" };
  };
}

function createResponse(
  revision: number,
  sessionId = "scratch-session",
): CreateResponse {
  const execution = { backend: "fdm", device: "cpu", precision: "double" } as const;
  return {
    revisions: { scene_revision: revision, state_version: revision },
    scene_document: {
      objects: [],
      revision,
      scene: null,
      schema_version: "0.3",
      version: null,
    },
    session_id: sessionId,
    status: {
      effective_execution: execution,
      fallback: null,
      requested_execution: execution,
    },
  };
}

async function mountDialog({
  capabilities,
  create,
  dirtyProject = false,
  gpus,
  hasActiveSession = false,
}: {
  capabilities?: PlatformCapabilitiesResource;
  create: (input: unknown) => Promise<CreateResponse>;
  dirtyProject?: boolean;
  gpus?: PlatformGpuInventoryResource;
  hasActiveSession?: boolean;
}) {
  const dom = installSimulationPreparationTestDom();
  const container = dom.document.createElement("div");
  dom.document.body.appendChild(container);
  Object.assign(dom.document, {
    getElementById: (id: string) =>
      findElements(dom.document.body, (element) => element.getAttribute("id") === id)[0] ?? null,
  });
  const { createRoot } = await import("react-dom/client");
  const root = createRoot(container as unknown as Element);
  const bus = new EventBus<KernelEventMap>();
  const invalidations = {
    invalidate: vi.fn(),
    invalidatePrefix: vi.fn(),
  };
  const layout = { setPanelVisible: vi.fn() };
  const selection = { set: vi.fn() };
  const platformApi: Record<string, unknown> = {
    saveOutputStorageDefaults: vi.fn(async () => ({})),
  };
  if (capabilities) {
    platformApi.capabilities = vi.fn(async () => capabilities);
  }
  if (gpus) {
    platformApi.gpus = vi.fn(async () => gpus);
  }
  const dirtySnapshot = {
    error: null,
    resource: { dirty: true, name: "Unsaved Tab 1", project_id: "proj-1" },
    state: "ready" as const,
  };
  const projectDocument = dirtyProject
    ? {
        bindAuthoringSession: vi.fn(),
        create: vi.fn(async (name: string) => ({ project_id: `proj:${name}` })),
        getSnapshot: () => dirtySnapshot,
        subscribe: () => () => {},
        synchronizeAuthoring: vi.fn(async () => {}),
      }
    : undefined;
  const kernel = {
    api: { sessions: { create }, platform: platformApi },
    bus,
    layout,
    // Creation goes through the pending-form guard, which needs the real registry.
    pendingForms: new PendingFormRegistry(),
    ...(projectDocument ? { projectDocument } : {}),
    resources: invalidations,
    selection,
  } as unknown as KernelApi;
  const onOpenChange = vi.fn();
  let currentHasActiveSession = hasActiveSession;
  const renderDialog = () => (
    <KernelContext.Provider value={kernel}>
      <NewProblemDialog
        hasActiveSession={currentHasActiveSession}
        open
        onOpenChange={onOpenChange}
      />
    </KernelContext.Provider>
  );
  await act(async () => {
    root.render(renderDialog());
  });
  await settle();
  return {
    body: dom.document.body,
    invalidations,
    layout,
    onOpenChange,
    selection,
    rerender: async (overrides?: { readonly hasActiveSession?: boolean }) => {
      if (overrides?.hasActiveSession !== undefined) {
        currentHasActiveSession = overrides.hasActiveSession;
      }
      await act(async () => root.render(renderDialog()));
    },
    dispose: async () => {
      await act(async () => root.unmount());
      dom.restore();
    },
  };
}

function findButton(body: TestElement, name: string): TestElement {
  return findElement(
    body,
    (element) => element.tagName === "BUTTON" && element.textContent.trim() === name,
    `${name} button`,
  );
}

function findRadio(body: TestElement, name: string): TestElement {
  return findElement(
    body,
    (element) => element.getAttribute("role") === "radio" && element.textContent.trim() === name,
    `${name} radio`,
  );
}

function findBySlot(body: TestElement, slot: string): TestElement | null {
  return findElements(body, (element) => element.getAttribute("data-slot") === slot)[0] ?? null;
}

function setInputValue(input: TestElement, value: string): void {
  const typedInput = input as TestElement & { type?: string };
  typedInput.type ??= input.getAttribute("type") ?? "text";
  const setter = Object.getOwnPropertyDescriptor(TestElement.prototype, "value")?.set;
  if (!setter) throw new Error("Missing test input value setter");
  setter.call(input, value);
  input.dispatchEvent(new TestEvent("input", { bubbles: true }));
  input.dispatchEvent(new TestEvent("change", { bubbles: true }));
}

async function settle(): Promise<void> {
  for (let index = 0; index < 6; index += 1) {
    await act(async () => { await Promise.resolve(); });
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((accept) => { resolve = accept; });
  return { promise, resolve };
}

function submitDialog(body: TestElement): void {
  const form = findElement(body, (element) => element.tagName === "FORM", "simulation form");
  form.dispatchEvent(new TestEvent("submit", { bubbles: true }));
}
