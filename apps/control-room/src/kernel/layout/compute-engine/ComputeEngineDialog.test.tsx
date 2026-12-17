// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createDefaultRemoteEnginePolicy,
  FALLBACK_STAGE_CATALOG,
} from "./computeEngineModel";
import { ComputeEngineDialog } from "./ComputeEngineDialog";

let measurementId = "two";
const mockRemoteEngine = vi.fn();
const mockQueue = vi.fn().mockResolvedValue({ operation: "catalog", projects: [] });
const mockKernel = {
  api: {
    microLab: {
      queue: mockQueue,
    },
  },
};

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => mockKernel,
}));

vi.mock("@/kernel/persistence/ProjectDocumentStatus", () => ({
  useProjectDocumentSnapshot: () => ({ state: "idle" }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => ({ data: { study: { study_pipeline: { nodes: [
    { id: "one", stage_kind: "relax", label: "Initial state" },
    { id: measurementId, stage_kind: "run", label: "Measurement" },
    { id: "hidden", enabled: false, stage_kind: "eigenmodes", label: "Disabled stage" },
  ] } } } }),
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionResourceIdentity: () => ({ sessionId: "session-1" }),
}));

vi.mock("@/kernel/resources/useRemoteEngine", () => ({
  useRemoteEngine: () => mockRemoteEngine(),
}));

describe("ComputeEngineDialog", () => {
  let root: Root | null = null;
  let container: HTMLDivElement | null = null;

  afterEach(async () => {
    measurementId = "two";
    if (root) {
      await act(async () => {
        root?.unmount();
      });
      root = null;
    }
    container?.remove();
    container = null;
    document.body.innerHTML = "";
  });

  const close = vi.fn();
  async function mountDialog() {
    close.mockClear();
    mockQueue.mockClear();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<ComputeEngineDialog open={true} onOpenChange={close} />);
    });
  }

  function setup() {
    const policy = createDefaultRemoteEnginePolicy(FALLBACK_STAGE_CATALOG);
    const updatePolicy = vi.fn().mockResolvedValue({});
    const createReservation = vi.fn().mockResolvedValue({ task_id: 1 });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["proxima", "standard", "proxima-cpu"],
      partitions: ["proxima", "standard", "proxima-cpu"], projects: [{ id: 8, name: "Ångström" }] });
    mockRemoteEngine.mockReturnValue({
      microLabEnabled: true, sessionHandle: "session-handle", signedIn: true,
      reservations: [], runs: [], updatePolicy, policy, createReservation,
      state: { policy, auth_preflight: { signed_in: true } },
    });
    return { policy, updatePolicy, createReservation };
  }

  const radio = (value: string) => document.querySelector<HTMLInputElement>('input[value="' + value + '"]')!;
  const button = (text: string) => [...document.querySelectorAll("button")].find(b => b.textContent === text)!;

  it("renders no PCSS configuration or requests when MicroLab is disabled", async () => {
    setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), microLabEnabled: false, signedIn: false });
    await mountDialog();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(mockQueue).not.toHaveBeenCalled();
  });

  it("shows actual study stages on demand and never chooses the first project", async () => {
    const { updatePolicy, createReservation } = setup();
    await mountDialog();
    expect(radio("local").checked).toBe(true);
    expect(mockQueue).not.toHaveBeenCalled();
    expect(document.body.textContent).not.toContain("Allocation");
    await act(async () => radio("hybrid").click());
    expect(document.body.textContent).toContain("Initial state");
    expect(document.body.textContent).toContain("Measurement");
    expect(document.body.textContent).not.toContain("Disabled stage");
    expect(document.body.textContent).toContain("Search projects");
    expect(button("Apply").disabled).toBe(true);
    expect(mockQueue).toHaveBeenCalledTimes(1);
    expect(createReservation).not.toHaveBeenCalled();
    expect(updatePolicy).not.toHaveBeenCalled();
    await act(async () => button("Cancel").click());
    expect(document.body.textContent).toContain("Discard unsaved settings?");
    expect(close).not.toHaveBeenCalled();
    await act(async () => button("Keep editing").click());
    expect(radio("hybrid").checked).toBe(true);
    await act(async () => button("Cancel").click());
    await act(async () => button("Discard changes").click());
    expect(close).toHaveBeenCalledWith(false);
  });

  it("blocks an older MicroLab before a reservation but keeps Local usable", async () => {
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true,
      partitions: ["proxima", "standard"], projects: [{ id: 8, name: "Ångström" }] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.body.textContent).toContain("MicroLab needs an update");
    expect(button("Apply").disabled).toBe(true);
    expect(createReservation).not.toHaveBeenCalled();
    await act(async () => radio("local").click());
    expect(button("Apply").disabled).toBe(false);
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledOnce();
  });

  it("keeps local work available when no image is verified for temporary jobs", async () => {
    setup();
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: [], partitions: ["standard"], projects: [{ id: 8, name: "Ångström" }] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.body.textContent).toContain("No PCSS image has passed Compute Engine verification");
    expect(button("Apply").disabled).toBe(true);
    await act(async () => radio("local").click());
    expect(button("Apply").disabled).toBe(false);
  });

  it("blocks a saved GPU profile when only the CPU image passed the engine test", async () => {
    const { policy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8, partition: "proxima" },
    } });
    mockQueue.mockResolvedValue({ operation: "catalog", enabled: true, temporary_engine_protocol: 1,
      temporary_engine_partitions: ["standard"],
      partitions: ["proxima", "standard"], projects: [{ id: 8, name: "Ångström" }] });
    await mountDialog();
    await act(async () => radio("pcss").click());
    expect(document.querySelector<HTMLOptionElement>('option[value="proxima"]')?.disabled).toBe(true);
    expect(button("Apply").disabled).toBe(true);
    expect(document.body.textContent).toContain("Select an available PCSS partition.");
  });

  it("blocks an open routing draft when the same session changes stages", async () => {
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("hybrid").click());
    expect(button("Apply").disabled).toBe(false);
    measurementId = "replacement";
    await act(async () => {
      root?.render(<ComputeEngineDialog open={true} onOpenChange={close} />);
    });
    expect(document.body.textContent).toContain("The study, account or settings changed");
    expect(button("Apply").disabled).toBe(true);
    expect(updatePolicy).not.toHaveBeenCalled();
    expect(createReservation).not.toHaveBeenCalled();
  });

  it("preserves a valid saved project and applies CPU settings without allocating", async () => {
    const { policy, updatePolicy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("hybrid").click());
    const select = document.querySelector<HTMLSelectElement>("select")!;
    await act(async () => {
      select.value = "standard";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      stage_override_session_id: "session-1",
      stage_overrides: { one: "local", two: "pcss_per_compute" },
      pcss_defaults: expect.objectContaining({ project_id: 8, partition: "standard", requested_device: "cpu" }),
    }));
    expect(createReservation).not.toHaveBeenCalled();
    expect(close).toHaveBeenCalledWith(false);
  });

  it("requires an explicit reservation action and submits a UUID only once", async () => {
    const { policy, createReservation } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>('.fm-ce__toggle input')[1].click());
    expect(createReservation).not.toHaveBeenCalled();
    await act(async () => {
      const reserve = button("Apply & reserve");
      reserve.click();
      reserve.click();
    });
    expect(createReservation).toHaveBeenCalledTimes(1);
    expect(createReservation).toHaveBeenCalledWith(expect.objectContaining({
      request_id: expect.stringMatching(/^[a-f0-9-]{36}$/),
      project_id: 8, workspace_project_id: "session-1", requested_device: "gpu",
    }));
  });

  it("lets a user retry an unconfirmed release without creating a replacement", async () => {
    const { policy, createReservation } = setup();
    const controlReservation = vi.fn().mockResolvedValue({ status: "released" });
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), controlReservation, receivedAt: 1000,
      policy: { ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 } },
      reservations: [{
        ...policy.pcss_defaults, project_id: 8, reservation_id: "r1", status: "releasing",
        attached_workspace_project_id: "session-1", task_id: 99, created_at_ms: 500,
        last_error: "Release unconfirmed",
      }],
    });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>('.fm-ce__toggle input')[1].click());
    expect(document.body.textContent).not.toContain("Apply & reserve");
    expect(button("Retry release").disabled).toBe(false);
    await act(async () => button("Retry release").click());
    await act(async () => button("Confirm release").click());
    expect(controlReservation).toHaveBeenCalledWith("r1", { action: "release" });
    expect(createReservation).not.toHaveBeenCalled();
  });

  it("does not interpret a blank idle time as disabling automatic release", async () => {
    const { policy, updatePolicy } = setup();
    mockRemoteEngine.mockReturnValue({ ...mockRemoteEngine(), policy: {
      ...policy, pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    } });
    await mountDialog();
    await act(async () => radio("pcss").click());
    await act(async () => document.querySelectorAll<HTMLInputElement>('.fm-ce__toggle input')[1].click());
    const idle = document.querySelector<HTMLInputElement>('.fm-ce__advanced input[type=number]')!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      set.call(idle, "");
      idle.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(button("Apply & reserve").disabled).toBe(true);
    await act(async () => radio("local").click());
    await act(async () => button("Apply").click());
    expect(updatePolicy).toHaveBeenCalledWith(expect.objectContaining({
      pcss_defaults: { ...policy.pcss_defaults, project_id: 8 },
    }));
  });
});
