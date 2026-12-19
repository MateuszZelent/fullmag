import { describe, expect, it } from "vitest";
import { DEFAULT_WOODPILE } from "@/shared/domain/geometry/woodpile";
import { createScenePreviewBufferGeometry } from "./previewGeometryBuilder";
import { rimPreview, woodpileCrossings, woodpileRods } from "./woodpilePreview";

describe("Woodpile preview in metres", () => {
  it("pages dense arrays by rod and keeps corner coordinates on a square rim", () => {
    const row = woodpileCrossings({ ...DEFAULT_WOODPILE, rods_per_layer: 1200, length: 1e-3 }, 0, 962);
    expect(row).toHaveLength(1200);
    expect(row[1000]!.id).toBe("L0:R962/L1:R1000");
    const { points } = rimPreview(13,3);
    for (let i=0; i<points.length; i+=3) {
      expect(Math.hypot(Math.max(Math.abs(points[i]), Math.abs(points[i+1]))-13, points[i+2])).toBeCloseTo(3);
    }
  });

  it("uses round ends and the analytical dimensions in the primitive and draft preview", () => {
    const mesh = createScenePreviewBufferGeometry({ geometry_kind: "Woodpile", geometry_params: DEFAULT_WOODPILE });
    mesh.computeBoundingBox();
    if (!mesh.boundingBox) throw new Error("Missing woodpile preview bounds");
    expect(mesh.boundingBox.max.x * 1e9).toBeCloseTo(150);
    expect(mesh.boundingBox.min.y * 1e9).toBeCloseTo(-150);
    expect(mesh.boundingBox.max.z * 1e9).toBeCloseTo(19);
    expect(mesh.getAttribute("position").count).toBeGreaterThan(100);
    mesh.dispose();
  });

  it("retains crossing IDs when moving layers and detects the zero-area limit", () => {
    const grid = woodpileCrossings(DEFAULT_WOODPILE);
    expect(woodpileRods(DEFAULT_WOODPILE)).toHaveLength(6);
    expect(grid).toHaveLength(9);
    expect(grid[4]).toMatchObject({ id: "L0:R1/L1:R1", center: [0,0,0], state: "overlap" });
    expect((grid[4]!.width * 1e9) ** 2).toBeCloseTo(684);
    const changed = woodpileCrossings({ ...DEFAULT_WOODPILE, axis_spacing: 20e-9, pitch: 95e-9 });
    expect(changed[0]!.id).toBe(grid[0]!.id);
    expect(changed[0]!.state).toBe("tangent");
    expect(changed[0]!.center[0]).toBe(-95e-9);
    expect(woodpileCrossings({ ...DEFAULT_WOODPILE, length: 1.6e-6, rods_per_layer: 16 })).toHaveLength(256);
  });
});
