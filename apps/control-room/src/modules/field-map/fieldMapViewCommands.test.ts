import { afterEach, describe, expect, it, vi } from "vitest";

import { VISUALIZATION_STATE_PATH } from "@/kernel/api/apiPaths";
import { fieldMapSurfaceStore } from "@/kernel/visualization/fieldMapSurfaceStore";
import { fieldMapDisplayStore } from "./model/fieldMapDisplayStore";
import { fieldMapActive, fieldMapViewCommands } from "./fieldMapViewCommands";

async function run(id: string, component: string, vectors = false) {
  const queuePatch = vi.fn();
  const command = fieldMapViewCommands.find((entry) => entry.id === id);
  expect(command).toBeDefined();
  const result = await command!.run({ source: "test",
    resourceData: { [VISUALIZATION_STATE_PATH]: { planar: {
      component, quantity_id: "J_spin", colormap: "viridis", range: { mode: "auto" },
      layers: { vectors, mesh: false },
    } } },
    visualizationSync: { queuePatch } as never,
  });
  return { result, queuePatch };
}

describe("field-map tensor shortcuts", () => {
  afterEach(() => {
    fieldMapSurfaceStore.reset();
    fieldMapDisplayStore.reset();
  });

  it.each(["direction", "x", "y", "z", "magnitude"])("refuses the %s vector preset for a tensor", async (preset) => {
    for (const projection of ["frobenius", "c4", "spin_flow_z"]) {
      const { result, queuePatch } = await run(`field-map.component-${preset}`, projection);
      expect(result?.status).toBe("failed");
      expect(queuePatch).not.toHaveBeenCalled();
    }
  });

  it("preserves component shortcuts for ordinary vector fields", async () => {
    const { result, queuePatch } = await run("field-map.component-x", "magnitude");
    expect(result?.status).toBe("completed");
    expect(queuePatch).toHaveBeenCalledWith({ planar: expect.objectContaining({ component: "x" }) });
  });

  it("refuses scalar tensor arrows but permits vector projections and turning stale arrows off", async () => {
    const scalar = await run("field-map.toggle-vectors", "frobenius");
    expect(scalar.result?.status).toBe("failed");
    expect(scalar.queuePatch).not.toHaveBeenCalled();
    const vector = await run("field-map.toggle-vectors", "spin_flow_z");
    expect(vector.result?.status).toBe("completed");
    expect(vector.queuePatch).toHaveBeenCalledWith({ planar: { layers: { vectors: true, mesh: false } } });
    const stale = await run("field-map.toggle-vectors", "frobenius", true);
    expect(stale.result?.status).toBe("completed");
    expect(stale.queuePatch).toHaveBeenCalledWith({ planar: { layers: { vectors: false, mesh: false } } });
  });

  it("exports CSV data with the crop window of the current source", async () => {
    const crop = { u_min_m: -1e-8, u_max_m: 1e-8, v_min_m: 0, v_max_m: 2e-8 };
    const state = vi.fn().mockResolvedValue({
      planar: {
        component: "magnitude",
        crop,
        default_slice: { plane: "xy" },
        quantity_id: "m",
        resolution: { height: 64, width: 64 },
        source: { kind: "default" },
        view_scope: { kind: "monitor_target" },
      },
    });
    const meta = vi.fn().mockResolvedValue({});
    const scalar = vi.fn().mockResolvedValue({ status: "not-modified" });
    const emptyMask = vi.fn().mockResolvedValue({ status: "not-modified" });
    const command = fieldMapViewCommands.find((entry) => entry.id === "field-map.export-data")!;
    const result = await command.run({
      api: { data: { fields: { planar: { emptyMask, meta, scalar } } }, visualization: { state } } as never,
      source: "test",
    });
    expect(result?.status).toBe("failed");
    const window = { window_u_min_m: "-1e-8", window_u_max_m: "1e-8", window_v_min_m: "0", window_v_max_m: "2e-8" };
    for (const request of [meta, scalar, emptyMask]) {
      expect(request).toHaveBeenCalledWith("m", { kind: "default" }, expect.objectContaining(window), undefined);
    }
  });

  it("treats field-map as active when mounted as primary or split companion", () => {
    expect(
      fieldMapActive({
        layout: {
          get: () => ({
            activeViewportMainModuleId: "field-map",
            viewportCompanion: null,
          }),
        } as never,
        source: "test",
      }),
    ).toBe(true);
    expect(
      fieldMapActive({
        layout: {
          get: () => ({
            activeViewportMainModuleId: "viewport-3d",
            viewportCompanion: { moduleId: "field-map", placement: "beside" },
          }),
        } as never,
        source: "test",
      }),
    ).toBe(true);
    expect(
      fieldMapActive({
        layout: {
          get: () => ({
            activeViewportMainModuleId: "viewport-3d",
            viewportCompanion: { moduleId: "script-editor", placement: "beside" },
          }),
        } as never,
        source: "test",
      }),
    ).toBe(false);
  });

  it("targets the active field_overlays layer for component shortcuts and CSV export (2D-06)", async () => {
    const queuePatch = vi.fn();
    const queuePlanarFieldOverlayPatch = vi.fn();
    const overlays = [
      {
        id: "object:film",
        quantity_id: "H_demag",
        component: "magnitude",
        colormap: "viridis",
        range: { mode: "auto", min: null, max: null },
        raster_opacity: 1,
        raster_visible: true,
        vectors_visible: false,
        vector_style: { color_mode: "orientation", length_mode: "uniform", monochrome_color: "#ffffff", opacity: 1, scale: 1, thickness: 1 },
        view_scope: { kind: "object", scope_id: "film" },
        visible: true,
      },
    ];
    const componentCmd = fieldMapViewCommands.find((entry) => entry.id === "field-map.component-z")!;
    const res = await componentCmd.run({
      source: "test",
      resourceData: {
        [VISUALIZATION_STATE_PATH]: {
          planar: {
            component: "magnitude",
            quantity_id: "m",
            colormap: "viridis",
            range: { mode: "auto" },
            layers: { vectors: false, mesh: false },
            field_overlays: overlays,
            view_scope: { kind: "monitor_target" },
          },
        },
      },
      visualizationSync: { queuePatch, queuePlanarFieldOverlayPatch } as never,
    });
    expect(res?.status).toBe("completed");
    expect(queuePlanarFieldOverlayPatch).toHaveBeenCalledWith(
      {
        planar: {
          field_overlays: [expect.objectContaining({ id: "object:film", component: "z", colormap: "coolwarm" })],
        },
      },
      "object:film",
    );

    const state = vi.fn().mockResolvedValue({
      planar: {
        component: "magnitude",
        default_slice: { plane: "xy" },
        field_overlays: overlays,
        quantity_id: "m",
        resolution: { height: 64, width: 64 },
        source: { kind: "default" },
        view_scope: { kind: "monitor_target" },
      },
    });
    const meta = vi.fn().mockResolvedValue({});
    const scalar = vi.fn().mockResolvedValue({ status: "not-modified" });
    const emptyMask = vi.fn().mockResolvedValue({ status: "not-modified" });
    const exportCmd = fieldMapViewCommands.find((entry) => entry.id === "field-map.export-data")!;
    await exportCmd.run({
      api: { data: { fields: { planar: { emptyMask, meta, scalar } } }, visualization: { state } } as never,
      source: "test",
    });
    expect(meta).toHaveBeenCalledWith(
      "H_demag",
      { kind: "default" },
      expect.objectContaining({ scope_kind: "object", scope_id: "film" }),
      undefined,
    );
  });
});