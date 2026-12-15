"use client";

import type { JsonObject } from "@/kernel/api/apiTypes";

import {
  DMI_UNITS,
  EXCHANGE_UNITS,
  normalizeVector3,
  vectorNorm,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorRowSpec } from "../../../template";
import {
  CURVILINEAR_MODE_OPTIONS,
  formatCurvilinearSampledSummary,
  serializeCurvilinearVectorFieldToSceneField,
  SURFACE_NORMAL_POLARITY_OPTIONS,
  SURFACE_NORMAL_SOURCE_OPTIONS,
  VECTOR_FUNCTION_FRAME_OPTIONS,
} from "../curvilinearNormalField";
import type { PhysicsModuleDraft } from "./physicsShared";

export function buildExchangeAndDmiRows(): InspectorRowSpec<PhysicsModuleDraft>[] {
  return [
    /* Exchange */
    {
      type: "readonly",
      label: "Stiffness source",
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "exchange" && d.scopeKind === "global",
      format: () =>
        "Numeric A_ex is owned by each object's assigned material; this switch gates global exchange assembly.",
    },
    {
      key: "aex",
      type: "quantity",
      label: "Material exchange stiffness",
      symbol: (
        <>
          A<sub>ex</sub>
        </>
      ),
      units: EXCHANGE_UNITS,
      defaultDisplayUnit: "pJ/m",
      min: 0,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "exchange" && d.scopeKind === "object",
      disabledReason: (d: PhysicsModuleDraft) =>
        !d.hasAssignedMaterial
          ? "Assign a material on Object Material before editing A_ex."
          : null,
    },
    /* Interfacial DMI */
    {
      key: "dind",
      type: "quantity",
      label: "Interfacial DMI constant",
      symbol: (
        <>
          D<sub>ind</sub>
        </>
      ),
      units: DMI_UNITS,
      defaultDisplayUnit: "mJ/m\u00b2",
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "interfacial_dmi",
    },
    {
      key: "interfaceNormalMode",
      type: "segmented",
      label: "Interface normal field",
      symbol: <>{"n\u0302(r)"}</>,
      structural: true,
      options: CURVILINEAR_MODE_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "interfacial_dmi",
      hint: "Choose a uniform axis, local curvilinear surface normal, or analytic vector function (normalized automatically).",
    },
    {
      key: "interfaceNormal",
      type: "vector3",
      label: "Symmetry-breaking interface normal",
      symbol: <>{"n\u0302"}</>,
      axisPresets: true,
      normalizeAction: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "uniform",
      validate: (vec: readonly [number, number, number]) =>
        vectorNorm(vec) < 1e-12 ? "Interface normal must be non-zero." : null,
    },
    {
      key: "interfaceNormalPolarity",
      type: "segmented",
      label: "Normal polarity",
      options: SURFACE_NORMAL_POLARITY_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "surface_normal",
    },
    {
      key: "interfaceNormalSource",
      type: "select",
      label: "Normal geometry source",
      options: SURFACE_NORMAL_SOURCE_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "surface_normal",
      hint: "Resolves local unit normal n\u0302(r). Prefer curved shells, tubes, or caps; singular solid centers fail closed.",
    },
    {
      key: "interfaceNormalFrame",
      type: "segmented",
      label: "Expression coordinate frame",
      options: VECTOR_FUNCTION_FRAME_OPTIONS,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "vector_function",
    },
    {
      key: "interfaceNormalExprX",
      type: "expression",
      label: "Normal component X",
      symbol: (
        <>
          n<sub>x</sub>
        </>
      ),
      placeholder: "x",
      allowedVariables: ["x", "y", "z"],
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "vector_function",
      validate: (v: string) =>
        v.trim().length === 0 ? "Expression for n_x is required." : null,
    },
    {
      key: "interfaceNormalExprY",
      type: "expression",
      label: "Normal component Y",
      symbol: (
        <>
          n<sub>y</sub>
        </>
      ),
      placeholder: "y",
      allowedVariables: ["x", "y", "z"],
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "vector_function",
      validate: (v: string) =>
        v.trim().length === 0 ? "Expression for n_y is required." : null,
    },
    {
      key: "interfaceNormalExprZ",
      type: "expression",
      label: "Normal component Z",
      symbol: (
        <>
          n<sub>z</sub>
        </>
      ),
      placeholder: "z",
      allowedVariables: ["x", "y", "z"],
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "vector_function",
      validate: (v: string) =>
        v.trim().length === 0 ? "Expression for n_z is required." : null,
    },
    {
      type: "readonly",
      label: "Authored sampled normal field",
      mono: true,
      showWhen: (d: PhysicsModuleDraft) =>
        d.moduleKind === "interfacial_dmi" &&
        d.interfaceNormalMode === "sampled",
      format: (d: PhysicsModuleDraft) =>
        formatCurvilinearSampledSummary(d.interfaceNormalSampledField),
    },
    /* Rotated Interfacial DMI (`study.rotated_interfacial_dmi: number | null`) */
    {
      key: "rotatedDmiD",
      type: "quantity",
      label: "Rotated interfacial DMI constant",
      symbol: <>D</>,
      hint: "Göbel rotated DMI coefficient (D21 = D32 = D) stored on study.rotated_interfacial_dmi.",
      units: DMI_UNITS,
      defaultDisplayUnit: "mJ/m\u00b2",
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "rotated_interfacial_dmi",
    },
    /* Writable Bulk DMI (`dbulk`) */
    {
      key: "dbulk",
      type: "quantity",
      label: "Bulk DMI constant",
      symbol: (
        <>
          D<sub>bulk</sub>
        </>
      ),
      units: DMI_UNITS,
      defaultDisplayUnit: "mJ/m\u00b2",
      showWhen: (d: PhysicsModuleDraft) => d.moduleKind === "bulk_dmi",
    },
  ];
}

export function buildExchangeOrDmiObjectParams(
  draft: PhysicsModuleDraft,
): JsonObject | null {
  switch (draft.moduleKind) {
    case "interfacial_dmi": {
      const normalField = serializeCurvilinearVectorFieldToSceneField({
        mode: draft.interfaceNormalMode,
        uniform: draft.interfaceNormal,
        polarity: draft.interfaceNormalPolarity,
        source: draft.interfaceNormalSource,
        exprX: draft.interfaceNormalExprX,
        exprY: draft.interfaceNormalExprY,
        exprZ: draft.interfaceNormalExprZ,
        frame: draft.interfaceNormalFrame,
        preservedFunctionMeta: draft.interfaceNormalFunctionMeta,
        preservedSampledField: draft.interfaceNormalSampledField,
      });
      if (normalField) {
        return {
          dind: draft.dind,
          interface_normal_field: normalField,
        };
      }
      return {
        dind: draft.dind,
        interface_normal: normalizeVector3(draft.interfaceNormal, [0, 0, 1]),
        interface_normal_field: null,
      };
    }
    case "bulk_dmi":
      return { dbulk: draft.dbulk };
    default:
      return null;
  }
}

export function applyExchangeOrDmiStudyPatch(
  draft: PhysicsModuleDraft,
  studyRec: Record<string, unknown> | null,
  studyPatch: JsonObject,
): boolean {
  if (draft.moduleKind === "exchange") {
    studyPatch.exchange_enabled = draft.enabled;
    return true;
  }
  if (draft.moduleKind === "rotated_interfacial_dmi") {
    if (!draft.enabled) {
      studyPatch.rotated_interfacial_dmi = null;
      if (studyRec?.rotated_interfacial_dmi_object_ids != null) {
        studyPatch.rotated_interfacial_dmi_object_ids = null;
      }
    } else {
      studyPatch.rotated_interfacial_dmi = draft.rotatedDmiD;
    }
    return true;
  }
  return false;
}
