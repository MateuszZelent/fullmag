import type {
  JsonObject,
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
  MaterialMechanicalDamping,
  MaterialResource,
  SceneResource,
} from "@/kernel/api/apiTypes";
import {
  type CurvilinearNormalMode,
  parseCurvilinearVectorField,
  serializeCurvilinearVectorFieldToSceneField,
  type SurfaceNormalPolarity,
  type SurfaceNormalSource,
  type VectorFunctionFrame,
} from "../curvilinearNormalField";
import {
  defaultVoigt21FromSymmetry,
  type Matrix3x3,
  normalizeElasticKinematics,
  normalizeFiniteStrainConstitutiveModel,
  resolveMaterialClass,
  resolveMaterialMechanicalDamping,
  VOIGT21_DIAGONAL_INDICES,
} from "@/shared/domain/material/materialLibrary";
import {
  defaultPermittivityUpper6,
  defaultPiezoelectricEVoigt,
  findScenePiezoelectricModule,
  parseCrystalRotationSo3,
  parsePermittivityUpper6,
  parsePiezoEVoigt3x6,
} from "@/shared/domain/physics/piezoelectricPresets";
import {
  isElasticSolidRole,
  isMagneticRole,
} from "@/shared/domain/physics/objectMagneticModel";

import {
  ELECTRON_GAMMA_PER_G,
  MU0_SI,
  normalizeVector3,
  type SceneObjectItem as SceneObject,
  vectorNorm,
} from "../../../panels/model-roots/SpecInspectorHost";
import { normalizeMaterialRef } from "../../../panels/ObjectMaterialPanelModel";
import type {
  RevisionConflictState,
  UnifiedObjectMaterialDraft,
} from "./materialDraftTypes";
import {
  asRecord,
  computeEffectiveC11Pa,
  computeEffectivePoissonRatioForDraft,
  computeLongitudinalWaveSpeedMetersPerSec,
  draftToMaterialMechanicalDamping,
  draftToStiffness6x6,
  finiteNumberOrNull,
  firstFiniteNumber,
  normalizeAnisotropyReference,
  normalizeElasticSymmetry,
  normalizeMagnetoelasticKind,
  patchDraftFromMechanicalDamping,
  resolveDraftMaterialClass,
  resolveMaterialPropertiesFromDraft,
  validateBornCubicStability,
  validateDraftBornStability,
  validateDraftCrystalOrientation,
  validateDraftFiniteStrainCompatibility,
  validateDraftMechanicalDamping,
  validateDraftPiezoelectricModule,
  validateDraftShapeNormal,
  youngsAndPoissonFromLame,
} from "./materialMechanicsHelpers";
import {
  buildCanonicalElasticityModuleIR,
  buildCanonicalMagnetoelasticModuleIR,
  buildCanonicalPiezoelectricModuleIR,
  buildConstitutiveMergePatch,
} from "./materialMechanicsIrBuilders";
import {
  type BuiltInReferenceMaterial,
  REFERENCE_MATERIALS_CATALOG,
} from "./materialReferenceCatalog";

export {
  buildCanonicalElasticityModuleIR,
  buildCanonicalMagnetoelasticModuleIR,
  buildCanonicalPiezoelectricModuleIR,
  buildConstitutiveMergePatch,
  type BuiltInReferenceMaterial,
  computeEffectiveC11Pa,
  computeEffectivePoissonRatioForDraft,
  computeLongitudinalWaveSpeedMetersPerSec,
  draftToMaterialMechanicalDamping,
  draftToStiffness6x6,
  patchDraftFromMechanicalDamping,
  REFERENCE_MATERIALS_CATALOG,
  resolveDraftMaterialClass,
  resolveMaterialPropertiesFromDraft,
  type RevisionConflictState,
  type UnifiedObjectMaterialDraft,
  validateBornCubicStability,
  validateDraftBornStability,
  validateDraftCrystalOrientation,
  validateDraftFiniteStrainCompatibility,
  validateDraftMechanicalDamping,
  validateDraftPiezoelectricModule,
  validateDraftShapeNormal,
};

/* ── Pure Magnetic Physics & Validation Helpers (Exported for Unit Tests) ── */

export function computeExchangeLengthMeters(ms: number, aex: number): number | null {
  if (!Number.isFinite(ms) || !Number.isFinite(aex) || ms <= 0 || aex <= 0) {
    return null;
  }
  return Math.sqrt((2 * aex) / (MU0_SI * ms * ms));
}

export function computeAnisotropyFieldTesla(
  ms: number | null | undefined,
  ku1: number,
  ku2 = 0,
): number | null {
  if (
    typeof ms !== "number" ||
    !Number.isFinite(ms) ||
    ms <= 0 ||
    !Number.isFinite(ku1) ||
    !Number.isFinite(ku2)
  ) {
    return null;
  }
  return (2 * (ku1 + 2 * ku2)) / ms;
}

export function formatAnisotropyFieldReadout(draft: {
  uniaxialEnabled: boolean;
  msSet: boolean;
  ms: number;
  ku1: number;
  ku2?: number;
}): string {
  const bkTesla = draft.msSet
    ? computeAnisotropyFieldTesla(draft.ms, draft.ku1, draft.ku2 ?? 0)
    : null;
  if (bkTesla === null) {
    return "Requires active Ms > 0";
  }
  return `${Number(bkTesla.toPrecision(4))} T (${(bkTesla * 1e3).toFixed(1)} mT)`;
}

export function classifyUniaxialAnisotropyRegime(
  ku1: number,
  ku2: number,
): { label: string; coneAngleDeg: number | null } {
  if (!Number.isFinite(ku1) || !Number.isFinite(ku2)) {
    return { label: "Isotropic", coneAngleDeg: null };
  }
  if (Math.abs(ku1) < 1e-12 && Math.abs(ku2) < 1e-12) {
    return { label: "Isotropic (Ku1 = Ku2 = 0)", coneAngleDeg: null };
  }
  if (ku2 < 0) {
    const cosSq = -ku1 / (2 * ku2);
    if (cosSq > 0 && cosSq < 1) {
      const deg = (Math.acos(Math.sqrt(cosSq)) * 180) / Math.PI;
      return {
        label: `Easy cone (\u03b8 = ${deg.toFixed(1)}\u00b0)`,
        coneAngleDeg: deg,
      };
    }
  }
  const boundarySum = ku1 + ku2;
  if (boundarySum > 1e-12) {
    return { label: "Easy axis", coneAngleDeg: null };
  }
  if (boundarySum < -1e-12) {
    return { label: "Easy plane", coneAngleDeg: null };
  }
  return { label: "Degenerate (Ku1 + Ku2 = 0)", coneAngleDeg: null };
}

export function buildUniaxialInteractionPayload(draft: {
  uniaxialEnabled: boolean;
  ku1: number;
  ku2: number;
  uniaxialAxis: readonly [number, number, number];
  uniaxialAxisMode?: CurvilinearNormalMode;
  uniaxialAxisPolarity?: SurfaceNormalPolarity;
  uniaxialAxisSource?: SurfaceNormalSource;
  uniaxialAxisExprX?: string;
  uniaxialAxisExprY?: string;
  uniaxialAxisExprZ?: string;
  uniaxialAxisFrame?: VectorFunctionFrame;
  uniaxialAxisFunctionMeta?: JsonObject | null;
  uniaxialAxisSampledField?: JsonObject | null;
}): {
  enabled: boolean;
  present: boolean;
  params: {
    ku1: number;
    ku2: number;
    axis: [number, number, number];
    axis_field?: JsonObject;
  };
} {
  const axis = normalizeVector3(draft.uniaxialAxis, [0, 0, 1]);
  const axisField =
    draft.uniaxialAxisMode && draft.uniaxialAxisMode !== "uniform"
      ? serializeCurvilinearVectorFieldToSceneField({
          mode: draft.uniaxialAxisMode,
          uniform: axis,
          polarity: draft.uniaxialAxisPolarity ?? "outward",
          source: draft.uniaxialAxisSource ?? "auto",
          exprX: draft.uniaxialAxisExprX ?? "x",
          exprY: draft.uniaxialAxisExprY ?? "y",
          exprZ: draft.uniaxialAxisExprZ ?? "z",
          frame: draft.uniaxialAxisFrame ?? "object",
          preservedFunctionMeta: draft.uniaxialAxisFunctionMeta ?? null,
          preservedSampledField: draft.uniaxialAxisSampledField ?? null,
        })
      : null;
  const hasNonZeroConstants = Math.abs(draft.ku1) > 0 || Math.abs(draft.ku2) > 0;
  return {
    enabled: draft.uniaxialEnabled,
    present: draft.uniaxialEnabled || hasNonZeroConstants || axisField !== null,
    params: {
      ku1: draft.ku1,
      ku2: draft.ku2,
      axis,
      ...(axisField ? { axis_field: axisField } : {}),
    },
  };
}

export function orthogonalizeAxisGramSchmidt(
  c1: readonly [number, number, number],
  c2: readonly [number, number, number],
): [number, number, number] {
  const u1 = normalizeVector3(c1, [1, 0, 0]);
  const dot = c2[0] * u1[0] + c2[1] * u1[1] + c2[2] * u1[2];
  const proj: [number, number, number] = [
    c2[0] - dot * u1[0],
    c2[1] - dot * u1[1],
    c2[2] - dot * u1[2],
  ];
  if (vectorNorm(proj) < 1e-9) {
    const candidate: [number, number, number] =
      Math.abs(u1[0]) < 0.9 ? [1, 0, 0] : [0, 1, 0];
    const altDot =
      candidate[0] * u1[0] + candidate[1] * u1[1] + candidate[2] * u1[2];
    return normalizeVector3([
      candidate[0] - altDot * u1[0],
      candidate[1] - altDot * u1[1],
      candidate[2] - altDot * u1[2],
    ]);
  }
  return normalizeVector3(proj, [0, 1, 0]);
}

/* ── Draft Hydration & Formatting Helpers ── */

function readInteractionEntry(
  sceneObj: SceneObject | undefined,
  kind: string,
): { enabled: boolean; params: Record<string, unknown> } | null {
  const stack = sceneObj?.physics_stack;
  if (!Array.isArray(stack)) return null;
  let matched: Record<string, unknown> | null = null;
  for (const raw of stack) {
    if (!raw || typeof raw !== "object") continue;
    const rec = raw as Record<string, unknown>;
    if (String(rec.kind ?? "").trim().toLowerCase() === kind) {
      matched = rec;
    }
  }
  if (!matched) return null;
  const params =
    matched.params && typeof matched.params === "object" && !Array.isArray(matched.params)
      ? (matched.params as Record<string, unknown>)
      : matched;
  return {
    enabled: matched.enabled !== false,
    params,
  };
}

function readVec3(
  value: unknown,
  fallback: readonly [number, number, number],
): [number, number, number] {
  if (
    Array.isArray(value) &&
    value.length >= 3 &&
    value.every((c) => typeof c === "number" && Number.isFinite(c))
  ) {
    return [value[0] as number, value[1] as number, value[2] as number];
  }
  return [fallback[0], fallback[1], fallback[2]];
}

export function suggestNewMaterialId(
  seedName: string,
  existingIds: ReadonlySet<string>,
): string {
  const slug = seedName
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
  const base = `mat:${slug || "custom-material"}`;
  if (!existingIds.has(base)) return base;
  let suffix = 2;
  while (existingIds.has(`${base}-${suffix}`)) {
    suffix += 1;
  }
  return `${base}-${suffix}`;
}

function readCurrentTransportSigma(
  scene: SceneResource | null | undefined,
  objectId: string,
): number | null {
  if (!objectId || !Array.isArray(scene?.current_transports)) return null;
  for (const entry of scene.current_transports) {
    const rec = asRecord(entry);
    if (!rec) continue;
    if (Array.isArray(rec.materials)) {
      for (const assignment of rec.materials) {
        const assignRec = asRecord(assignment);
        const regionRec = asRecord(assignRec?.region);
        const matRec = asRecord(assignRec?.material);
        if (regionRec?.object_id === objectId && !regionRec.region_id) {
          const sigma = finiteNumberOrNull(matRec?.sigma_Spm);
          if (sigma !== null && sigma >= 0) return sigma;
        }
      }
    }
    if (Array.isArray(rec.domain)) {
      const matchesDomain = rec.domain.some((d) => asRecord(d)?.object_id === objectId);
      const cond = finiteNumberOrNull(rec.conductivity_s_per_m);
      if (matchesDomain && cond !== null && cond >= 0) return cond;
    }
  }
  return null;
}

function readSpinTorqueLandeG(
  scene: SceneResource | null | undefined,
  objectId: string,
): number | null {
  if (!objectId || !Array.isArray(scene?.spin_torques)) return null;
  for (const entry of scene.spin_torques) {
    const rec = asRecord(entry);
    const targetRec = asRecord(rec?.target);
    if (targetRec?.object_id === objectId) {
      const g = finiteNumberOrNull(rec?.lande_g);
      if (g !== null && g > 0) return g;
    }
  }
  return null;
}

export function buildBaselineMaterialDraft(
  objectId: string,
  fallbackLabel: string,
  scene: SceneResource | null | undefined,
  authoritativeMaterial?: MaterialResource | null,
  authoritativeUniaxial?: {
    present: boolean;
    enabled: boolean;
    params: Record<string, unknown>;
    scene_revision: number;
  } | null,
): UnifiedObjectMaterialDraft {
  const sceneObj = scene?.objects?.find((o) => o.id === objectId);
  const role = sceneObj?.role?.trim().toLowerCase() ?? "magnet";
  const isElasticSolidBody = isElasticSolidRole(role);
  const isMagneticBody = isMagneticRole(role);
  const matId = normalizeMaterialRef(sceneObj?.material_ref ?? "");
  const sceneMat = matId ? scene?.materials?.find((m) => m.id === matId) : undefined;
  const sceneRevision = scene?.revision ?? 0;
  const preferAuthoritativeMat =
    Boolean(authoritativeMaterial) &&
    authoritativeMaterial?.id === matId &&
    (authoritativeMaterial.scene_revision >= sceneRevision || !sceneMat);
  const sceneProps = (sceneMat?.properties ?? {}) as Record<string, unknown>;
  const authProps = preferAuthoritativeMat
    ? asRecord(authoritativeMaterial?.properties)
    : null;
  const props: Record<string, unknown> = authProps
    ? { ...sceneProps, ...authProps }
    : sceneProps;

  const existingIds = new Set((scene?.materials ?? []).map((m) => m.id));
  const objectDisplayName = sceneObj?.name?.trim() || fallbackLabel || objectId || "Object";
  const defaultNewId = suggestNewMaterialId(objectDisplayName, existingIds);

  const sharedWithObjects = matId
    ? (scene?.objects ?? [])
        .filter((o) => normalizeMaterialRef(o.material_ref ?? "") === matId)
        .map((o) => o.name?.trim() || o.id)
    : [];

  const stackUniaxial = readInteractionEntry(sceneObj, "uniaxial_anisotropy");
  const useAuthUniaxial =
    Boolean(authoritativeUniaxial) &&
    ((authoritativeUniaxial?.scene_revision ?? 0) >= sceneRevision || !stackUniaxial) &&
    (authoritativeUniaxial?.present || !stackUniaxial);
  const uniaxial =
    useAuthUniaxial && authoritativeUniaxial
      ? authoritativeUniaxial.present
        ? {
            enabled: authoritativeUniaxial.enabled,
            params: authoritativeUniaxial.params,
          }
        : null
      : stackUniaxial;
  const cubic = readInteractionEntry(sceneObj, "cubic_anisotropy");
  const stackElasticity = readInteractionEntry(sceneObj, "elasticity");
  const stackMagneto = readInteractionEntry(sceneObj, "magnetoelastic");

  // Hydration priority 1: canonical scene.elasticity_modules & scene.magnetoelastic_modules
  const canonicalElModule =
    (scene?.elasticity_modules ?? [])
      .map(asRecord)
      .find((m) => m?.object_id === objectId) ?? null;
  const canonicalElStiffness = asRecord(canonicalElModule?.stiffness);
  const canonicalElDamping = asRecord(canonicalElModule?.damping);
  const canonicalMelModule =
    (scene?.magnetoelastic_modules ?? [])
      .map(asRecord)
      .find((m) => m?.object_id === objectId) ?? null;
  const canonicalMelLaw = asRecord(canonicalMelModule?.law);

  // Hydration priority 3: legacy visualization_hint.material_constitutive
  const studyRec = asRecord(scene?.study);
  const constitutiveMap = asRecord(asRecord(studyRec?.visualization_hint)?.material_constitutive);
  const matConstitutive =
    (matId ? asRecord(constitutiveMap?.[matId]) : null) ??
    (objectId ? asRecord(constitutiveMap?.[objectId]) : null) ??
    asRecord(asRecord(sceneObj?.visualization_hint)?.material_constitutive);
  const matMagneto = asRecord(matConstitutive?.magnetoelastic) ?? asRecord(props.magnetoelastic);

  const solverGammaStr = asRecord(studyRec?.solver)?.gamma;
  const parsedSolverGamma =
    typeof solverGammaStr === "string" && solverGammaStr.trim().length > 0
      ? Number(solverGammaStr)
      : Number.NaN;
  const solverGamma =
    Number.isFinite(parsedSolverGamma) && parsedSolverGamma > 0 ? parsedSolverGamma : null;
  const transportSigma = readCurrentTransportSigma(scene, objectId);
  const torqueLandeG = readSpinTorqueLandeG(scene, objectId);

  const explicitLandeG = firstFiniteNumber(
    [matConstitutive?.lande_g, props.lande_g, torqueLandeG],
    (n) => n > 0,
  );
  const explicitGamma = firstFiniteNumber(
    [matConstitutive?.gamma, props.gamma, solverGamma],
    (n) => n > 0,
  );
  const gamma = explicitGamma ?? (explicitLandeG ?? 2.1) * ELECTRON_GAMMA_PER_G;
  const landeG = explicitLandeG ?? gamma / ELECTRON_GAMMA_PER_G;

  const sigma =
    firstFiniteNumber(
      [
        matConstitutive?.conductivity,
        matConstitutive?.sigma,
        props.conductivity,
        props.sigma,
        transportSigma,
      ],
      (n) => n >= 0,
    ) ?? (isElasticSolidBody ? 0 : 6.25e6);

  const density =
    firstFiniteNumber(
      [
        canonicalElModule?.density_kg_m3,
        props.density_kg_m3,
        matConstitutive?.density,
        props.density,
      ],
      (n) => n > 0,
    ) ?? (isElasticSolidBody ? 7080 : 8700);

  const elasticSymmetry: MaterialElasticSymmetry =
    normalizeElasticSymmetry(canonicalElStiffness?.symmetry) ??
    normalizeElasticSymmetry(props.elastic_symmetry) ??
    "cubic";

  const lameRecovered = youngsAndPoissonFromLame(
    finiteNumberOrNull(canonicalElStiffness?.lambda_pa),
    finiteNumberOrNull(canonicalElStiffness?.mu_pa),
  );
  const youngsModulusPa =
    firstFiniteNumber([lameRecovered?.E, props.youngs_modulus_pa], (n) => n > 0) ??
    (isElasticSolidBody ? 73e9 : 200e9);
  const poissonsRatio =
    firstFiniteNumber([lameRecovered?.nu, props.poissons_ratio], (n) => n > -1 && n < 0.5) ??
    (isElasticSolidBody ? 0.17 : 0.3);

  const c11 =
    firstFiniteNumber(
      [
        canonicalElStiffness?.c11_pa,
        props.c11_pa,
        matMagneto?.c11,
        props.c11,
        stackMagneto?.params.c11,
      ],
      (n) => n > 0,
    ) ?? (isElasticSolidBody ? 285.7e9 : 210e9);
  const c12 =
    firstFiniteNumber([
      canonicalElStiffness?.c12_pa,
      props.c12_pa,
      matMagneto?.c12,
      props.c12,
      stackMagneto?.params.c12,
    ]) ?? (isElasticSolidBody ? 114.9e9 : 130e9);
  const c44 =
    firstFiniteNumber(
      [
        canonicalElStiffness?.c44_pa,
        props.c44_pa,
        matMagneto?.c44,
        props.c44,
        stackMagneto?.params.c44,
      ],
      (n) => n > 0,
    ) ?? (isElasticSolidBody ? 90.2e9 : 80e9);
  const c13 = firstFiniteNumber([canonicalElStiffness?.c13_pa, props.c13_pa]) ?? 75e9;
  const c33 =
    firstFiniteNumber([canonicalElStiffness?.c33_pa, props.c33_pa], (n) => n > 0) ?? 245e9;
  const c14 = firstFiniteNumber([canonicalElStiffness?.c14_pa, props.c14_pa]) ?? 9e9;
  const c22 =
    firstFiniteNumber([canonicalElStiffness?.c22_pa, props.c22_pa], (n) => n > 0) ?? c11;
  const c23 = firstFiniteNumber([canonicalElStiffness?.c23_pa, props.c23_pa]) ?? c12;
  const c55 =
    firstFiniteNumber([canonicalElStiffness?.c55_pa, props.c55_pa], (n) => n > 0) ?? c44;
  const c66 =
    firstFiniteNumber([canonicalElStiffness?.c66_pa, props.c66_pa], (n) => n > 0) ?? c44;

  const parseVoigt21 = (raw: unknown): number[] | null =>
    Array.isArray(raw) &&
    raw.length === 21 &&
    raw.every((v) => typeof v === "number" && Number.isFinite(v))
      ? [...(raw as number[])]
      : null;

  const voigt21Pa =
    parseVoigt21(canonicalElStiffness?.upper_triangle_pa) ??
    parseVoigt21(props.voigt_21_pa) ??
    defaultVoigt21FromSymmetry({
      elastic_symmetry: elasticSymmetry,
      youngs_modulus_pa: youngsModulusPa,
      poissons_ratio: poissonsRatio,
      c11_pa: c11,
      c12_pa: c12,
      c44_pa: c44,
      c13_pa: c13,
      c33_pa: c33,
      c14_pa: c14,
      c22_pa: c22,
      c23_pa: c23,
      c55_pa: c55,
      c66_pa: c66,
    });

  const parseMatrix3x3 = (raw: unknown): Matrix3x3 | null =>
    Array.isArray(raw) &&
    raw.length === 3 &&
    raw.every(
      (row) =>
        Array.isArray(row) &&
        row.length === 3 &&
        row.every((v) => typeof v === "number" && Number.isFinite(v)),
    )
      ? [
          [raw[0][0] as number, raw[0][1] as number, raw[0][2] as number],
          [raw[1][0] as number, raw[1][1] as number, raw[1][2] as number],
          [raw[2][0] as number, raw[2][1] as number, raw[2][2] as number],
        ]
      : null;

  const crystalRotationSo3 =
    parseMatrix3x3(canonicalElModule?.crystal_rotation_so3) ??
    parseMatrix3x3(props.crystal_rotation_so3) ??
    null;

  const defaultVisc21 = (() => {
    const arr = new Array<number>(21).fill(0);
    for (const idx of VOIGT21_DIAGONAL_INDICES) arr[idx] = 1e-3;
    return arr;
  })();

  const propsDamping = resolveMaterialMechanicalDamping(
    props as unknown as Parameters<typeof resolveMaterialMechanicalDamping>[0],
  );
  let mechanicalDampingKind: MaterialMechanicalDamping["kind"] = propsDamping.kind;
  let mechanicalDampingEta =
    propsDamping.kind === "mass_proportional" || propsDamping.kind === "combined"
      ? propsDamping.eta_m_per_s
      : 0;
  let kelvinVoigtMode: "fq" | "voigt21" =
    propsDamping.kind === "kelvin_voigt" && Array.isArray(propsDamping.viscosity_voigt_pa_s)
      ? "voigt21"
      : "fq";
  let kelvinVoigtFqL =
    propsDamping.kind === "kelvin_voigt" && typeof propsDamping.fq_longitudinal_hz === "number"
      ? propsDamping.fq_longitudinal_hz
      : 1e13;
  let kelvinVoigtFqT =
    propsDamping.kind === "kelvin_voigt" && typeof propsDamping.fq_transverse_hz === "number"
      ? propsDamping.fq_transverse_hz
      : 1e13;
  let kelvinVoigtPaS: number[] =
    (propsDamping.kind === "kelvin_voigt" && parseVoigt21(propsDamping.viscosity_voigt_pa_s)) ||
    (propsDamping.kind === "combined" && parseVoigt21(propsDamping.viscosity_voigt_pa_s)) ||
    defaultVisc21;
  let rayleighAlphaR = propsDamping.kind === "rayleigh" ? propsDamping.alpha_r_per_s : 0;
  let rayleighBetaR = propsDamping.kind === "rayleigh" ? propsDamping.beta_r_s : 0;

  if (canonicalElDamping && typeof canonicalElDamping.kind === "string") {
    switch (canonicalElDamping.kind) {
      case "none":
        mechanicalDampingKind = "none";
        mechanicalDampingEta = 0;
        break;
      case "mass_proportional": {
        const eta = finiteNumberOrNull(canonicalElDamping.eta_m_per_s) ?? 0;
        mechanicalDampingKind = eta > 0 ? "mass_proportional" : "none";
        mechanicalDampingEta = eta;
        break;
      }
      case "kelvin_voigt": {
        mechanicalDampingKind = "kelvin_voigt";
        const visc = parseVoigt21(canonicalElDamping.viscosity_voigt_pa_s);
        if (visc) kelvinVoigtPaS = visc;
        // Preserve fQ mode if the catalog material asset carries fQ parameters
        if (
          propsDamping.kind === "kelvin_voigt" &&
          propsDamping.fq_longitudinal_hz != null &&
          propsDamping.fq_transverse_hz != null
        ) {
          kelvinVoigtMode = "fq";
          kelvinVoigtFqL = propsDamping.fq_longitudinal_hz;
          kelvinVoigtFqT = propsDamping.fq_transverse_hz;
        } else {
          kelvinVoigtMode = "voigt21";
        }
        break;
      }
      case "rayleigh":
        mechanicalDampingKind = "rayleigh";
        rayleighAlphaR = finiteNumberOrNull(canonicalElDamping.alpha_r_per_s) ?? 0;
        rayleighBetaR = finiteNumberOrNull(canonicalElDamping.beta_r_s) ?? 0;
        break;
      case "combined": {
        mechanicalDampingKind = "combined";
        mechanicalDampingEta = finiteNumberOrNull(canonicalElDamping.eta_m_per_s) ?? 0;
        const visc = parseVoigt21(canonicalElDamping.viscosity_voigt_pa_s);
        if (visc) kelvinVoigtPaS = visc;
        break;
      }
    }
  }

  const canonicalPiezoModule = findScenePiezoelectricModule(scene, objectId);
  const elasticKinematics = normalizeElasticKinematics(canonicalElModule?.kinematics);
  const finiteStrainConstitutiveModel = normalizeFiniteStrainConstitutiveModel(
    canonicalElModule?.constitutive_model,
  );
  const piezoelectricEnabled = Boolean(canonicalPiezoModule);
  const piezoEVoigtCPerM2 =
    parsePiezoEVoigt3x6(canonicalPiezoModule?.e_voigt_c_per_m2) ??
    defaultPiezoelectricEVoigt();
  const piezoEpsilonSUpperFPerM =
    parsePermittivityUpper6(canonicalPiezoModule?.epsilon_s_upper_f_per_m) ??
    defaultPermittivityUpper6();
  const piezoFreeChargeDensityCPerM3 =
    finiteNumberOrNull(canonicalPiezoModule?.free_charge_density_c_per_m3) ?? 0;
  const piezoCrystalRotationSo3 =
    parseCrystalRotationSo3(canonicalPiezoModule?.crystal_rotation_so3) ?? null;

  const magnetoelasticEnabled = isMagneticBody
    ? Boolean(canonicalMelModule) ||
      (typeof matMagneto?.enabled === "boolean"
        ? matMagneto.enabled
        : typeof props.magnetoelastic_enabled === "boolean"
          ? props.magnetoelastic_enabled
          : Boolean(stackMagneto?.enabled))
    : false;

  const elasticityEnabled =
    isElasticSolidBody ||
    Boolean(canonicalElModule) ||
    Boolean(stackElasticity?.enabled) ||
    magnetoelasticEnabled;

  const magnetoelasticKind: MaterialMagnetoelasticKind =
    normalizeMagnetoelasticKind(canonicalMelLaw?.kind) ??
    normalizeMagnetoelasticKind(props.magnetoelastic_kind) ??
    "cubic";

  const lambdaS = firstFiniteNumber([canonicalMelLaw?.lambda_s, props.lambda_s]) ?? 1.0e-6;
  const lambda100 = firstFiniteNumber([props.lambda_100, matMagneto?.lambda_100]) ?? 0;
  const lambda111 = firstFiniteNumber([props.lambda_111, matMagneto?.lambda_111]) ?? 0;
  const magnetoelasticB1Input = finiteNumberOrNull(props.lambda_100) !== null
    ? "lambda100"
    : "b1";
  const magnetoelasticB2Input = finiteNumberOrNull(props.lambda_111) !== null
    ? "lambda111"
    : "b2";
  const b1 =
    firstFiniteNumber([
      canonicalMelLaw?.b1,
      canonicalMelLaw?.b1_pa,
      props.b1_j_m3,
      matMagneto?.b1,
      props.b1,
      stackMagneto?.params.b1,
    ]) ?? -12.5e6;
  const b2 =
    firstFiniteNumber([
      canonicalMelLaw?.b2,
      canonicalMelLaw?.b2_pa,
      props.b2_j_m3,
      matMagneto?.b2,
      props.b2,
      stackMagneto?.params.b2,
    ]) ?? -4.3e6;
  const b3 = firstFiniteNumber([canonicalMelLaw?.b3_pa, props.b3_j_m3]) ?? 0;
  const b4 = firstFiniteNumber([canonicalMelLaw?.b4_pa, props.b4_j_m3]) ?? 0;

  const anisotropyReference: MaterialAnisotropyReference =
    normalizeAnisotropyReference(canonicalMelModule?.anisotropy_reference) ??
    normalizeAnisotropyReference(props.anisotropy_reference) ??
    "stress_free";

  const includeLatticeRotation =
    typeof canonicalMelModule?.include_lattice_rotation === "boolean"
      ? canonicalMelModule.include_lattice_rotation
      : typeof stackMagneto?.params.include_lattice_rotation === "boolean"
        ? stackMagneto.params.include_lattice_rotation
        : typeof props.include_lattice_rotation === "boolean"
          ? props.include_lattice_rotation
          : true;

  const includeBarnettGyromagnetic =
    typeof canonicalMelModule?.include_barnett_gyromagnetic === "boolean"
      ? canonicalMelModule.include_barnett_gyromagnetic
      : typeof stackMagneto?.params.include_barnett_gyromagnetic === "boolean"
        ? stackMagneto.params.include_barnett_gyromagnetic
        : false;

  const includeShapeRotation =
    typeof canonicalMelModule?.include_shape_rotation === "boolean"
      ? canonicalMelModule.include_shape_rotation
      : typeof stackMagneto?.params.include_shape_rotation === "boolean"
        ? stackMagneto.params.include_shape_rotation
        : false;

  const shapeNormal = readVec3(
    canonicalMelModule?.shape_normal ?? stackMagneto?.params.shape_normal,
    [0, 0, 1],
  );

  const materialClass: MaterialClass = isElasticSolidBody
    ? "elastic_solid"
    : resolveMaterialClass(
        preferAuthoritativeMat && authoritativeMaterial ? authoritativeMaterial : sceneMat,
      );

  const ku1 = firstFiniteNumber([uniaxial?.params.ku1, props.Ku1]) ?? 0;
  const ku2 = firstFiniteNumber([uniaxial?.params.ku2, props.Ku2]) ?? 0;
  const kc1 = firstFiniteNumber([cubic?.params.kc1, props.Kc1]) ?? 0;
  const kc2 = firstFiniteNumber([cubic?.params.kc2, props.Kc2]) ?? 0;
  const kc3 = firstFiniteNumber([cubic?.params.kc3, props.Kc3]) ?? 0;

  const hasAssignedMaterial = Boolean(sceneMat || (preferAuthoritativeMat && authoritativeMaterial));
  const explicitMs = finiteNumberOrNull(props.Ms);
  const explicitAex = finiteNumberOrNull(props.Aex);
  const explicitAPerp = firstFiniteNumber(
    [props.A_perp, props.exchange_stiffness_perp, props.aex_perp],
    (n) => n >= 0,
  );
  const explicitTc = firstFiniteNumber(
    [props.Tc, props.curie_temperature, props.tc],
    (n) => n > 0,
  );
  const explicitDind = finiteNumberOrNull(props.Dind);
  const explicitDbulk = finiteNumberOrNull(props.Dbulk);

  const msSet = hasAssignedMaterial ? explicitMs !== null && explicitMs > 0 : isMagneticBody;
  const aexSet = hasAssignedMaterial ? explicitAex !== null && explicitAex >= 0 : isMagneticBody;
  const aPerpSet = explicitAPerp !== null;
  const tcSet = explicitTc !== null;
  const dindSet = explicitDind !== null;
  const dbulkSet = explicitDbulk !== null;

  const resolvedMatName =
    (preferAuthoritativeMat ? authoritativeMaterial?.name : undefined)?.trim() ||
    sceneMat?.name?.trim() ||
    matId ||
    `Material (${objectDisplayName})`;

  const wholeObjectAxisAssignment = Array.isArray(sceneObj?.material_parameter_fields)
    ? sceneObj.material_parameter_fields.find(
        (entry) => !entry.region_id && entry.parameter === "anisotropy_axis",
      )
    : undefined;
  const parsedUniaxialAxis = parseCurvilinearVectorField(
    uniaxial?.params.axis_field ?? wholeObjectAxisAssignment?.value,
    uniaxial?.params.axis,
    [0, 0, 1],
  );

  return {
    objectId,
    objectName: objectDisplayName,
    exists: Boolean(sceneObj),
    isMagneticBody,
    isElasticSolidBody,
    materialClass,
    materialId: matId,
    newMaterialId: defaultNewId,
    materialName: resolvedMatName,
    pendingNewMaterial: false,
    sharedWithObjects,
    msSet,
    ms: explicitMs !== null && explicitMs > 0 ? explicitMs : isMagneticBody ? 8.0e5 : 0,
    aexSet,
    aex: explicitAex !== null && explicitAex >= 0 ? explicitAex : isMagneticBody ? 13e-12 : 0,
    aPerpSet,
    aPerp: explicitAPerp ?? (explicitAex !== null && explicitAex > 0 ? explicitAex * 0.1 : 1.0e-12),
    tcSet,
    tc: explicitTc ?? 61,
    alpha: finiteNumberOrNull(props.alpha) ?? (isElasticSolidBody ? 0 : 0.008),
    gamma,
    landeG,
    uniaxialEnabled: Boolean(
      uniaxial ? uniaxial.enabled : Math.abs(ku1) > 0 || Math.abs(ku2) > 0,
    ),
    ku1,
    ku2,
    uniaxialAxisMode: parsedUniaxialAxis.mode,
    uniaxialAxis: parsedUniaxialAxis.uniform,
    uniaxialAxisPolarity: parsedUniaxialAxis.polarity,
    uniaxialAxisSource: parsedUniaxialAxis.source,
    uniaxialAxisExprX: parsedUniaxialAxis.exprX,
    uniaxialAxisExprY: parsedUniaxialAxis.exprY,
    uniaxialAxisExprZ: parsedUniaxialAxis.exprZ,
    uniaxialAxisFrame: parsedUniaxialAxis.frame,
    uniaxialAxisFunctionMeta: parsedUniaxialAxis.preservedFunctionMeta,
    uniaxialAxisSampledField: parsedUniaxialAxis.preservedSampledField,
    cubicEnabled: Boolean(cubic ? cubic.enabled : Math.abs(kc1) > 0 || Math.abs(kc2) > 0),
    kc1,
    kc2,
    kc3,
    cubicAxis1: readVec3(cubic?.params.axis1 ?? cubic?.params.c1, [1, 0, 0]),
    cubicAxis2: readVec3(cubic?.params.axis2 ?? cubic?.params.c2, [0, 1, 0]),
    dindSet,
    dind: explicitDind ?? 0,
    dbulkSet,
    dbulk: explicitDbulk ?? 0,
    sigma,
    density,
    elasticityEnabled,
    elasticSymmetry,
    youngsModulusPa,
    poissonsRatio,
    c11,
    c12,
    c44,
    c13,
    c33,
    c14,
    c22,
    c23,
    c55,
    c66,
    voigt21Pa,
    crystalRotationSo3,
    mechanicalDampingKind,
    mechanicalDampingEta,
    kelvinVoigtMode,
    kelvinVoigtFqL,
    kelvinVoigtFqT,
    kelvinVoigtPaS,
    rayleighAlphaR,
    rayleighBetaR,
    elasticKinematics,
    finiteStrainConstitutiveModel,
    piezoelectricEnabled,
    piezoEVoigtCPerM2,
    piezoEpsilonSUpperFPerM,
    piezoFreeChargeDensityCPerM3,
    piezoCrystalRotationSo3,
    magnetoelasticEnabled,
    magnetoelasticKind,
    magnetoelasticB1Input,
    magnetoelasticB2Input,
    lambdaS,
    lambda100,
    lambda111,
    b1,
    b2,
    b3,
    b4,
    anisotropyReference,
    includeLatticeRotation,
    includeBarnettGyromagnetic,
    includeShapeRotation,
    shapeNormal,
    activateRequiredPhysics: false,
  };
}

export {
  errorMessage,
  formatReferencesSummary,
  isRevisionConflictError,
} from "./materialDraftTypes";
