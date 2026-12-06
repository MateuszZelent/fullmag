import type { MaterialClass, SceneResource } from "@/kernel/api/apiTypes";
import {
  analyzeCrystalRotationSo3,
  ELASTIC_SYMMETRY_LABELS,
  formatMechanicalDampingSummary,
  isNearIncompressiblePoisson,
  resolveMaterialClass,
} from "@/shared/domain/material/materialLibrary";
import {
  isElasticSolidRole,
  isMagneticRole,
} from "@/shared/domain/physics/objectMagneticModel";

import { MU0_SI } from "../../../panels/model-roots/SpecInspectorHost";
import type {
  InspectorActionContext,
  InspectorFact,
  InspectorNotice,
} from "../../../template";
import type { PhysicsActivationError } from "./materialPhysicsAutoActivation";
import type { SessionMaterialOption } from "./materialSections";
import {
  classifyUniaxialAnisotropyRegime,
  computeEffectivePoissonRatioForDraft,
  computeExchangeLengthMeters,
  computeLongitudinalWaveSpeedMetersPerSec,
  draftToMaterialMechanicalDamping,
  type RevisionConflictState,
  type UnifiedObjectMaterialDraft,
} from "./materialShared";

export function isMaterialClassCompatibleWithObjectRole(
  materialClass: MaterialClass,
  targetRole: string | null | undefined,
): boolean {
  if (!targetRole) return true;
  if (isElasticSolidRole(targetRole)) return materialClass === "elastic_solid";
  if (isMagneticRole(targetRole)) return materialClass !== "elastic_solid";
  return materialClass === "ferromagnet";
}

export function buildSessionMaterialOptions(
  materials: SceneResource["materials"],
  options?: {
    readonly targetRole?: string | null;
    readonly activeMaterialId?: string | null;
  },
): readonly SessionMaterialOption[] {
  const targetRole = options?.targetRole;
  const activeMaterialId = options?.activeMaterialId ?? null;
  return (materials ?? [])
    .filter((mat) => {
      if (activeMaterialId && mat.id === activeMaterialId) return true;
      return isMaterialClassCompatibleWithObjectRole(
        resolveMaterialClass(mat),
        targetRole,
      );
    })
    .map((mat) => {
      const matClass = resolveMaterialClass(mat);
      const props = (mat.properties ?? {}) as Record<string, unknown>;
      const subtitle =
        matClass === "elastic_solid"
          ? `${typeof props.density_kg_m3 === "number" ? `\u03c1 = ${props.density_kg_m3} kg/m\u00b3` : "Elastic Solid"}${
              typeof props.elastic_symmetry === "string" &&
              props.elastic_symmetry in ELASTIC_SYMMETRY_LABELS
                ? ` \u00b7 ${ELASTIC_SYMMETRY_LABELS[props.elastic_symmetry as keyof typeof ELASTIC_SYMMETRY_LABELS]}`
                : ""
            }`
          : typeof props.Ms === "number"
            ? `Ms = ${(props.Ms / 1e3).toFixed(0)} kA/m \u00b7 \u03b1 = ${props.alpha}`
            : `\u03b1 = ${props.alpha ?? 0}`;
      return {
        id: mat.id,
        label: mat.name || mat.id,
        subtitle,
      };
    });
}

export function buildMaterialHeaderFacts(
  draft: UnifiedObjectMaterialDraft,
): readonly InspectorFact[] {
  if (draft.isElasticSolidBody) {
    const primaryModulusPa =
      draft.elasticSymmetry === "isotropic"
        ? draft.youngsModulusPa
        : draft.elasticSymmetry === "anisotropic"
          ? (draft.voigt21Pa?.[0] ?? Number.NaN)
          : draft.c11;
    const vL = computeLongitudinalWaveSpeedMetersPerSec(draft);
    const hasCustomRotation =
      draft.crystalRotationSo3 != null &&
      !analyzeCrystalRotationSo3(draft.crystalRotationSo3).isIdentity;
    const activeDamping = draftToMaterialMechanicalDamping(draft);
    const hasActiveDamping =
      activeDamping.kind !== "none" &&
      !(activeDamping.kind === "mass_proportional" && activeDamping.eta_m_per_s <= 0);
    const facts: InspectorFact[] = [
      {
        id: "density",
        label: "Density \u03c1",
        value:
          Number.isFinite(draft.density) && draft.density > 0
            ? `${draft.density} kg/m\u00b3`
            : null,
      },
      {
        id: "symmetry",
        label: "Symmetry",
        value: ELASTIC_SYMMETRY_LABELS[draft.elasticSymmetry],
      },
      {
        id: "stiffness",
        label:
          draft.elasticSymmetry === "isotropic"
            ? "Young's E"
            : draft.elasticSymmetry === "anisotropic"
              ? "C\u2081\u2081 (Voigt)"
              : "Stiffness C\u2081\u2081",
        value:
          Number.isFinite(primaryModulusPa) && primaryModulusPa > 0
            ? `${Number((primaryModulusPa / 1e9).toPrecision(4))} GPa`
            : null,
      },
      {
        id: "vl",
        label: "Wave speed v_L",
        value: vL !== null ? `${Math.round(vL)} m/s` : null,
        tone: "info",
      },
    ];
    if (hasCustomRotation) {
      facts.push({
        id: "orientation",
        label: "Orientation",
        value: "Rotated SO(3)",
        tone: "info",
      });
    }
    if (hasActiveDamping) {
      facts.push({
        id: "damping",
        label: "Damping",
        value: formatMechanicalDampingSummary(activeDamping),
      });
    }
    const nuEff = computeEffectivePoissonRatioForDraft(draft);
    if (isNearIncompressiblePoisson(nuEff)) {
      facts.push({
        id: "taylor-hood",
        label: "Mixed u–p",
        value: `Taylor-Hood P2/P1 (ν_eff = ${nuEff!.toFixed(4)})`,
        tone: "info",
      });
    }
    if (draft.elasticKinematics === "green_lagrange") {
      facts.push({
        id: "finite-strain",
        label: "Kinematics",
        value:
          draft.finiteStrainConstitutiveModel === "neo_hookean"
            ? "Green–Lagrange · Neo-Hookean"
            : "Green–Lagrange · SVK",
        tone: "info",
      });
    }
    if (draft.piezoelectricEnabled) {
      facts.push({
        id: "piezoelectric",
        label: "Piezoelectric",
        value: "IEEE 176 (FP64)",
        tone: "info",
      });
    }
    return facts;
  }

  const lex =
    draft.msSet && draft.aexSet ? computeExchangeLengthMeters(draft.ms, draft.aex) : null;
  const nuEffMag =
    draft.elasticityEnabled || draft.magnetoelasticEnabled
      ? computeEffectivePoissonRatioForDraft(draft)
      : null;
  return [
    {
      id: "bsat",
      label: "\u03bc\u2080Ms",
      value:
        draft.msSet && draft.ms > 0 ? `${((MU0_SI * draft.ms) * 1e3).toFixed(0)} mT` : null,
    },
    {
      id: "lex",
      label: "Exchange l_ex",
      value: lex !== null ? `${(lex * 1e9).toFixed(2)} nm` : null,
      tone: "info",
    },
    {
      id: "alpha",
      label: "Damping \u03b1",
      value: draft.isMagneticBody ? String(Number(draft.alpha.toPrecision(4))) : null,
    },
    {
      id: "ku",
      label: "Anisotropy",
      value: draft.uniaxialEnabled
        ? classifyUniaxialAnisotropyRegime(draft.ku1, draft.ku2).label
        : null,
    },
    ...(isNearIncompressiblePoisson(nuEffMag)
      ? [
          {
            id: "taylor-hood",
            label: "Mixed u–p",
            value: `Taylor-Hood P2/P1 (ν_eff = ${nuEffMag!.toFixed(4)})`,
            tone: "info" as const,
          },
        ]
      : []),
    ...((draft.elasticityEnabled || draft.magnetoelasticEnabled) &&
    draft.elasticKinematics === "green_lagrange"
      ? [
          {
            id: "finite-strain",
            label: "Kinematics",
            value:
              draft.finiteStrainConstitutiveModel === "neo_hookean"
                ? "Green–Lagrange · Neo-Hookean"
                : "Green–Lagrange · SVK",
            tone: "info" as const,
          },
        ]
      : []),
    ...((draft.elasticityEnabled || draft.magnetoelasticEnabled) && draft.piezoelectricEnabled
      ? [
          {
            id: "piezoelectric",
            label: "Piezoelectric",
            value: "IEEE 176 (FP64)",
            tone: "info" as const,
          },
        ]
      : []),
  ];
}

export interface BuildMaterialHeaderNoticesParams {
  readonly draft: UnifiedObjectMaterialDraft;
  readonly baseline: UnifiedObjectMaterialDraft;
  readonly sceneRevision: number | null | undefined;
  readonly activationErrors: readonly PhysicsActivationError[];
  readonly conflictState: RevisionConflictState | null;
  readonly onRetryFailedAssignment: (
    ctx: InspectorActionContext<UnifiedObjectMaterialDraft>,
  ) => Promise<void>;
  readonly onRefreshAndRebase: () => void;
  readonly onDuplicateAndUnlink: (
    ctx: InspectorActionContext<UnifiedObjectMaterialDraft>,
  ) => Promise<void>;
}

export function buildMaterialHeaderNotices({
  draft,
  baseline,
  sceneRevision,
  activationErrors,
  conflictState,
  onRetryFailedAssignment,
  onRefreshAndRebase,
  onDuplicateAndUnlink,
}: BuildMaterialHeaderNoticesParams): readonly InspectorNotice<UnifiedObjectMaterialDraft>[] {
  const list: InspectorNotice<UnifiedObjectMaterialDraft>[] = [];
  if (activationErrors.length > 0) {
    list.push({
      id: "material-physics-activation-errors",
      tone: "err",
      title: "Material saved, but physics module activation failed",
      text: activationErrors.map((item) => `${item.label}: ${item.message}`).join(" \u00b7 "),
    });
  }
  if (conflictState) {
    list.push({
      id: "material-revision-conflict",
      tone: "err",
      title: "Scene revision conflict (HTTP 409)",
      text: `${conflictState.message} Refresh and rebase onto the latest scene revision (${sceneRevision ?? "current"}) to apply your staged edits safely.`,
      quickFix: conflictState.pendingAssignmentError
        ? {
            label: "Retry Assignment",
            onApply: (ctx) => onRetryFailedAssignment(ctx),
          }
        : {
            label: "Refresh & Rebase",
            onApply: () => onRefreshAndRebase(),
          },
    });
  }
  if (draft.sharedWithObjects.length > 1 && !draft.pendingNewMaterial && draft.materialId) {
    list.push({
      id: "shared-material-guard",
      tone: "warn",
      title: `Shared across ${draft.sharedWithObjects.length} objects`,
      text: `Editing "${draft.materialName}" updates constants on: ${draft.sharedWithObjects.join(", ")}. Duplicate and unlink to isolate this object.`,
      quickFix: {
        label: "Duplicate & Unlink",
        onApply: (ctx) => onDuplicateAndUnlink(ctx),
      },
    });
  }
  if (!draft.materialId && !draft.pendingNewMaterial) {
    list.push({
      id: "material-unassigned",
      tone: "info",
      title: baseline.materialId ? "Material will be unassigned on Apply" : "No material bound yet",
      text: baseline.materialId
        ? "Click Apply to clear material_ref on this object, or click Create Custom / Assign from Library to create a new material."
        : "Pick a reference material from the library or click Apply to create and bind a dedicated material.",
    });
  }
  return list;
}
