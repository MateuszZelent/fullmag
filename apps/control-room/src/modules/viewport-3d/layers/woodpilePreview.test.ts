import { describe, expect, it } from "vitest";
import { computeSceneGeometryBoundsMeters } from "@/shared/domain/geometry/sceneGeometryBounds";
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

  it.each([
    { rx: 380e-9, ry: 155e-9, height: 4e-6 },
    { radii: [380e-9, 155e-9], height: 4e-6 },
  ])("keeps the shaft inside its elliptical cross section (%j)", (params) => {
    const mesh = createScenePreviewBufferGeometry({ geometry_kind: "Ellipse", geometry_params: params });
    const pos = mesh.getAttribute("position");
    let diagonal = false;
    for (let i = 0; i < pos.count; i++) {
      const x = pos.getX(i) / 380e-9;
      const y = pos.getY(i) / 155e-9;
      expect(Math.hypot(x, y)).toBeLessThanOrEqual(1.000001);
      if (x > 0.6 && y > 0.6) diagonal = true;
    }
    expect(diagonal).toBe(true);
    expect(mesh.boundingBox?.max.z).toBeCloseTo(2e-6, 12);
    expect(mesh.boundingBox?.min.z).toBeCloseTo(-2e-6, 12);
    mesh.dispose();
  });

  it.each([
    { kind: "Woodpile", axis: 0, params: {
      ...DEFAULT_WOODPILE, layers: 1, rods_per_layer: 1, length: 4310e-9, radius: 155e-9, half_height: 380e-9,
    } },
    { kind: "Ellipse", axis: 2, params: { rx: 155e-9, ry: 380e-9, height: 4e-6 } },
  ])("exposes CAD points along the entire straight shaft of $kind", ({ kind, axis, params }) => {
    const mesh = createScenePreviewBufferGeometry({ geometry_kind: kind, geometry_params: params });
    const pos = mesh.getAttribute("position");
    const coverage = new Set<number>();
    for (let i = 0; i < pos.count; i++) {
      const along = axis === 0 ? pos.getX(i) : pos.getZ(i);
      if (Math.abs(along) >= 1.99e-6) continue;
      const x = axis === 0 ? pos.getY(i) : pos.getX(i);
      const y = axis === 0 ? pos.getZ(i) : pos.getY(i);
      if (Math.abs(Math.hypot(x / 155e-9, y / 380e-9) - 1) < 1e-6) {
        coverage.add(Math.floor((along + 2e-6) / 0.5e-6));
      }
    }
    mesh.dispose();
    expect(coverage).toEqual(new Set([0, 1, 2, 3, 4, 5, 6, 7]));
  });

  it.each(["Woodpile", "CSG"])("keeps all 56 tips at their authored positions (%s)", (format) => {
    type Shape = Record<string, unknown>;
    const union = (a: Shape, b: Shape) => ({ geometry_kind: "Union", geometry_params: { a, b } });
    function stack(coat: number) {
      const pairs = Array.from({ length: 4 }, (_, pair) => {
        const base = {
          geometry_kind: "Woodpile",
          geometry_params: {
            ...DEFAULT_WOODPILE, layers: 1, rods_per_layer: 4 - pair % 2, pitch: 1e-6,
            length: (4250 + 2 * coat) * 1e-9, radius: (125 + coat) * 1e-9,
            half_height: (350 + coat) * 1e-9,
          },
        };
        const z = (pair - 1.5) * 500e-9 * Math.SQRT2;
        if (format === "CSG") {
          const { radius: r, half_height: h, rods_per_layer: count } = base.geometry_params;
          function layer(alongX: boolean) {
            const rods = Array.from({ length: count }, (_, j) => {
              const offset = (j - (count - 1) / 2) * 1e-6;
              const center = (u: number) => alongX ? [u, offset, z + 175e-9] : [offset, u, z - 175e-9];
              const cap = (u: number) => ({ geometry_kind: "Translate", geometry_params: {
                by: center(u), base: { geometry_kind: "Ellipsoid", geometry_params: { rx: r, ry: r, rz: h } },
              } });
              const q = Math.SQRT1_2;
              const shaft = { geometry_kind: "Transform", geometry_params: {
                child: { geometry_kind: "Ellipse", geometry_params: {
                  rx: alongX ? h : r, ry: alongX ? r : h, height: 4e-6,
                } },
                transform: { translation: center(0), rotation_quat: alongX ? [0, q, 0, q] : [-q, 0, 0, q] },
              } };
              return union(union(shaft, cap(-2e-6)), cap(2e-6));
            });
            return union(union(rods[0]!, rods[1]!), count === 3 ? rods[2]! : union(rods[2]!, rods[3]!));
          }
          return union(layer(false), layer(true));
        }
        return union({
          geometry_kind: "Transform",
          geometry_params: { child: base, transform: {
            translation: [0, 0, z - 175e-9], rotation_quat: [0, 0, Math.SQRT1_2, Math.SQRT1_2],
          } },
        }, { geometry_kind: "Translate", geometry_params: { base, by: [0, 0, z + 175e-9] } });
      });
      return union(union(pairs[0]!, pairs[1]!), union(pairs[2]!, pairs[3]!));
    }
    const shell = { geometry_kind: "Difference", geometry_params: { base: stack(30), tool: stack(0) } };
    const mesh = createScenePreviewBufferGeometry(shell);
    const bounds = computeSceneGeometryBoundsMeters(shell);
    expect(bounds?.size[0]).toBeCloseTo(4310e-9, 12);
    expect(bounds?.size[1]).toBeCloseTo(4310e-9, 12);
    expect(bounds?.size[2]).toBeCloseTo((1500 * Math.SQRT2 + 1110) * 1e-9, 12);
    const pos = mesh.getAttribute("position");
    const tips = new Set<string>();
    for (let i = 0; i < pos.count; i++) {
      const xyz = [pos.getX(i), pos.getY(i), pos.getZ(i)].map(v => Math.round(v * 1e9));
      if (Math.max(Math.abs(xyz[0]!), Math.abs(xyz[1]!)) === 2155) tips.add(xyz.join(","));
    }
    mesh.dispose();
    const expected = new Set<string>();
    [-1236, -886, -529, -179, 179, 529, 886, 1236].forEach((z, layer) => {
      const offsets = layer % 4 < 2 ? [-1500, -500, 500, 1500] : [-1000, 0, 1000];
      for (const offset of offsets) {
        for (const end of [-2155, 2155]) {
          expected.add((layer % 2 ? [end, offset, z] : [offset, end, z]).join(","));
        }
      }
    });
    expect(tips).toEqual(expected);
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
