import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import {
  findElement,
  installSimulationPreparationTestDom,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { TrajectoryTargetCatalogWire } from "@/shared/domain/analysis/targetScopeModel";

import { AnalysisTargetScopeSection } from "./AnalysisTargetScopeSection";

const FEM_CATALOG: TrajectoryTargetCatalogWire = {
  discretization: "fem_nodal",
  domain_source: "fem_mesh.json",
  has_verified_magnetic_domain: true,
  topology_fingerprint: "sha256:fem-1234",
  coordinate_frame: "world_cartesian_m",
  bounds_min_m: [0, 0, 0],
  bounds_max_m: [200e-9, 200e-9, 20e-9],
  total_sample_count: 1500,
  magnetic_sample_count: 1200,
  default_target_kind: "entire_magnetic_domain",
  allowed_target_kinds: [
    "entire_magnetic_domain",
    "all_recorded_samples",
    "ferromagnet",
    "region",
    "custom_selection",
  ],
  supports_index_roi: false,
  supports_physical_roi: true,
  supports_z_slice: false,
  objects: [
    {
      object_id: "obj_disk",
      name: "Permalloy Disk",
      active_sample_count: 1200,
      bounds_min_m: [0, 0, 0],
      bounds_max_m: [200e-9, 200e-9, 20e-9],
    },
  ],
  regions: [],
  method_support: [],
  warnings: [],
};

describe("AnalysisTargetScopeSection", () => {
  it("explains the unmasked grid selection without discarding other warnings", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <AnalysisTargetScopeSection
            value={{ kind: "all_recorded_samples" }}
            catalog={{
              ...FEM_CATALOG, discretization: "sample_only", domain_source: "legacy_samples_only",
              default_target_kind: "all_recorded_samples", allowed_target_kinds: ["all_recorded_samples"],
              has_verified_magnetic_domain: false, supports_index_roi: true, objects: [],
              warnings: [
                "Archive has no verified target_domains.json; only all_recorded_samples is permitted.",
                "Additional recording warning.",
              ],
            }}
            onChange={vi.fn()}
          />,
        );
      });
      expect(container.textContent).toContain("All samples in the selected grid range are included.");
      expect(container.textContent).toContain("Additional recording warning.");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("shows fail-closed rejection of index roi_box on fem_nodal and offers switch to Physical ROI (m)", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);
    const onChange = vi.fn();

    try {
      await act(async () => {
        root.render(
          <AnalysisTargetScopeSection
            analysisTelemetry={{
              requested_device: "auto",
              resolved_device: "cpu",
              executed_mode: "cpu",
              backend_label: "rust-fft",
              estimated_vram_bytes: 0,
              free_vram_bytes: 0,
              usable_vram_bytes: 0,
              tile_count: 1,
              elapsed_ms: 8.1,
            }}
            axisOrder="fem_nodal"
            catalog={FEM_CATALOG}
            onChange={onChange}
            resolvedTarget={{
              requested_scope: { kind: "entire_magnetic_domain" },
              discretization: "fem_nodal",
              domain_source: "fem_mesh.json",
              total_sample_count: 1500,
              active_sample_count: 1200,
              effective_volume_m3: 6.28e-22,
              weighting_rule: "fem_p1_lumped_volume_clipped",
              mask_sha256: "abcdef0123456789",
            }}
            simulationProvenance={{
              discretization: "fem",
              requested_device: "gpu",
              resolved_device: "gpu",
              resolved_backend: "mfem-cuda",
            }}
            value={{ kind: "spatial_roi", roiBox: [0, 8, 0, 8], zRange: null }}
          />,
        );
      });

      const text = container.textContent;
      expect(text).toContain("Index roi_box is not supported on FEM nodal");
      expect(text).toContain("FEM P1 lumped nodal volume");
      expect(text).toContain("1,200 / 1,500");
      expect(text).toContain("FEM · GPU · mfem-cuda");
      expect(text).toContain("auto → cpu · rust-fft");

      const switchBtn = findElement(
        container,
        (el) =>
          el.tagName === "BUTTON" &&
          el.textContent.includes("Switch to Physical ROI (m)"),
        "Switch to Physical ROI button",
      );
      await act(async () => {
        switchBtn.click();
      });
      expect(onChange).toHaveBeenCalledWith(
        expect.objectContaining({
          kind: "physical_box",
          minM: [0, 0, 0],
          maxM: [200e-9, 200e-9, 20e-9],
        }),
      );
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
