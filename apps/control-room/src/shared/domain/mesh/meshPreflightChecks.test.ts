import { describe, expect, it } from "vitest";

import { femMeshAirboxBlockReason } from "./meshPreflightChecks";

describe("femMeshAirboxBlockReason", () => {
  const sphereScene = {
    study: { demag_enabled: true },
    objects: [
      {
        id: "bucky",
        name: "mini_buckyball_csg",
        role: "magnet",
        visible: true,
        geometry: {
          geometry_kind: "Sphere",
          geometry_params: { radius: 80e-9 },
        },
      },
    ],
  };

  it("blocks an undersized Manual Box that does not enclose magnetic objects", () => {
    const reason = femMeshAirboxBlockReason(sphereScene, {
      config: {
        mode: "manual",
        size: [100e-9, 100e-9, 100e-9],
        center: [0, 0, 0],
      },
    });
    expect(reason).not.toBeNull();
    expect(reason).toContain("mini_buckyball_csg");
    expect(reason).toMatch(/enclose|Auto padding/i);
  });

  it("allows a Manual Box that encloses all magnetic objects", () => {
    const reason = femMeshAirboxBlockReason(sphereScene, {
      config: {
        mode: "manual",
        size: [240e-9, 240e-9, 240e-9],
        center: [0, 0, 0],
      },
    });
    expect(reason).toBeNull();
  });

  it("blocks when geometry diagnostics report GEOMETRY_OBJECT_OUTSIDE_UNIVERSE", () => {
    const reason = femMeshAirboxBlockReason(
      sphereScene,
      {
        config: {
          mode: "manual",
          size: [240e-9, 240e-9, 240e-9],
          center: [0, 0, 0],
        },
      },
      {
        diagnostics: [
          {
            code: "GEOMETRY_OBJECT_OUTSIDE_UNIVERSE",
            message: "Object bucky extends outside universe bounds.",
            object_id: "bucky",
            severity: "error",
          },
        ],
      },
    );
    expect(reason).not.toBeNull();
    expect(reason).toContain("extends outside universe bounds");
  });

  it("does not block when study.automatic_mesh airbox sizing is enabled", () => {
    const reason = femMeshAirboxBlockReason(
      {
        ...sphereScene,
        study: {
          demag_enabled: true,
          automatic_mesh: { airbox: { enabled: true } },
        },
      },
      { config: {} },
    );
    expect(reason).toBeNull();
  });
});
