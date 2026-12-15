import type {
  MaterialAnisotropyReference,
  MaterialClass,
  MaterialElasticSymmetry,
  MaterialMagnetoelasticKind,
  MaterialMechanicalDamping,
} from "@/kernel/api/apiTypes";
import type {
  ElasticKinematicsKind,
  FiniteStrainConstitutiveModelKind,
  Matrix3x3,
} from "@/shared/domain/material/elasticMath";
import type {
  PermittivityUpper6,
  PiezoEVoigt3x6,
} from "@/shared/domain/physics/piezoelectricPresets";

import type { MaterialAssignmentAfterCreateError } from "../../../panels/ObjectMaterialPanelModel";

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
  alpha: number;
  gamma: number;
  landeG: number;
  // Uniaxial anisotropy (with P0 Ku2!)
  uniaxialEnabled: boolean;
  ku1: number;
  ku2: number;
  uniaxialAxis: readonly [number, number, number];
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

export interface RevisionConflictState {
  readonly message: string;
  readonly conflictedRevision: number | null;
  readonly pendingAssignmentError: MaterialAssignmentAfterCreateError | null;
}
