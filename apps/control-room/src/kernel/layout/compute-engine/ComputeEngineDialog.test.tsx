// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createDefaultRemoteEnginePolicy,
  FALLBACK_STAGE_CATALOG,
} from "./computeEngineModel";
import { ComputeEngineDialog } from "./ComputeEngineDialog";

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
  useSceneResource: () => ({ data: null }),
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionResourceIdentity: () => null,
}));

vi.mock("@/kernel/resources/useRemoteEngine", () => ({
  useRemoteEngine: () => mockRemoteEngine(),
}));

describe("ComputeEngineDialog", () => {
  let root: Root | null = null;
  let container: HTMLDivElement | null = null;

  afterEach(async () => {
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

  async function mountDialog() {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<ComputeEngineDialog open={true} onOpenChange={vi.fn()} />);
    });
  }

  it("hides all remote PCSS controls when MicroLab opt-in is disabled", async () => {
    mockRemoteEngine.mockReturnValue({
      microLabEnabled: false,
      signedIn: false,
      username: null,
      hostTokenSaved: false,
      sessionHandle: null,
      catalog: FALLBACK_STAGE_CATALOG,
      state: null,
      policy: createDefaultRemoteEnginePolicy(),
      reservations: [],
      runs: [],
      cacheStats: { entries: 0, total_bytes: 0, hit_count: 0, saved_bytes: 0 },
      canonicalPythonSnippet: "",
      plan: null,
      activeRunDetail: null,
      loading: false,
      busyAction: null,
      error: null,
      refresh: vi.fn(),
      updatePolicy: vi.fn(),
      createReservation: vi.fn(),
      controlReservation: vi.fn(),
      planDag: vi.fn(),
      launchRun: vi.fn(),
      controlRun: vi.fn(),
    });

    await mountDialog();
    const text = document.body.textContent ?? "";
    expect(text).toContain("Local Execution Lane");
    expect(text).toContain("All 19 compute stage types execute locally");
    expect(text).not.toContain("2. Resources (30m–7d)");
    expect(text).not.toContain("Reserve Warm Engine");
  });

  it("renders all 19 canonical compute stage types, 3 tabs, and Resources 30m-7d tab when signed in", async () => {
    mockRemoteEngine.mockReturnValue({
      microLabEnabled: true,
      signedIn: true,
      username: "mzelent",
      hostTokenSaved: true,
      sessionHandle: "11111111-1111-4111-8111-111111111111",
      catalog: FALLBACK_STAGE_CATALOG,
      state: null,
      policy: createDefaultRemoteEnginePolicy(),
      reservations: [],
      runs: [],
      cacheStats: { entries: 0, total_bytes: 0, hit_count: 0, saved_bytes: 0 },
      canonicalPythonSnippet: "import fullmag as fm",
      plan: null,
      activeRunDetail: null,
      loading: false,
      busyAction: null,
      error: null,
      refresh: vi.fn(),
      updatePolicy: vi.fn(),
      createReservation: vi.fn(),
      controlReservation: vi.fn(),
      planDag: vi.fn(),
      launchRun: vi.fn(),
      controlRun: vi.fn(),
    });

    await mountDialog();
    const text = document.body.textContent ?? "";
    expect(text).toContain("1. All Stages (19)");
    expect(text).toContain("2. Resources (30m–7d)");
    expect(text).toContain("3. Files, .zarr");
    expect(text).toContain("floquet_stability");
    expect(text).toContain("antenna_field_solve");
    expect(text).toContain("nonlinear_auto_oscillator");
    expect(text).toContain("parameter_sweep");
    expect(text).toContain("pipeline input / I/O nodes");

    // Switch to Tab 2 (Resources 30m-7d) and verify Reserved Engine controls render
    const tab2 = Array.from(document.body.querySelectorAll('[role="tab"]')).find((el) =>
      el.textContent?.includes("Resources"),
    ) as HTMLButtonElement | undefined;
    expect(tab2).toBeDefined();
    await act(async () => {
      tab2?.click();
    });
    const tab2Text = document.body.textContent ?? "";
    expect(tab2Text).toContain("PCSS Reserved Engine (Warm Daemon");
    expect(tab2Text).toContain("Reserve Warm Engine");
    expect(tab2Text).toContain("PCSS Per-Compute Queue");
  });
});
