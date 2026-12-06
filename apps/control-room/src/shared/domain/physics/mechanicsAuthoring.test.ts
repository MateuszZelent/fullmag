import { describe, expect, it } from "vitest";

import type { SceneResource } from "@/kernel/api/apiTypes";

import {
  buildDeleteAcousticDriveMergePatch,
  buildDeleteMechanicalBcMergePatch,
  buildMechanicsValidationContext,
  buildUpsertAcousticDriveMergePatch,
  buildUpsertMechanicalBcMergePatch,
  defaultAcousticDrive,
  defaultMechanicalBc,
  extractSceneAcousticDrives,
  extractSceneMechanicalBcs,
  parseCanonicalPeriodicAxis,
  parseMechanicalSurfaceSpec,
  validateAcousticDrive,
  validateMechanicalBoundaryCondition,
  type AcousticDriveIR,
  type MechanicalBoundaryConditionIR,
} from "./mechanicsAuthoring";

function makeTestScene(): SceneResource {
  return {
    revision: 5,
    objects: [
      { id: "yig_film", name: "YIG Film", role: "magnet", physics_stack: [] },
      { id: "ggg_sub", name: "GGG Substrate", role: "solid", physics_stack: [] },
      { id: "no_el_spacer", name: "Spacer", role: "conductor", physics_stack: [] },
    ],
    elasticity_modules: [
      {
        id: "yig_film_elasticity",
        object_id: "yig_film",
        density_kg_m3: 5170,
        stiffness: { symmetry: "cubic", c11_pa: 269e9, c12_pa: 107.7e9, c44_pa: 76.4e9 },
        damping: { kind: "none" },
      },
      {
        id: "ggg_sub_elasticity",
        object_id: "ggg_sub",
        density_kg_m3: 7080,
        stiffness: { symmetry: "cubic", c11_pa: 285.7e9, c12_pa: 114.9e9, c44_pa: 90.2e9 },
        damping: { kind: "none" },
      },
    ],
    mechanical_bcs: [],
    acoustic_drives: [],
  } as unknown as SceneResource;
}

describe("Mechanical Boundary Conditions & Acoustic Drives 1:1 Schema Authoring", () => {
  it("parses mechanical surface selectors and canonical periodic pairs matching crates/fullmag-ir/src/mechanics.rs", () => {
    const ownerFace = parseMechanicalSurfaceSpec("yig_film:bottom");
    expect(ownerFace.ok).toBe(true);
    if (ownerFace.ok) {
      expect(ownerFace.spec.owner).toBe("yig_film");
      expect(ownerFace.spec.faces).toEqual([false, false, false, false, true, false]);
      expect(ownerFace.spec.allExterior).toBe(false);
    }

    const multi = parseMechanicalSurfaceSpec("x-, x+");
    expect(multi.ok).toBe(true);
    if (multi.ok) {
      expect(multi.spec.owner).toBeNull();
      expect(multi.spec.faces).toEqual([true, true, false, false, false, false]);
    }

    const allExt = parseMechanicalSurfaceSpec("ggg_sub:all");
    expect(allExt.ok).toBe(true);
    if (allExt.ok) {
      expect(allExt.spec.allExterior).toBe(true);
      expect(allExt.spec.faces).toEqual([true, true, true, true, true, true]);
    }

    expect(parseMechanicalSurfaceSpec("").ok).toBe(false);
    expect(parseMechanicalSurfaceSpec(":z-").ok).toBe(false);
    expect(parseMechanicalSurfaceSpec("yig_film:").ok).toBe(false);
    expect(parseMechanicalSurfaceSpec("yig_film:bogus").ok).toBe(false);

    expect(parseCanonicalPeriodicAxis("x_faces")).toBe(0);
    expect(parseCanonicalPeriodicAxis("y-y+")).toBe(1);
    expect(parseCanonicalPeriodicAxis("z")).toBe(2);
    expect(parseCanonicalPeriodicAxis("unassigned_pair_38")).toBeNull();
  });

  it("round-trips and validates all 8 exact MechanicalBoundaryConditionIR variants", () => {
    const scene = makeTestScene();
    const allVariants: MechanicalBoundaryConditionIR[] = [
      { kind: "clamped", surface: "ggg_sub:z-" },
      { kind: "prescribed_displacement", surface: "yig_film:x-", u: [1e-12, 0, 0] },
      { kind: "prescribed_traction", surface: "yig_film:z+", t: [0, 0, 5e6] },
      { kind: "roller_symmetry", surface: "ggg_sub:y-" },
      { kind: "traction_free", surface: "ggg_sub:y+" },
      { kind: "periodic", pair_id: "x_faces" },
      { kind: "lysmer_kuhlemeyer", surface: "ggg_sub:x+" },
      {
        kind: "ade_cfs_pml",
        faces: ["ggg_sub:x-", "ggg_sub:x+"],
        width_m: 120e-9,
        target_reflection: 1e-6,
        f0_hz: 6.5e9,
      },
    ];

    let committed: MechanicalBoundaryConditionIR[] = [];
    for (const bc of allVariants) {
      const ctx = buildMechanicsValidationContext(scene, { existingBcs: committed });
      expect(validateMechanicalBoundaryCondition(bc, ctx)).toBeNull();
      const { mergePatch, nextBcs } = buildUpsertMechanicalBcMergePatch(committed, bc, null);
      const roundTripped = extractSceneMechanicalBcs({
        ...scene,
        mechanical_bcs: mergePatch.mechanical_bcs as SceneResource["mechanical_bcs"],
      });
      expect(roundTripped).toEqual(nextBcs);
      committed = nextBcs;
    }

    expect(committed).toHaveLength(8);

    // Edit at index 2 and delete at index 0
    const updatedTraction: MechanicalBoundaryConditionIR = {
      kind: "prescribed_traction",
      surface: "yig_film:z+",
      t: [1e6, 2e6, 3e6],
    };
    const upserted = buildUpsertMechanicalBcMergePatch(committed, updatedTraction, 2);
    expect(upserted.nextIndex).toBe(2);
    expect(upserted.nextBcs[2]).toEqual(updatedTraction);

    const deleted = buildDeleteMechanicalBcMergePatch(upserted.nextBcs, 0);
    expect(deleted.nextBcs).toHaveLength(7);
    expect(deleted.nextBcs[0]?.kind).toBe("prescribed_displacement");
  });

  it("rejects invalid mechanical BCs: missing elasticity owner, conflicting Dirichlet, duplicate periodic pair, invalid PML", () => {
    const scene = makeTestScene();
    const baseCtx = buildMechanicsValidationContext(scene, {
      existingBcs: [
        { kind: "clamped", surface: "yig_film:z-" },
        { kind: "periodic", pair_id: "x_faces" },
      ],
    });

    // Owner without elasticity module
    expect(
      validateMechanicalBoundaryCondition(
        { kind: "clamped", surface: "no_el_spacer:z-" },
        baseCtx,
      ),
    ).toMatch(/no elasticity module/i);

    // Unknown object owner
    expect(
      validateMechanicalBoundaryCondition(
        { kind: "clamped", surface: "ghost_obj:z-" },
        baseCtx,
      ),
    ).toMatch(/unknown object/i);

    // Conflicting Dirichlet on yig_film:z- (u_x = 1e-9 vs clamped 0)
    expect(
      validateMechanicalBoundaryCondition(
        { kind: "prescribed_displacement", surface: "yig_film:z-", u: [1e-9, 0, 0] },
        baseCtx,
      ),
    ).toMatch(/conflicting dirichlet/i);

    // Duplicate periodic pair
    expect(
      validateMechanicalBoundaryCondition({ kind: "periodic", pair_id: "x_faces" }, baseCtx),
    ).toMatch(/duplicate periodic pair/i);

    // Invalid ADE-CFS PML target reflection
    expect(
      validateMechanicalBoundaryCondition(
        {
          kind: "ade_cfs_pml",
          faces: ["ggg_sub:x-"],
          width_m: 100e-9,
          target_reflection: 1.0,
          f0_hz: 5e9,
        },
        baseCtx,
      ),
    ).toMatch(/target_reflection/i);

    // Default BC helper produces valid BCs
    expect(
      validateMechanicalBoundaryCondition(
        defaultMechanicalBc("roller_symmetry", "yig_film"),
        buildMechanicsValidationContext(scene),
      ),
    ).toBeNull();
  });

  it("round-trips and validates all 3 exact AcousticDriveIR variants (IDT + envelope, picosecond laser, harmonic traction)", () => {
    const scene = makeTestScene();
    const drives: AcousticDriveIR[] = [
      {
        kind: "idt_surface_traction",
        drive_id: "saw-idt-1",
        object_id: "yig_film",
        surface: "z+",
        center_m: [100e-9, 0, 0],
        direction: [1, 0, 0],
        pitch_m: 80e-9,
        finger_pairs: 6,
        metallization_ratio: 0.5,
        aperture_m: 400e-9,
        traction_amplitude_pa: [0, 0, 2.5e6],
        frequency_hz: 7.2e9,
        phase_rad: Math.PI / 4,
        envelope: { kind: "pulse", amplitude: 1.0, t_on_s: 0, t_off_s: 2e-9 },
      },
      {
        kind: "picosecond_laser_strain",
        drive_id: "pump-laser-1",
        object_id: "yig_film",
        surface: "z+",
        sigma_peak_pa: 1.5e8,
        absorption_depth_m: 15e-9,
        spot_radius_m: 250e-9,
        t0_s: 5e-12,
        tau_rise_s: 0.5e-12,
        tau_cool_s: 30e-12,
      },
      {
        kind: "harmonic_surface_traction",
        drive_id: "hbar-harmonic-1",
        object_id: "ggg_sub",
        surface: "z-",
        traction_phasor_pa: [
          [0, 0],
          [0, 0],
          [1e6, -5e5],
        ],
      },
    ];

    let committed: AcousticDriveIR[] = [];
    for (const drive of drives) {
      const ctx = buildMechanicsValidationContext(scene, { existingDrives: committed });
      expect(validateAcousticDrive(drive, ctx)).toBeNull();
      const { mergePatch, nextDrives } = buildUpsertAcousticDriveMergePatch(committed, drive, null);
      const roundTripped = extractSceneAcousticDrives({
        ...scene,
        acoustic_drives: mergePatch.acoustic_drives as SceneResource["acoustic_drives"],
      });
      expect(roundTripped).toEqual(nextDrives);
      committed = nextDrives;
    }

    expect(committed).toHaveLength(3);

    // Duplicate ID rejected, but editing same ID allowed
    expect(
      validateAcousticDrive(
        committed[0]!,
        buildMechanicsValidationContext(scene, { existingDrives: committed }),
      ),
    ).toMatch(/already exists/i);
    expect(
      validateAcousticDrive(
        committed[0]!,
        buildMechanicsValidationContext(scene, {
          existingDrives: committed,
          editingDriveId: "saw-idt-1",
        }),
      ),
    ).toBeNull();

    // Zero IDT direction rejected
    expect(
      validateAcousticDrive(
        {
          ...(defaultAcousticDrive("idt_surface_traction", committed, "yig_film") as Extract<
            AcousticDriveIR,
            { kind: "idt_surface_traction" }
          >),
          direction: [0, 0, 0],
        },
        buildMechanicsValidationContext(scene, { existingDrives: committed }),
      ),
    ).toMatch(/non-zero/i);

    // Invalid pulse envelope t_off <= t_on rejected
    expect(
      validateAcousticDrive(
        {
          ...(defaultAcousticDrive("idt_surface_traction", committed, "yig_film") as Extract<
            AcousticDriveIR,
            { kind: "idt_surface_traction" }
          >),
          envelope: { kind: "pulse", amplitude: 1, t_on_s: 2e-9, t_off_s: 1e-9 },
        },
        buildMechanicsValidationContext(scene, { existingDrives: committed }),
      ),
    ).toMatch(/t_off_s > t_on_s/i);

    // Delete by drive_id
    const deleted = buildDeleteAcousticDriveMergePatch(committed, "pump-laser-1");
    expect(deleted.nextDrives.map((d) => d.drive_id)).toEqual([
      "saw-idt-1",
      "hbar-harmonic-1",
    ]);
  });
});
