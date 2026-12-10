// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import { analysisContextStore } from "@/kernel/analysis";
import { loadNativeEigenModesForSource, type EigenModeEntry } from "./eigensolveModel";
import { eigensolveModuleStore } from "./eigensolveStore";
import { useEigensolveSessionSync } from "./useEigensolveSessionSync";

vi.mock("./eigensolveModel", async (importOriginal) => ({
  ...await importOriginal<typeof import("./eigensolveModel")>(),
  loadNativeEigenModesForSource: vi.fn(),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function SessionSync() {
  useEigensolveSessionSync();
  return null;
}

it("restarts the same request after effect cleanup and ignores the aborted result", async () => {
  const loadModes = vi.mocked(loadNativeEigenModesForSource);
  const requests: Array<{
    readonly signal: AbortSignal | undefined;
    readonly resolve: (value: Awaited<ReturnType<typeof loadModes>>) => void;
  }> = [];
  loadModes.mockImplementation((_source, _deps, signal) =>
    new Promise((resolve) => requests.push({ signal, resolve })),
  );
  analysisContextStore.setActiveSource({
    kind: "saved-run",
    id: "saved-run:run-1",
    runId: "run-1",
    label: "Eigensolve #1",
    discretization: "fem",
    status: "completed",
  });
  const root = createRoot(document.createElement("div"));
  const mode: EigenModeEntry = {
    id: "published-mode",
    modeIndex: 0,
    label: "Mode 1",
    frequencyGHz: 2,
    discretization: "fem",
    hasSpatialVector: false,
    eta: Number.NaN,
    veffRatio: Number.NaN,
    ipr: Number.NaN,
    ellipticityFactor: Number.NaN,
    alphaEff: Number.NaN,
    linewidthFwhmGHz: Number.NaN,
    qualityFactor: Number.NaN,
    lifetimeNs: Number.NaN,
    decayLengthUm: null,
  };
  try {
    await act(async () => root.render(<StrictMode><SessionSync /></StrictMode>));
    expect(requests).toHaveLength(2);
    expect(requests[0]?.signal?.aborted).toBe(true);
    expect(requests[1]?.signal?.aborted).toBe(false);

    await act(async () => requests[1]?.resolve({ datasetId: "spectrum", modes: [mode] }));
    await act(async () => requests[0]?.resolve({ datasetId: null, modes: [] }));

    expect(eigensolveModuleStore.get().nativeModes).toMatchObject({ status: "ready", modes: [mode] });
    expect(analysisContextStore.get().activeResultFieldRef?.modeId).toBe(mode.id);
  } finally {
    act(() => root.unmount());
    eigensolveModuleStore.reset();
    analysisContextStore.reset();
    loadModes.mockReset();
  }
});
