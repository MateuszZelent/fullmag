import {
  mountWave5TestDom,
  type MountedWave5TestDom,
} from "../../panels/mesh-details/wave5TestDomSetup.test-support";

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { findElements } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { AirboxExtentControl } from "./AirboxExtentControl";
import {
  buildUniverseConfigFromRootDraft,
  readStudyBoundarySlice,
  type AirboxRootDraft,
} from "./universeShared";

const { estimateAirbox } = vi.hoisted(() => ({ estimateAirbox: vi.fn() }));
vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({ api: { meshing: { estimateAirbox } } }),
}));
vi.mock("../../panels/mesh-details/AutomaticMeshPreparationControl", () => ({
  AutomaticMeshPreparationControl: () => null,
}));

const baseline: AirboxRootDraft = {
  ...readStudyBoundarySlice({}, "fem"),
  extentMode: "auto",
  hasPadding: true,
  paddingM: [1e-9, 2e-9, 3e-9],
  manualSizeM: [0, 0, 0],
  hasManualCenter: false,
  manualCenterM: [0, 0, 0],
  airboxVisible: true,
  boundsVisible: true,
  wireframeVisible: true,
};
const response = {
  scene_revision: 7,
  bounds_min_m: [-8e-9, -4e-9, 0],
  bounds_max_m: [8e-9, 4e-9, 4e-9],
  converged: true,
  maximum_ratio: 0.78,
};

describe("FEM airbox estimate", () => {
  let dom: MountedWave5TestDom;
  const patchDraft = vi.fn();
  function button(label: string) {
    return findElements(dom.container, (el) => el.tagName === "BUTTON" && el.textContent?.trim() === label)[0] ?? null;
  }
  async function render(scope = "first", automatic = false, draft = baseline) {
    await act(async () => {
      dom.root.render(
        <AirboxExtentControl
          automatic={automatic}
          context={{ baseline, draft, patchDraft }}
          scene={{ scene_revision: 7 }}
          sessionScopeKey={scope}
        />,
      );
    });
  }
  beforeEach(() => {
    dom = mountWave5TestDom();
    estimateAirbox.mockReset().mockResolvedValue(response);
    patchDraft.mockClear();
  });
  afterEach(() => dom.unmount());

  it("previews a box and copies only its dimensions into the editable draft on request", async () => {
    await render();
    const status = dom.container.querySelector('[role="status"]');
    expect(status?.textContent).toBe("");
    expect(estimateAirbox).not.toHaveBeenCalled();
    await act(async () => { button("Estimate airbox size")!.click(); });
    expect(dom.container.querySelector('[role="status"]')).toBe(status);
    expect(status?.textContent).toContain("16 nm × 8 nm × 4 nm");
    expect(estimateAirbox).toHaveBeenCalledWith(
      { expected_scene_revision: 7 }, { sessionScopeKey: "first", signal: expect.anything() },
    );
    expect(dom.container.textContent).toContain("16 nm × 8 nm × 4 nm");
    expect(patchDraft).not.toHaveBeenCalled();
    await act(async () => { button("Use dimensions")!.click(); });
    const patch = patchDraft.mock.calls[0][0];
    expect(patch).toEqual({
      extentMode: "manual", manualSizeM: [16e-9, 8e-9, 4e-9],
      hasManualCenter: true, manualCenterM: [0, 0, 2e-9],
    });
    const draft = { ...baseline, ...patch, manualSizeM: [18e-9, 8e-9, 4e-9] };
    const mesh = { airbox_growth_rate: 1.24, airbox_hmax: 5e-9, airbox_curvature_factor: 0.2 };
    expect(buildUniverseConfigFromRootDraft(draft, mesh, "fem")).toEqual({
      ...mesh, mode: "manual", padding: baseline.paddingM, size: draft.manualSizeM, center: patch.manualCenterM,
    });
    await render("first", false, draft);
    expect(button("Estimate airbox size")!.disabled).toBe(true);
    await render("first", true);
    expect(button("Estimate airbox size")).toBeNull();
  });

  it("rejects an unmet tolerance or a result for an older scene", async () => {
    await render();
    for (const result of [{ ...response, converged: false }, { ...response, scene_revision: 6 }]) {
      estimateAirbox.mockResolvedValueOnce(result);
      await act(async () => { button("Estimate airbox size")!.click(); });
      expect(dom.container.querySelector('[role="alert"]')).not.toBeNull();
      expect(button("Use dimensions")).toBeNull();
    }
    expect(patchDraft).not.toHaveBeenCalled();
  });

  it("discards a pending pilot when switching sessions at the same revision", async () => {
    let finish!: (value: typeof response) => void;
    estimateAirbox.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    await render();
    await act(async () => { button("Estimate airbox size")!.click(); });
    expect(button("Estimate airbox size")!.disabled).toBe(true);
    await render("second");
    expect(estimateAirbox.mock.calls[0][1].signal.aborted).toBe(true);
    await act(async () => { finish(response); });
    expect(button("Use dimensions")).toBeNull();
    expect(button("Estimate airbox size")!.disabled).toBe(false);
  });
});
