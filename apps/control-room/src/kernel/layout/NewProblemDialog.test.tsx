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
import { NewProblemDialog } from "./NewProblemDialog";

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
  testMockState.identity = null;
  testMockState.sessions = null;
  testMockState.storageDefaults = null;
});

describe("NewProblemDialog", () => {
  it("explains FEM domain setup and per-run device selection", async () => {
    const create = vi.fn(async () => createResponse(3));
    const { body, dispose } = await mountDialog({ create });

    try {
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

  it("requires explicit shared-checkbox confirmation before replacement and explains why", async () => {
    const create = vi.fn(async () => createResponse(9));
    const { body, dispose } = await mountDialog({ create, hasActiveSession: true });

    try {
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
        replace_current: true,
      }));
    } finally {
      await dispose();
    }
  });

  it("invalidates a replacement by session identity when its state version resets", async () => {
    const create = vi.fn(async () => createResponse(0, "session-fem-replacement"));
    const { body, invalidations, dispose } = await mountDialog({
      create,
      hasActiveSession: true,
    });

    try {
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
  gpus,
  hasActiveSession = false,
}: {
  capabilities?: PlatformCapabilitiesResource;
  create: (input: unknown) => Promise<CreateResponse>;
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
  const kernel = {
    api: { sessions: { create }, platform: platformApi },
    bus,
    layout,
    // Creation goes through the pending-form guard, which needs the real registry.
    pendingForms: new PendingFormRegistry(),
    resources: invalidations,
    selection,
  } as unknown as KernelApi;
  const onOpenChange = vi.fn();
  const renderDialog = () => (
    <KernelContext.Provider value={kernel}>
      <NewProblemDialog
        hasActiveSession={hasActiveSession}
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
    rerender: async () => {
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
