import type {
  JsonObject,
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
  MaterialMechanicalDamping,
  MaterialReferenceResource,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import { MaterialAssignmentAfterCreateError } from "../../../panels/ObjectMaterialPanelModel";
import type {
  CurvilinearNormalMode,
  SurfaceNormalPolarity,
  SurfaceNormalSource,
  VectorFunctionFrame,
} from "../curvilinearNormalField";
import type {
  ElasticKinematicsKind,
  FiniteStrainConstitutiveModelKind,
  Matrix3x3,
} from "@/shared/domain/material/elasticMath";
import type {
  PermittivityUpper6,
  PiezoEVoigt3x6,
} from "@/shared/domain/physics/piezoelectricPresets";

/* ── Unified Material Draft Model ── */

export interface UnifiedObjectMaterialDraft {
  objectId: string;
  objectName: string;
  exists: boolean;
  isMagneticBody: boolean;
  isElasticSolidBody: boolean;
  materialClass: MaterialClass;
  materialId: string | null;
  newMaterialId: string;
  materialName: string;
  pendingNewMaterial: boolean;
  sharedWithObjects: readonly string[];
  // Intrinsic magnetic & LLG (with nullable presence flags)
  msSet: boolean;
  ms: number;
  aexSet: boolean;
  aex: number;
  aPerpSet: boolean;
  aPerp: number;
  tcSet: boolean;
  tc: number;
  alpha: number;
  gamma: number;
  landeG: number;
  // Uniaxial anisotropy (with P0 Ku2 & curvilinear axis fields)
  uniaxialEnabled: boolean;
  ku1: number;
  ku2: number;
  uniaxialAxisMode: CurvilinearNormalMode;
  uniaxialAxis: readonly [number, number, number];
  uniaxialAxisPolarity: SurfaceNormalPolarity;
  uniaxialAxisSource: SurfaceNormalSource;
  uniaxialAxisExprX: string;
  uniaxialAxisExprY: string;
  uniaxialAxisExprZ: string;
  uniaxialAxisFrame: VectorFunctionFrame;
  uniaxialAxisFunctionMeta: JsonObject | null;
  uniaxialAxisSampledField: JsonObject | null;
  // Cubic anisotropy
  cubicEnabled: boolean;
  kc1: number;
  kc2: number;
  kc3: number;
  cubicAxis1: readonly [number, number, number];
  cubicAxis2: readonly [number, number, number];
  // Chiral DMI (with explicit 0 vs unset null presence flags)
  dindSet: boolean;
  dind: number;
  dbulkSet: boolean;
  dbulk: number;
  // Electrical, mechanical & magnetoelastic (all 7 symmetries + SO(3) + 5 damping models)
  sigma: number;
  density: number;
  elasticityEnabled: boolean;
  elasticSymmetry: MaterialElasticSymmetry;
  youngsModulusPa: number;
  poissonsRatio: number;
  c11: number;
  c12: number;
  c44: number;
  c13: number;
  c33: number;
  c14: number;
  c22: number;
  c23: number;
  c55: number;
  c66: number;
  voigt21Pa: readonly number[];
  crystalRotationSo3: Matrix3x3 | null;
  mechanicalDampingKind: MaterialMechanicalDamping["kind"];
  mechanicalDampingEta: number;
  kelvinVoigtMode: "fq" | "voigt21";
  kelvinVoigtFqL: number;
  kelvinVoigtFqT: number;
  kelvinVoigtPaS: readonly number[];
  rayleighAlphaR: number;
  rayleighBetaR: number;
  elasticKinematics: ElasticKinematicsKind;
  finiteStrainConstitutiveModel: FiniteStrainConstitutiveModelKind;
  // Piezoelectricity (v2.2 ObjectPiezoelectricModuleIR)
  piezoelectricEnabled: boolean;
  piezoEVoigtCPerM2: PiezoEVoigt3x6;
  piezoEpsilonSUpperFPerM: PermittivityUpper6;
  piezoFreeChargeDensityCPerM3: number;
  piezoCrystalRotationSo3: Matrix3x3 | null;
  magnetoelasticEnabled: boolean;
  magnetoelasticKind: MaterialMagnetoelasticKind;
  magnetoelasticB1Input: "b1" | "lambda100";
  magnetoelasticB2Input: "b2" | "lambda111";
  lambdaS: number;
  lambda100: number;
  lambda111: number;
  b1: number;
  b2: number;
  b3: number;
  b4: number;
  anisotropyReference: MaterialAnisotropyReference;
  includeLatticeRotation: boolean;
  includeBarnettGyromagnetic: boolean;
  includeShapeRotation: boolean;
  shapeNormal: readonly [number, number, number];
  // Explicit opt-in physics module activation on Apply (default false, ADR 0086)
  activateRequiredPhysics: boolean;
}

export function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message.trim();
  }
  return "Material authoring request failed.";
}

export function isRevisionConflictError(error: unknown): boolean {
  if (error instanceof MaterialAssignmentAfterCreateError) {
    return isRevisionConflictError(error.cause);
  }
  if (error instanceof ControlRoomApiError && error.status === 409) {
    return true;
  }
  if (
    Boolean(error) &&
    typeof error === "object" &&
    (error as { status?: unknown }).status === 409
  ) {
    return true;
  }
  return /revision_conflict|revision mismatch|\b409\b/i.test(errorMessage(error));
}

export function formatReferencesSummary(
  references: readonly MaterialReferenceResource[] | null | undefined,
): string {
  if (!references || references.length === 0) return "None";
  return references
    .map(
      (ref) =>
        [ref.label, ref.citation, ref.url]
          .filter((part): part is string => typeof part === "string" && part.trim().length > 0)
          .join(" \u2014 ") || "Reference",
    )
    .join("; ");
}

export interface RevisionConflictState {
  readonly message: string;
  readonly conflictedRevision: number | null;
  readonly pendingAssignmentError: MaterialAssignmentAfterCreateError | null;
}
