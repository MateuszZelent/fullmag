import type { JsonObject, JsonValue, SceneResource } from "@/kernel/api/apiTypes";

/* ── Exact 1:1 Backend IR Types (`crates/fullmag-ir/src/mechanics.rs`) ── */

export type MechanicalBoundaryConditionKind =
  | "clamped"
  | "prescribed_displacement"
  | "prescribed_traction"
  | "roller_symmetry"
  | "traction_free"
  | "periodic"
  | "lysmer_kuhlemeyer"
  | "ade_cfs_pml";

export type MechanicalBoundaryConditionIR =
  | { readonly kind: "traction_free"; readonly surface: string }
  | { readonly kind: "clamped"; readonly surface: string }
  | {
      readonly kind: "prescribed_displacement";
      readonly surface: string;
      readonly u: readonly [number, number, number];
    }
  | {
      readonly kind: "prescribed_traction";
      readonly surface: string;
      readonly t: readonly [number, number, number];
    }
  | { readonly kind: "roller_symmetry"; readonly surface: string }
  | { readonly kind: "periodic"; readonly pair_id: string }
  | { readonly kind: "lysmer_kuhlemeyer"; readonly surface: string }
  | {
      readonly kind: "ade_cfs_pml";
      readonly faces: readonly string[];
      readonly width_m: number;
      readonly target_reflection: number;
      readonly f0_hz: number;
    };

export type TimeEnvelopeIR =
  | { readonly kind: "constant"; readonly value: number }
  | {
      readonly kind: "sinusoidal";
      readonly amplitude: number;
      readonly frequency_hz: number;
      readonly phase_rad: number;
      readonly offset: number;
    }
  | {
      readonly kind: "pulse";
      readonly amplitude: number;
      readonly t_on_s: number;
      readonly t_off_s: number;
    }
  | {
      readonly kind: "sinc";
      readonly amplitude: number;
      readonly center_s: number;
      readonly bandwidth_hz: number;
      readonly offset: number;
    }
  | {
      readonly kind: "piecewise_linear";
      readonly points: readonly { readonly time_s: number; readonly value: number }[];
    }
  | {
      readonly kind: "tabulated";
      readonly artifact_ref: string;
      readonly interpolation?: string;
      readonly extrapolation?: string;
      readonly bandwidth_hz?: number | null;
    };

export type AcousticDriveKind =
  | "idt_surface_traction"
  | "picosecond_laser_strain"
  | "harmonic_surface_traction";

export type AcousticDriveIR =
  | {
      readonly kind: "idt_surface_traction";
      readonly drive_id: string;
      readonly object_id: string;
      readonly surface: string;
      readonly center_m: readonly [number, number, number];
      readonly direction: readonly [number, number, number];
      readonly pitch_m: number;
      readonly finger_pairs: number;
      readonly metallization_ratio: number;
      readonly aperture_m: number;
      readonly traction_amplitude_pa: readonly [number, number, number];
      readonly frequency_hz: number;
      readonly phase_rad: number;
      readonly envelope?: TimeEnvelopeIR;
    }
  | {
      readonly kind: "picosecond_laser_strain";
      readonly drive_id: string;
      readonly object_id: string;
      readonly surface: string;
      readonly sigma_peak_pa: number;
      readonly absorption_depth_m: number;
      readonly spot_radius_m?: number;
      readonly t0_s: number;
      readonly tau_rise_s: number;
      readonly tau_cool_s: number;
    }
  | {
      readonly kind: "harmonic_surface_traction";
      readonly drive_id: string;
      readonly object_id: string;
      readonly surface: string;
      readonly traction_phasor_pa: readonly [
        readonly [number, number],
        readonly [number, number],
        readonly [number, number],
      ];
    };

export const MECHANICAL_BC_KINDS: readonly MechanicalBoundaryConditionKind[] = [
  "clamped",
  "prescribed_displacement",
  "prescribed_traction",
  "roller_symmetry",
  "traction_free",
  "periodic",
  "lysmer_kuhlemeyer",
  "ade_cfs_pml",
];

export const MECHANICAL_BC_KIND_LABELS: Record<MechanicalBoundaryConditionKind, string> = {
  clamped: "Clamped (Dirichlet u = 0)",
  prescribed_displacement: "Prescribed displacement (Dirichlet u)",
  prescribed_traction: "Prescribed traction (Neumann t)",
  roller_symmetry: "Roller symmetry (u·n = 0)",
  traction_free: "Traction-free (t = 0)",
  periodic: "Periodic pair",
  lysmer_kuhlemeyer: "Lysmer-Kuhlemeyer (Robin damper)",
  ade_cfs_pml: "ADE-CFS PML absorbing layer",
};

export const MECHANICAL_BC_SHORT_LABELS: Record<MechanicalBoundaryConditionKind, string> = {
  clamped: "Clamped",
  prescribed_displacement: "Dirichlet u",
  prescribed_traction: "Traction t",
  roller_symmetry: "Roller",
  traction_free: "Free",
  periodic: "Periodic",
  lysmer_kuhlemeyer: "Robin LK",
  ade_cfs_pml: "ADE-CFS PML",
};

export const ACOUSTIC_DRIVE_KINDS: readonly AcousticDriveKind[] = [
  "idt_surface_traction",
  "picosecond_laser_strain",
  "harmonic_surface_traction",
];

export const ACOUSTIC_DRIVE_KIND_LABELS: Record<AcousticDriveKind, string> = {
  idt_surface_traction: "IDT Surface Traction (SAW)",
  picosecond_laser_strain: "Picosecond Laser Strain Pulse",
  harmonic_surface_traction: "Harmonic Surface Traction Phasor",
};

export const ACOUSTIC_DRIVE_SHORT_LABELS: Record<AcousticDriveKind, string> = {
  idt_surface_traction: "IDT SAW",
  picosecond_laser_strain: "Laser pulse",
  harmonic_surface_traction: "Harmonic",
};

export const MECHANICAL_FACE_OPTIONS: readonly { readonly value: string; readonly label: string }[] = [
  { value: "z-", label: "z- (Bottom)" },
  { value: "z+", label: "z+ (Top)" },
  { value: "x-", label: "x- (Left)" },
  { value: "x+", label: "x+ (Right)" },
  { value: "y-", label: "y- (Front)" },
  { value: "y+", label: "y+ (Back)" },
  { value: "all", label: "all (All exterior faces)" },
];

export const PERIODIC_PAIR_OPTIONS: readonly { readonly value: string; readonly label: string }[] = [
  { value: "x_faces", label: "X periodic pair (x- ↔ x+)" },
  { value: "y_faces", label: "Y periodic pair (y- ↔ y+)" },
  { value: "z_faces", label: "Z periodic pair (z- ↔ z+)" },
];

/* ── Surface & Periodic Parsers (1:1 with `crates/fullmag-ir/src/mechanics.rs`) ── */

export interface ParsedMechanicalSurfaceSpec {
  readonly owner: string | null;
  readonly faces: readonly [boolean, boolean, boolean, boolean, boolean, boolean];
  readonly allExterior: boolean;
}

const FACE_TOKEN_INDEX: Readonly<Record<string, number>> = {
  "x-": 0, xmin: 0, x_min: 0, left: 0, "-x": 0,
  "x+": 1, xmax: 1, x_max: 1, right: 1, "+x": 1,
  "y-": 2, ymin: 2, y_min: 2, front: 2, "-y": 2,
  "y+": 3, ymax: 3, y_max: 3, back: 3, "+y": 3,
  "z-": 4, zmin: 4, z_min: 4, bottom: 4, "-z": 4,
  "z+": 5, zmax: 5, z_max: 5, top: 5, "+z": 5,
};

const ALL_EXTERIOR_TOKENS = new Set(["all", "outer", "exterior", "boundary"]);

export function parseMechanicalSurfaceSpec(
  raw: string,
): { readonly ok: true; readonly spec: ParsedMechanicalSurfaceSpec } | { readonly ok: false; readonly error: string } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: "Surface selector must not be empty (e.g. 'z-' or 'film:bottom')." };
  }
  let owner: string | null = null;
  let faceSpec = trimmed;
  const colonIdx = trimmed.indexOf(":");
  if (colonIdx >= 0) {
    const ownerPart = trimmed.slice(0, colonIdx).trim();
    const facePart = trimmed.slice(colonIdx + 1).trim();
    if (!ownerPart) {
      return { ok: false, error: `Surface selector '${raw}' has an empty owner prefix before ':'.` };
    }
    if (!facePart) {
      return { ok: false, error: `Surface selector '${raw}' has an empty face selector after ':'.` };
    }
    owner = ownerPart;
    faceSpec = facePart;
  }

  const faces: [boolean, boolean, boolean, boolean, boolean, boolean] = [
    false, false, false, false, false, false,
  ];
  let allExterior = false;
  let tokenCount = 0;

  for (const part of faceSpec.split(/[,;\s]+/)) {
    const tok = part.trim().toLowerCase();
    if (!tok) continue;
    tokenCount += 1;
    if (ALL_EXTERIOR_TOKENS.has(tok)) {
      faces.fill(true);
      allExterior = true;
      continue;
    }
    const idx = FACE_TOKEN_INDEX[tok];
    if (idx === undefined) {
      return {
        ok: false,
        error: `Unrecognized face token '${part.trim()}' in '${raw}'; expected x-/x+/y-/y+/z-/z+ (or left/right/front/back/bottom/top) or all/outer/exterior/boundary.`,
      };
    }
    faces[idx] = true;
  }

  if (tokenCount === 0) {
    return { ok: false, error: `Surface selector '${raw}' contains no valid face tokens.` };
  }
  return { ok: true, spec: { owner, faces, allExterior } };
}

const CANONICAL_PERIODIC_AXIS_MAP: Readonly<Record<string, 0 | 1 | 2>> = {
  x: 0, x_faces: 0, x_pair: 0, periodic_x: 0, "x-x+": 0, "x+x-": 0, "x-:x+": 0, "x+:x-": 0, "x-,x+": 0, "x+,x-": 0, "x-/x+": 0, "x+/x-": 0, xmin_xmax: 0, x_min_x_max: 0,
  y: 1, y_faces: 1, y_pair: 1, periodic_y: 1, "y-y+": 1, "y+y-": 1, "y-:y+": 1, "y+:y-": 1, "y-,y+": 1, "y+,y-": 1, "y-/y+": 1, "y+/y-": 1, ymin_ymax: 1, y_min_y_max: 1,
  z: 2, z_faces: 2, z_pair: 2, periodic_z: 2, "z-z+": 2, "z+z-": 2, "z-:z+": 2, "z+:z-": 2, "z-,z+": 2, "z+,z-": 2, "z-/z+": 2, "z+/z-": 2, zmin_zmax: 2, z_min_z_max: 2,
};

export function parseCanonicalPeriodicAxis(pairId: string): 0 | 1 | 2 | null {
  return CANONICAL_PERIODIC_AXIS_MAP[pairId.trim().toLowerCase()] ?? null;
}

/* ── Safe Scene Extraction & Summaries ── */

function asRec(value: unknown): Record<string, unknown> | null {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function finiteNum(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function readVec3(value: unknown, fallback: readonly [number, number, number]): [number, number, number] {
  if (Array.isArray(value) && value.length >= 3) {
    const a = Number(value[0]);
    const b = Number(value[1]);
    const c = Number(value[2]);
    if (Number.isFinite(a) && Number.isFinite(b) && Number.isFinite(c)) {
      return [a, b, c];
    }
  }
  return [fallback[0], fallback[1], fallback[2]];
}

function readPhasor3x2(
  value: unknown,
  fallback: readonly [readonly [number, number], readonly [number, number], readonly [number, number]],
): [[number, number], [number, number], [number, number]] {
  if (Array.isArray(value) && value.length >= 3) {
    const rows = [0, 1, 2].map((i) => {
      const row = value[i];
      if (Array.isArray(row) && row.length >= 2) {
        const re = Number(row[0]);
        const im = Number(row[1]);
        if (Number.isFinite(re) && Number.isFinite(im)) return [re, im] as [number, number];
      }
      return [fallback[i]![0], fallback[i]![1]] as [number, number];
    });
    return [rows[0]!, rows[1]!, rows[2]!];
  }
  return [
    [fallback[0][0], fallback[0][1]],
    [fallback[1][0], fallback[1][1]],
    [fallback[2][0], fallback[2][1]],
  ];
}

export function normalizeMechanicalBoundaryCondition(
  raw: unknown,
): MechanicalBoundaryConditionIR | null {
  const rec = asRec(raw);
  const kind = typeof rec?.kind === "string" ? rec.kind.trim() : "";
  if (!rec || !kind) return null;
  switch (kind) {
    case "traction_free":
    case "clamped":
    case "roller_symmetry":
    case "lysmer_kuhlemeyer":
      return { kind, surface: typeof rec.surface === "string" ? rec.surface : "" };
    case "prescribed_displacement":
      return {
        kind,
        surface: typeof rec.surface === "string" ? rec.surface : "",
        u: readVec3(rec.u, [0, 0, 0]),
      };
    case "prescribed_traction":
      return {
        kind,
        surface: typeof rec.surface === "string" ? rec.surface : "",
        t: readVec3(rec.t, [0, 0, 0]),
      };
    case "periodic":
      return { kind, pair_id: typeof rec.pair_id === "string" ? rec.pair_id : "" };
    case "ade_cfs_pml":
      return {
        kind,
        faces: Array.isArray(rec.faces)
          ? rec.faces.filter((f): f is string => typeof f === "string")
          : [],
        width_m: finiteNum(rec.width_m, 100e-9),
        target_reflection: finiteNum(rec.target_reflection, 1e-6),
        f0_hz: finiteNum(rec.f0_hz, 5e9),
      };
    default:
      return null;
  }
}

export function normalizeAcousticDrive(raw: unknown): AcousticDriveIR | null {
  const rec = asRec(raw);
  const kind = typeof rec?.kind === "string" ? rec.kind.trim() : "";
  if (!rec || !kind) return null;
  const drive_id = typeof rec.drive_id === "string" ? rec.drive_id : "";
  const object_id = typeof rec.object_id === "string" ? rec.object_id : "";
  const surface = typeof rec.surface === "string" ? rec.surface : "z+";
  switch (kind) {
    case "idt_surface_traction": {
      const env = asRec(rec.envelope);
      return {
        kind,
        drive_id,
        object_id,
        surface,
        center_m: readVec3(rec.center_m, [0, 0, 0]),
        direction: readVec3(rec.direction, [1, 0, 0]),
        pitch_m: finiteNum(rec.pitch_m, 100e-9),
        finger_pairs: Math.max(1, Math.trunc(finiteNum(rec.finger_pairs, 4))),
        metallization_ratio: finiteNum(rec.metallization_ratio, 0.5),
        aperture_m: finiteNum(rec.aperture_m, 500e-9),
        traction_amplitude_pa: readVec3(rec.traction_amplitude_pa, [0, 0, 1e6]),
        frequency_hz: finiteNum(rec.frequency_hz, 5e9),
        phase_rad: finiteNum(rec.phase_rad, 0),
        ...(env && typeof env.kind === "string"
          ? { envelope: structuredClone(env) as TimeEnvelopeIR }
          : {}),
      };
    }
    case "picosecond_laser_strain":
      return {
        kind,
        drive_id,
        object_id,
        surface,
        sigma_peak_pa: finiteNum(rec.sigma_peak_pa, 1e8),
        absorption_depth_m: finiteNum(rec.absorption_depth_m, 20e-9),
        ...(typeof rec.spot_radius_m === "number" && Number.isFinite(rec.spot_radius_m)
          ? { spot_radius_m: rec.spot_radius_m }
          : {}),
        t0_s: finiteNum(rec.t0_s, 10e-12),
        tau_rise_s: finiteNum(rec.tau_rise_s, 1e-12),
        tau_cool_s: finiteNum(rec.tau_cool_s, 50e-12),
      };
    case "harmonic_surface_traction":
      return {
        kind,
        drive_id,
        object_id,
        surface,
        traction_phasor_pa: readPhasor3x2(rec.traction_phasor_pa, [
          [0, 0],
          [0, 0],
          [1e6, 0],
        ]),
      };
    default:
      return null;
  }
}

export function extractSceneMechanicalBcs(
  scene: SceneResource | null | undefined,
): MechanicalBoundaryConditionIR[] {
  if (!Array.isArray(scene?.mechanical_bcs)) return [];
  return scene.mechanical_bcs
    .map(normalizeMechanicalBoundaryCondition)
    .filter((item): item is MechanicalBoundaryConditionIR => item !== null);
}

export function extractSceneAcousticDrives(
  scene: SceneResource | null | undefined,
): AcousticDriveIR[] {
  if (!Array.isArray(scene?.acoustic_drives)) return [];
  return scene.acoustic_drives
    .map(normalizeAcousticDrive)
    .filter((item): item is AcousticDriveIR => item !== null);
}

export function formatMechanicalBcLabel(
  bc: MechanicalBoundaryConditionIR,
  index?: number,
): string {
  const short = MECHANICAL_BC_SHORT_LABELS[bc.kind];
  if (bc.kind === "periodic") {
    return `${short} (${bc.pair_id || "unassigned"})`;
  }
  if (bc.kind === "ade_cfs_pml") {
    return `${short} (${bc.faces.length > 0 ? bc.faces.join(", ") : "no faces"})`;
  }
  const target = bc.surface.trim() || (index !== undefined ? `#${index + 1}` : "surface");
  return `${short} · ${target}`;
}

export function formatMechanicalBcSummary(bc: MechanicalBoundaryConditionIR): string {
  switch (bc.kind) {
    case "clamped":
      return `u = 0 on ${bc.surface}`;
    case "traction_free":
      return `t = 0 on ${bc.surface}`;
    case "roller_symmetry":
      return `u·n = 0 on ${bc.surface}`;
    case "lysmer_kuhlemeyer":
      return `Impedance damper on ${bc.surface}`;
    case "prescribed_displacement":
      return `u = [${bc.u.map((v) => Number(v.toPrecision(3))).join(", ")}] m on ${bc.surface}`;
    case "prescribed_traction":
      return `t = [${bc.t.map((v) => Number(v.toPrecision(3))).join(", ")}] Pa on ${bc.surface}`;
    case "periodic":
      return `Periodic pair '${bc.pair_id}'`;
    case "ade_cfs_pml":
      return `w = ${(bc.width_m * 1e9).toPrecision(3)} nm · R = ${bc.target_reflection.toExponential(1)} · f₀ = ${(bc.f0_hz / 1e9).toPrecision(3)} GHz`;
  }
}

export function formatAcousticDriveSummary(drive: AcousticDriveIR): string {
  switch (drive.kind) {
    case "idt_surface_traction":
      return `${drive.object_id}:${drive.surface} · ${(drive.frequency_hz / 1e9).toPrecision(3)} GHz · ${drive.finger_pairs} pairs`;
    case "picosecond_laser_strain":
      return `${drive.object_id}:${drive.surface} · σ₀ = ${(drive.sigma_peak_pa / 1e6).toPrecision(3)} MPa · τ_rise = ${(drive.tau_rise_s * 1e12).toPrecision(3)} ps`;
    case "harmonic_surface_traction":
      return `${drive.object_id}:${drive.surface} · complex traction phasor`;
  }
}

/* ── Defaults & Unique ID Helpers ── */

export function defaultMechanicalBc(
  kind: MechanicalBoundaryConditionKind = "clamped",
  defaultObjectId?: string | null,
): MechanicalBoundaryConditionIR {
  const defaultSurface = defaultObjectId ? `${defaultObjectId}:z-` : "z-";
  switch (kind) {
    case "clamped":
      return { kind: "clamped", surface: defaultSurface };
    case "traction_free":
      return { kind: "traction_free", surface: defaultObjectId ? `${defaultObjectId}:z+` : "z+" };
    case "prescribed_displacement":
      return { kind: "prescribed_displacement", surface: defaultSurface, u: [0, 0, 0] };
    case "prescribed_traction":
      return {
        kind: "prescribed_traction",
        surface: defaultObjectId ? `${defaultObjectId}:z+` : "z+",
        t: [0, 0, 1e6],
      };
    case "roller_symmetry":
      return { kind: "roller_symmetry", surface: defaultSurface };
    case "periodic":
      return { kind: "periodic", pair_id: "x_faces" };
    case "lysmer_kuhlemeyer":
      return { kind: "lysmer_kuhlemeyer", surface: defaultSurface };
    case "ade_cfs_pml":
      return {
        kind: "ade_cfs_pml",
        faces: [defaultObjectId ? `${defaultObjectId}:x-` : "x-", defaultObjectId ? `${defaultObjectId}:x+` : "x+"],
        width_m: 100e-9,
        target_reflection: 1e-6,
        f0_hz: 5e9,
      };
  }
}

export function suggestUniqueAcousticDriveId(
  existingDrives: readonly AcousticDriveIR[],
  kind: AcousticDriveKind,
): string {
  const existing = new Set(existingDrives.map((d) => d.drive_id));
  const prefix =
    kind === "idt_surface_traction"
      ? "idt-drive"
      : kind === "picosecond_laser_strain"
        ? "laser-drive"
        : "harmonic-drive";
  let idx = 1;
  while (existing.has(`${prefix}-${idx}`)) {
    idx += 1;
  }
  return `${prefix}-${idx}`;
}

export function defaultAcousticDrive(
  kind: AcousticDriveKind = "idt_surface_traction",
  existingDrives: readonly AcousticDriveIR[] = [],
  defaultObjectId = "",
): AcousticDriveIR {
  const drive_id = suggestUniqueAcousticDriveId(existingDrives, kind);
  switch (kind) {
    case "idt_surface_traction":
      return {
        kind: "idt_surface_traction",
        drive_id,
        object_id: defaultObjectId,
        surface: "z+",
        center_m: [0, 0, 0],
        direction: [1, 0, 0],
        pitch_m: 100e-9,
        finger_pairs: 4,
        metallization_ratio: 0.5,
        aperture_m: 500e-9,
        traction_amplitude_pa: [0, 0, 1e6],
        frequency_hz: 5e9,
        phase_rad: 0,
      };
    case "picosecond_laser_strain":
      return {
        kind: "picosecond_laser_strain",
        drive_id,
        object_id: defaultObjectId,
        surface: "z+",
        sigma_peak_pa: 1e8,
        absorption_depth_m: 20e-9,
        t0_s: 10e-12,
        tau_rise_s: 1e-12,
        tau_cool_s: 50e-12,
      };
    case "harmonic_surface_traction":
      return {
        kind: "harmonic_surface_traction",
        drive_id,
        object_id: defaultObjectId,
        surface: "z+",
        traction_phasor_pa: [
          [0, 0],
          [0, 0],
          [1e6, 0],
        ],
      };
  }
}

/* ── Validation (1:1 with `crates/fullmag-ir/src/validation.rs`) ── */

export interface MechanicsValidationContext {
  readonly knownObjectIds: ReadonlySet<string>;
  readonly elasticityObjectIds: ReadonlySet<string>;
  readonly existingBcs?: readonly MechanicalBoundaryConditionIR[];
  readonly editingBcIndex?: number | null;
  readonly existingDrives?: readonly AcousticDriveIR[];
  readonly editingDriveId?: string | null;
}

export function buildMechanicsValidationContext(
  scene: SceneResource | null | undefined,
  extra?: Partial<MechanicsValidationContext>,
): MechanicsValidationContext {
  const knownObjectIds = new Set<string>();
  const elasticityObjectIds = new Set<string>();
  for (const obj of scene?.objects ?? []) {
    if (obj?.id) {
      knownObjectIds.add(obj.id);
      if (
        Array.isArray(obj.physics_stack) &&
        obj.physics_stack.some(
          (entry) =>
            asRec(entry)?.kind === "elasticity" && asRec(entry)?.enabled !== false,
        )
      ) {
        elasticityObjectIds.add(obj.id);
      }
    }
  }
  for (const mod of scene?.elasticity_modules ?? []) {
    const objectId = asRec(mod)?.object_id;
    if (typeof objectId === "string" && objectId.trim()) {
      elasticityObjectIds.add(objectId.trim());
    }
  }
  return {
    knownObjectIds,
    elasticityObjectIds,
    existingBcs: extractSceneMechanicalBcs(scene),
    existingDrives: extractSceneAcousticDrives(scene),
    ...extra,
  };
}

function validateSurfaceRef(
  rawSurface: string,
  ctx: MechanicsValidationContext,
): string | null {
  const parsed = parseMechanicalSurfaceSpec(rawSurface);
  if (!parsed.ok) return parsed.error;
  if (parsed.spec.owner) {
    if (ctx.knownObjectIds.size > 0 && !ctx.knownObjectIds.has(parsed.spec.owner)) {
      return `Surface references unknown object '${parsed.spec.owner}'.`;
    }
    if (
      ctx.elasticityObjectIds.size > 0 &&
      !ctx.elasticityObjectIds.has(parsed.spec.owner)
    ) {
      return `Surface references object '${parsed.spec.owner}' which has no elasticity module.`;
    }
  }
  return null;
}

export function validateMechanicalBoundaryCondition(
  bc: MechanicalBoundaryConditionIR,
  ctx: MechanicsValidationContext,
): string | null {
  switch (bc.kind) {
    case "traction_free":
    case "clamped":
    case "roller_symmetry":
    case "lysmer_kuhlemeyer": {
      const surfaceErr = validateSurfaceRef(bc.surface, ctx);
      if (surfaceErr) return surfaceErr;
      break;
    }
    case "prescribed_displacement": {
      const surfaceErr = validateSurfaceRef(bc.surface, ctx);
      if (surfaceErr) return surfaceErr;
      if (!bc.u.every((v) => typeof v === "number" && Number.isFinite(v))) {
        return "Prescribed displacement u = [ux, uy, uz] must contain finite numbers [m].";
      }
      break;
    }
    case "prescribed_traction": {
      const surfaceErr = validateSurfaceRef(bc.surface, ctx);
      if (surfaceErr) return surfaceErr;
      if (!bc.t.every((v) => typeof v === "number" && Number.isFinite(v))) {
        return "Prescribed traction t = [tx, ty, tz] must contain finite numbers [Pa].";
      }
      break;
    }
    case "periodic": {
      const trimmed = bc.pair_id.trim();
      if (!trimmed) {
        return "Periodic pair_id must not be empty (e.g. x_faces, y_faces, or z_faces).";
      }
      if (parseCanonicalPeriodicAxis(trimmed) === null) {
        return `Periodic pair_id '${trimmed}' is not a canonical axis pair (expected x/y/z, x_faces/y_faces/z_faces, or x-x+/y-y+/z-z+).`;
      }
      const others = (ctx.existingBcs ?? []).filter((_, i) => i !== ctx.editingBcIndex);
      if (
        others.some(
          (other) =>
            other.kind === "periodic" &&
            other.pair_id.trim().toLowerCase() === trimmed.toLowerCase(),
        )
      ) {
        return `Duplicate periodic pair '${trimmed}' is already defined.`;
      }
      break;
    }
    case "ade_cfs_pml": {
      if (!Array.isArray(bc.faces) || bc.faces.length === 0) {
        return "ADE-CFS PML requires at least one valid face selector.";
      }
      for (const face of bc.faces) {
        const faceErr = validateSurfaceRef(face, ctx);
        if (faceErr) return faceErr;
      }
      if (!Number.isFinite(bc.width_m) || bc.width_m <= 0) {
        return "ADE-CFS PML width_m must be finite and > 0 m.";
      }
      if (!Number.isFinite(bc.target_reflection) || bc.target_reflection <= 0 || bc.target_reflection >= 1) {
        return "ADE-CFS PML target_reflection must be strictly between 0 and 1.";
      }
      if (!Number.isFinite(bc.f0_hz) || bc.f0_hz <= 0) {
        return "ADE-CFS PML center frequency f0_hz must be finite and > 0 Hz.";
      }
      break;
    }
  }

  // Check Dirichlet conflicts across existing mechanical BCs (clamped / prescribed_displacement / roller_symmetry)
  if (
    ctx.existingBcs &&
    (bc.kind === "clamped" ||
      bc.kind === "prescribed_displacement" ||
      bc.kind === "roller_symmetry")
  ) {
    const candidateList = [...ctx.existingBcs];
    if (
      ctx.editingBcIndex !== undefined &&
      ctx.editingBcIndex !== null &&
      ctx.editingBcIndex >= 0 &&
      ctx.editingBcIndex < candidateList.length
    ) {
      candidateList[ctx.editingBcIndex] = bc;
    } else {
      candidateList.push(bc);
    }
    const conflict = findDirichletConflict(candidateList);
    if (conflict) return conflict;
  }

  return null;
}

function findDirichletConflict(
  bcs: readonly MechanicalBoundaryConditionIR[],
): string | null {
  const FACE_NAMES = ["x-", "x+", "y-", "y+", "z-", "z+"] as const;
  const COMP_NAMES = ["x", "y", "z"] as const;
  const scoped = new Map<string, [number | null, number | null, number | null]>();

  for (const bc of bcs) {
    if (
      bc.kind !== "clamped" &&
      bc.kind !== "prescribed_displacement" &&
      bc.kind !== "roller_symmetry"
    ) {
      continue;
    }
    const parsed = parseMechanicalSurfaceSpec(bc.surface);
    if (!parsed.ok) continue;
    for (let f = 0; f < 6; f += 1) {
      if (!parsed.spec.faces[f]) continue;
      const scopeKey = `${parsed.spec.owner ?? ""}::${f}`;
      const slot = scoped.get(scopeKey) ?? [null, null, null];
      const comps: readonly [number, number][] =
        bc.kind === "clamped"
          ? [
              [0, 0],
              [1, 0],
              [2, 0],
            ]
          : bc.kind === "prescribed_displacement"
            ? [
                [0, bc.u[0]],
                [1, bc.u[1]],
                [2, bc.u[2]],
              ]
            : [[Math.floor(f / 2), 0]];
      for (const [comp, val] of comps) {
        const prev = slot[comp];
        if (prev !== null) {
          const tol = 1e-12 * Math.max(Math.abs(val), Math.abs(prev)) + 1e-24;
          if (Math.abs(val - prev) > tol) {
            const scopeLabel = parsed.spec.owner
              ? `${parsed.spec.owner}:${FACE_NAMES[f]}`
              : FACE_NAMES[f]!;
            return `Conflicting Dirichlet boundary condition on '${scopeLabel}' for component u_${COMP_NAMES[comp]} (${prev.toExponential(3)} m vs ${val.toExponential(3)} m).`;
          }
        } else {
          slot[comp] = val;
        }
      }
      scoped.set(scopeKey, slot);
    }
  }
  return null;
}

export function validateTimeEnvelope(envelope: TimeEnvelopeIR): string | null {
  switch (envelope.kind) {
    case "constant":
      return Number.isFinite(envelope.value)
        ? null
        : "Constant envelope value must be finite.";
    case "sinusoidal":
      if (!Number.isFinite(envelope.amplitude)) return "Envelope amplitude must be finite.";
      if (!Number.isFinite(envelope.frequency_hz) || envelope.frequency_hz < 0) {
        return "Envelope frequency_hz must be finite and >= 0 Hz.";
      }
      if (!Number.isFinite(envelope.phase_rad)) return "Envelope phase_rad must be finite.";
      if (!Number.isFinite(envelope.offset)) return "Envelope offset must be finite.";
      return null;
    case "pulse":
      if (!Number.isFinite(envelope.amplitude)) return "Pulse envelope amplitude must be finite.";
      if (!Number.isFinite(envelope.t_on_s) || !Number.isFinite(envelope.t_off_s)) {
        return "Pulse envelope t_on_s and t_off_s must be finite.";
      }
      if (envelope.t_off_s <= envelope.t_on_s) {
        return "Pulse envelope requires t_off_s > t_on_s.";
      }
      return null;
    case "sinc":
      if (!Number.isFinite(envelope.amplitude)) return "Sinc envelope amplitude must be finite.";
      if (!Number.isFinite(envelope.center_s)) return "Sinc envelope center_s must be finite.";
      if (!Number.isFinite(envelope.bandwidth_hz) || envelope.bandwidth_hz <= 0) {
        return "Sinc envelope bandwidth_hz must be finite and > 0 Hz.";
      }
      if (!Number.isFinite(envelope.offset)) return "Sinc envelope offset must be finite.";
      return null;
    case "piecewise_linear":
      if (!Array.isArray(envelope.points) || envelope.points.length < 2) {
        return "Piecewise linear envelope requires at least 2 time samples.";
      }
      for (const [index, sample] of envelope.points.entries()) {
        if (!Number.isFinite(sample.time_s) || !Number.isFinite(sample.value)) {
          return "Each sample requires a finite time in seconds and a finite multiplier.";
        }
        if (index && sample.time_s <= envelope.points[index - 1].time_s) {
          return "Envelope sample times must be strictly increasing.";
        }
      }
      return null;
    case "tabulated":
      if (!envelope.artifact_ref?.trim()) return "Tabulated envelope requires a non-empty artifact_ref.";
      if (!["linear", "previous"].includes(envelope.interpolation ?? "linear")) {
        return "Choose linear or previous interpolation.";
      }
      if (!["error", "hold", "zero"].includes(envelope.extrapolation ?? "error")) {
        return "Choose error, hold or zero extrapolation.";
      }
      if (envelope.bandwidth_hz != null &&
          (!Number.isFinite(envelope.bandwidth_hz) || envelope.bandwidth_hz <= 0)) {
        return "Tabulated envelope bandwidth must be finite and positive in Hz.";
      }
      return null;
  }
}

export function validateAcousticDrive(
  drive: AcousticDriveIR,
  ctx: MechanicsValidationContext,
): string | null {
  const trimmedId = drive.drive_id.trim();
  if (!trimmedId) {
    return "Acoustic drive ID (drive_id) must not be empty.";
  }
  const duplicate = (ctx.existingDrives ?? []).some(
    (other) => other.drive_id === trimmedId && other.drive_id !== ctx.editingDriveId,
  );
  if (duplicate) {
    return `Acoustic drive ID '${trimmedId}' already exists.`;
  }
  const trimmedObj = drive.object_id.trim();
  if (!trimmedObj) {
    return "Acoustic drive must target an object (object_id).";
  }
  if (ctx.knownObjectIds.size > 0 && !ctx.knownObjectIds.has(trimmedObj)) {
    return `Acoustic drive references unknown object '${trimmedObj}'.`;
  }
  const surfaceCheck = parseMechanicalSurfaceSpec(drive.surface);
  if (!surfaceCheck.ok) {
    return `Acoustic drive surface invalid: ${surfaceCheck.error}`;
  }

  switch (drive.kind) {
    case "idt_surface_traction": {
      if (!drive.center_m.every((v) => Number.isFinite(v))) {
        return "IDT center_m must contain finite coordinates [m].";
      }
      const dirNorm = Math.hypot(drive.direction[0], drive.direction[1], drive.direction[2]);
      if (!drive.direction.every((v) => Number.isFinite(v)) || dirNorm <= 1e-12) {
        return "IDT propagation direction must be a finite non-zero vector.";
      }
      if (!Number.isFinite(drive.pitch_m) || drive.pitch_m <= 0) {
        return "IDT pitch_m must be finite and > 0 m.";
      }
      if (!Number.isInteger(drive.finger_pairs) || drive.finger_pairs < 1) {
        return "IDT finger_pairs must be an integer >= 1.";
      }
      if (
        !Number.isFinite(drive.metallization_ratio) ||
        drive.metallization_ratio <= 0 ||
        drive.metallization_ratio >= 1
      ) {
        return "IDT metallization_ratio must be strictly between 0 and 1.";
      }
      if (!Number.isFinite(drive.aperture_m) || drive.aperture_m <= 0) {
        return "IDT aperture_m must be finite and > 0 m.";
      }
      if (!drive.traction_amplitude_pa.every((v) => Number.isFinite(v))) {
        return "IDT traction_amplitude_pa must contain finite values [Pa].";
      }
      if (!Number.isFinite(drive.frequency_hz) || drive.frequency_hz < 0) {
        return "IDT frequency_hz must be finite and >= 0 Hz.";
      }
      if (!Number.isFinite(drive.phase_rad)) {
        return "IDT phase_rad must be finite.";
      }
      if (drive.envelope) {
        const envErr = validateTimeEnvelope(drive.envelope);
        if (envErr) return envErr;
      }
      return null;
    }
    case "picosecond_laser_strain": {
      if (!Number.isFinite(drive.sigma_peak_pa)) {
        return "Laser sigma_peak_pa must be finite [Pa].";
      }
      if (!Number.isFinite(drive.absorption_depth_m) || drive.absorption_depth_m <= 0) {
        return "Laser absorption_depth_m must be finite and > 0 m.";
      }
      if (
        drive.spot_radius_m !== undefined &&
        (!Number.isFinite(drive.spot_radius_m) || drive.spot_radius_m <= 0)
      ) {
        return "Laser spot_radius_m must be finite and > 0 m when specified.";
      }
      if (!Number.isFinite(drive.t0_s)) {
        return "Laser pulse center t0_s must be finite [s].";
      }
      if (!Number.isFinite(drive.tau_rise_s) || drive.tau_rise_s <= 0) {
        return "Laser tau_rise_s must be finite and > 0 s.";
      }
      if (!Number.isFinite(drive.tau_cool_s) || drive.tau_cool_s <= 0) {
        return "Laser tau_cool_s must be finite and > 0 s.";
      }
      return null;
    }
    case "harmonic_surface_traction": {
      if (
        drive.traction_phasor_pa.length !== 3 ||
        drive.traction_phasor_pa.some(
          (pair) =>
            pair.length !== 2 || !Number.isFinite(pair[0]) || !Number.isFinite(pair[1]),
        )
      ) {
        return "Harmonic traction_phasor_pa must contain 3 finite [Re, Im] pairs [Pa].";
      }
      return null;
    }
  }
}

/* ── Atomic Scene `merge_patch` Builders ── */

export function serializeMechanicalBcToJson(bc: MechanicalBoundaryConditionIR): JsonObject {
  return JSON.parse(JSON.stringify(bc)) as JsonObject;
}

export function serializeAcousticDriveToJson(drive: AcousticDriveIR): JsonObject {
  return JSON.parse(JSON.stringify(drive)) as JsonObject;
}

export function buildUpsertMechanicalBcMergePatch(
  existingBcs: readonly MechanicalBoundaryConditionIR[],
  nextBc: MechanicalBoundaryConditionIR,
  index: number | null,
): { readonly mergePatch: JsonObject; readonly nextBcs: MechanicalBoundaryConditionIR[]; readonly nextIndex: number } {
  const nextBcs = [...existingBcs];
  let nextIndex: number;
  if (index !== null && index >= 0 && index < nextBcs.length) {
    nextBcs[index] = nextBc;
    nextIndex = index;
  } else {
    nextBcs.push(nextBc);
    nextIndex = nextBcs.length - 1;
  }
  return {
    mergePatch: {
      mechanical_bcs: nextBcs.map(serializeMechanicalBcToJson) as JsonValue,
    },
    nextBcs,
    nextIndex,
  };
}

export function buildDeleteMechanicalBcMergePatch(
  existingBcs: readonly MechanicalBoundaryConditionIR[],
  index: number,
): { readonly mergePatch: JsonObject; readonly nextBcs: MechanicalBoundaryConditionIR[] } {
  const nextBcs = existingBcs.filter((_, i) => i !== index);
  return {
    mergePatch: {
      mechanical_bcs: nextBcs.map(serializeMechanicalBcToJson) as JsonValue,
    },
    nextBcs,
  };
}

export function buildUpsertAcousticDriveMergePatch(
  existingDrives: readonly AcousticDriveIR[],
  nextDrive: AcousticDriveIR,
  previousDriveId: string | null,
): { readonly mergePatch: JsonObject; readonly nextDrives: AcousticDriveIR[] } {
  const matchId = previousDriveId ?? nextDrive.drive_id;
  const idx = existingDrives.findIndex((d) => d.drive_id === matchId);
  const nextDrives = [...existingDrives];
  if (idx >= 0) {
    nextDrives[idx] = nextDrive;
  } else {
    nextDrives.push(nextDrive);
  }
  return {
    mergePatch: {
      acoustic_drives: nextDrives.map(serializeAcousticDriveToJson) as JsonValue,
    },
    nextDrives,
  };
}

export function buildDeleteAcousticDriveMergePatch(
  existingDrives: readonly AcousticDriveIR[],
  driveId: string,
): { readonly mergePatch: JsonObject; readonly nextDrives: AcousticDriveIR[] } {
  const nextDrives = existingDrives.filter((d) => d.drive_id !== driveId);
  return {
    mergePatch: {
      acoustic_drives: nextDrives.map(serializeAcousticDriveToJson) as JsonValue,
    },
    nextDrives,
  };
}
