import {
  mountWave5TestDom,
  type MountedWave5TestDom,
} from "../../panels/mesh-details/wave5TestDomSetup.test-support";

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { findElements } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { AirboxExtentControl } from "./AirboxExtentControl";
import { AirboxSizingDialog } from "../../panels/mesh-details/AirboxSizingDialog";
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
  async function approve() {
    const checkbox = dom.container.querySelector<HTMLInputElement>('[data-slot="checkbox"]');
    if (!checkbox) throw new Error("Missing Universe approval control");
    await act(async () => {
      checkbox.checked = true;
      checkbox.click();
    });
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
    let finish!: (value: typeof response) => void;
    estimateAirbox.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    expect(estimateAirbox).not.toHaveBeenCalled();
    await act(async () => { button("Estimate airbox size")!.click(); });
    const dialog = dom.container.querySelector('[role="dialog"]');
    const status = dialog?.querySelector('[role="status"]');
    expect(status?.textContent).toContain("Estimating");
    await act(async () => { finish(response); });
    expect(dialog?.querySelector('[role="status"]')).toBe(status);
    expect(status?.textContent).toContain("16 nm × 8 nm × 4 nm");
    expect(estimateAirbox).toHaveBeenCalledWith(
      { expected_scene_revision: 7 }, { sessionScopeKey: "first", signal: expect.anything() },
    );
    expect(dom.container.querySelector('[role="dialog"]')?.textContent).toContain("16 nm");
    expect(dom.container.textContent).toContain("78%");
    expect(button("Use dimensions")!.disabled).toBe(true);
    expect(patchDraft).not.toHaveBeenCalled();
    await approve();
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
      await act(async () => { button("Cancel")!.click(); });
    }
    expect(patchDraft).not.toHaveBeenCalled();
  });

  it("does not require a resize confirmation when size and center already match", async () => {
    await act(async () => {
      dom.root.render(<AirboxSizingDialog
        mode="size" revision={7} sessionScopeKey="first"
        current={{ size: [16e-9, 8e-9, 4e-9], center: [0, 0, 2e-9] }}
        onApply={vi.fn()}
      />);
    });
    await act(async () => { button("Estimate airbox size")!.click(); });
    expect(dom.container.querySelector('[data-slot="checkbox"]')).toBeNull();
    expect(button("Use dimensions")!.disabled).toBe(false);
  });

  it("requires new approval for a center shift and displays the pilot measurements before applying", async () => {
    const apply = vi.fn().mockResolvedValue(true);
    estimateAirbox.mockResolvedValue({
      ...response,
      mesh_proposal: {
        far_element_size_m: 4.8e-9, minimum_local_size_m: 0.59e-9, growth_rates: [1.5, 1.3, 1.15],
        curvature_factor: 0.15, gap_cells: 4, layer_cells: 3, minimum_gap_m: 4e-9,
        gap_refinements: 13, field_refinements: 29, field_probes: 35, pilot_tetrahedra: 1679,
        body_targets: [{ object_id: "film", maximum_element_size_m: 4e-9,
          minimum_local_size_m: 0.75e-9, refinement_count: 24 }],
      },
    });
    await act(async () => {
      dom.root.render(<AirboxSizingDialog
        mode="mesh" revision={7} sessionScopeKey="first"
        current={{ size: [16e-9, 8e-9, 4e-9], center: [0, 0, 0] }}
        onApply={apply}
      />);
    });
    const open = async () => act(async () => { button("Preview automatic mesh")!.click(); });
    await open();
    expect(estimateAirbox.mock.calls[0][0]).toEqual({ expected_scene_revision: 7, include_mesh_proposal: true });
    expect(dom.container.textContent).toContain("4.8 nm");
    expect(dom.container.textContent).toContain("0.59 nm");
    expect(dom.container.textContent).toContain("film");
    expect(button("Apply automatic sizing")!.disabled).toBe(true);
    await approve();
    await act(async () => { button("Cancel")!.click(); });
    expect(apply).not.toHaveBeenCalled();
    await open();
    expect(button("Apply automatic sizing")!.disabled).toBe(true);
    await approve();
    await act(async () => { button("Apply automatic sizing")!.click(); });
    expect(apply).toHaveBeenCalledWith({ size: [16e-9, 8e-9, 4e-9], center: [0, 0, 2e-9] });
    expect(dom.container.querySelector('[role="dialog"]')).toBeNull();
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
