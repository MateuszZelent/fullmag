import { readFileSync } from "node:fs";
import { join } from "node:path";

import { describe, expect, it } from "vitest";
import {
  ConeGeometry,
  CylinderGeometry,
  InstancedMesh,
  Matrix4,
  MeshBasicMaterial,
  Vector3,
} from "three";

import {
  resolveStandaloneFieldRange,
  resolveStandaloneArrowCapacity,
  syncStandaloneVectorArrowInstances,
  type StandaloneVectorArrowSample,
} from "./StandaloneFieldViewport3D";

const standaloneViewportSource = readFileSync(
  join(process.cwd(), "src/modules/viewport-3d/StandaloneFieldViewport3D.tsx"),
  "utf8",
).replace(/\r\n/g, "\n");

describe("StandaloneFieldViewport3D instanced vector arrows", () => {
  it("scopes keyboard orbit and zoom to the field canvas and removes the listener", () => {
    const start = standaloneViewportSource.indexOf("function FittedCameraAndOrbit");
    const end = standaloneViewportSource.indexOf("function FdmVoxelFieldLayer", start);
    const controls = standaloneViewportSource.slice(start, end);
    expect(controls).toContain('canvas.setAttribute("tabindex", "0")');
    expect(controls).toContain('canvas.addEventListener("keydown", onKeyDown)');
    expect(controls).toContain('canvas.removeEventListener("keydown", onKeyDown)');
    expect(controls).toMatch(/dragViewCubeCamera\([\s\S]*?"object",/);
    expect(controls).toContain("controls.update()");
  });

  it("keeps the selected range policy separate from an applied phase/phasor envelope", () => {
    const values = Float32Array.of(-1, 4);
    expect(
      resolveStandaloneFieldRange(values, "auto", null, null, { min: -3, max: 3 }),
    ).toEqual({ min: -3, max: 3 });
    expect(
      resolveStandaloneFieldRange(values, "symmetric", null, null, { min: -3, max: 3 }),
    ).toEqual({ min: -3, max: 3 });
    expect(
      resolveStandaloneFieldRange(values, "manual", -2, 2, { min: -3, max: 3 }),
    ).toEqual({ min: -2, max: 2 });
    expect(resolveStandaloneFieldRange(values, "auto", null, null)).toEqual({ min: -1, max: 4 });
  });

  it("keeps instanced arrow capacity stable across phasor animation count fluctuations", () => {
    const budget = 1200;
    const baseline = resolveStandaloneArrowCapacity(1200, budget);
    expect(baseline).toBe(2048);

    // As harmonic phase rotates with Alpha masking, active sample count fluctuates
    // frame-to-frame (including dropping to 0 at nodal crossings). Capacity must stay
    // identical so React/R3F never remounts the InstancedMesh mid-animation.
    for (const fluctuatingCount of [0, 1, 17, 640, 1199, 1200, 1419, 1420, 2048]) {
      expect(resolveStandaloneArrowCapacity(fluctuatingCount, budget)).toBe(baseline);
    }

    // Exceeding current power-of-two bucket grows monotonically to the next power of two.
    expect(resolveStandaloneArrowCapacity(2049, budget)).toBe(4096);
    expect(resolveStandaloneArrowCapacity(10, 16)).toBe(16);
    expect(resolveStandaloneArrowCapacity(20, 16)).toBe(32);
  });

  it("populates finite transforms, skips non-finite vectors, and sets count to written arrows", () => {
    const capacity = 16;
    const shaftGeom = new CylinderGeometry(0.055, 0.055, 0.68, 8);
    const headGeom = new ConeGeometry(0.14, 0.34, 10);
    const material = new MeshBasicMaterial();
    const shaft = new InstancedMesh(shaftGeom, material, capacity);
    const head = new InstancedMesh(headGeom, material, capacity);
    shaft.count = 0;
    head.count = 0;

    const samples: StandaloneVectorArrowSample[] = [
      { px: 0.4, py: -0.2, pz: 0.05, vx: 1.0, vy: 0.0, vz: 0.0, mag: 1.0 },
      { px: 0.0, py: 0.0, pz: 0.0, vx: Number.NaN, vy: 1.0, vz: 0.0, mag: Number.NaN },
      { px: -0.5, py: 0.3, pz: 0.05, vx: 0.0, vy: 0.0, vz: 2.0, mag: 2.0 },
    ];

    const written = syncStandaloneVectorArrowInstances({
      boundsSize: [2.3, 0.7, 0.0017],
      colormap: "rdbu",
      head,
      samples,
      shaft,
      vectorColorMode: "orientation",
      vectorLengthMode: "magnitude",
      vectorMonochromeColor: "#cdd6f4",
      vectorScale: 1,
      vectorThickness: 1,
    });

    expect(written).toBe(2);
    expect(shaft.count).toBe(2);
    expect(head.count).toBe(2);
    expect(shaft.instanceColor).not.toBeNull();
    expect(head.instanceColor).not.toBeNull();

    // Verify neither written instance stays at the uninitialized identity matrix at origin.
    const mat = new Matrix4();
    const pos = new Vector3();
    shaft.getMatrixAt(0, mat);
    pos.setFromMatrixPosition(mat);
    expect(pos.x).not.toBeCloseTo(0, 3);

    head.getMatrixAt(1, mat);
    pos.setFromMatrixPosition(mat);
    expect(pos.x).toBeCloseTo(-0.5, 4);
    expect(pos.y).toBeCloseTo(0.3, 4);
    expect(pos.z).toBeGreaterThan(0.05);

    // Clearing to zero samples hides all arrows cleanly without remounting.
    const cleared = syncStandaloneVectorArrowInstances({
      boundsSize: [2.3, 0.7, 0.0017],
      colormap: "rdbu",
      head,
      samples: [],
      shaft,
      vectorColorMode: "orientation",
      vectorLengthMode: "magnitude",
      vectorMonochromeColor: "#cdd6f4",
      vectorScale: 1,
      vectorThickness: 1,
    });
    expect(cleared).toBe(0);
    expect(shaft.count).toBe(0);
    expect(head.count).toBe(0);

    shaftGeom.dispose();
    headGeom.dispose();
    material.dispose();
  });

  it("mounts instanced meshes at count={0}, keys arrows on stable capacity, and uploads synchronously in useLayoutEffect", () => {
    // Regression contract: never key arrow InstancedMesh on per-frame `samples.length`
    expect(standaloneViewportSource).not.toContain("key={`vec-shaft-${samples.length}`}");
    expect(standaloneViewportSource).not.toContain("key={`vec-head-${samples.length}`}");
    expect(standaloneViewportSource).toContain("key={`vec-shaft-${capacity}`}");
    expect(standaloneViewportSource).toContain("key={`vec-head-${capacity}`}");

    // Every InstancedMesh in StandaloneFieldViewport3D must start at count={0} so a fresh
    // Three.js InstancedMesh never renders identity matrices collapsed at the origin.
    const instancedMeshTags = standaloneViewportSource.match(/<instancedMesh[\s\S]*?>/g) ?? [];
    expect(instancedMeshTags.length).toBe(4);
    for (const tag of instancedMeshTags) {
      expect(tag).toContain("count={0}");
    }

    // Matrix/color synchronization must run synchronously in useLayoutEffect before paint.
    expect(standaloneViewportSource).toContain("useLayoutEffect(");
  });
});
