"use client";

import { ArrowRight } from "lucide-react";

import {
  MODEL_PHYSICS_GRAPH_PATH,
  MODEL_SCENE_PATH,
  MODEL_STUDY_PATH,
} from "@/kernel/api/apiPaths";
import type { JsonObject, SceneResource } from "@/kernel/api/apiTypes";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { runAuthoringMutationWithHistory } from "@/kernel/authoring/authoringHistoryMutation";
import type { CommandContext } from "@/kernel/commands/commandTypes";
import {
  publishCommittedSceneResource,
  resolveSceneResourceRevision,
} from "@/kernel/resources/geometryLifecycleResources";
import { PHYSICS_GRAPH_RESOURCE_KEY } from "@/kernel/resources/physicsGraphResources";
import type { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";

import type { SceneObjectItem as SceneObject } from "../../../panels/model-roots/SpecInspectorHost";
import { findObjectMaterialParameterField } from "../curvilinearScalarField";
import {
  asJsonRecord,
  type ObjectInteractionToggleRow,
  type ObjectPhysicsMatrixDraft,
} from "./physicsShared";

export interface ObjectInteractionToggleDef {
  kind: ObjectInteractionToggleRow["kind"];
  label: string;
  subtitle: string;
  required: boolean;
}

export function buildObjectInteractionToggleDefs(
  sceneObj: SceneObject | undefined,
  matProps: Record<string, unknown>,
): readonly ObjectInteractionToggleDef[] {
  const aPerpField = findObjectMaterialParameterField(sceneObj, "aex_perp");
  const aPerpVal = typeof matProps.A_perp === "number" ? matProps.A_perp : null;
  const exchangeSubtitle = aPerpField
    ? "vdW anisotropic exchange: Aex (in-plane) + spatial A_perp(r)"
    : aPerpVal !== null
      ? `vdW anisotropic exchange: Aex + A_perp = ${(aPerpVal * 1e12).toPrecision(3)} pJ/m`
      : "Heisenberg continuum stiffness Aex (∇m)² (click → for vdW A_perp)";

  return [
    {
      kind: "exchange",
      label: "Symmetric exchange",
      subtitle: exchangeSubtitle,
      required: true,
    },
    {
      kind: "uniaxial_anisotropy",
      label: "Uniaxial anisotropy",
      subtitle: "Ku1 sin²θ + Ku2 sin⁴θ along easy/cone axis û",
      required: false,
    },
    {
      kind: "cubic_anisotropy",
      label: "Cubic anisotropy",
      subtitle: "Kc1, Kc2, Kc3 along orthogonal crystal axes (ĉ1, ĉ2)",
      required: false,
    },
    {
      kind: "interfacial_dmi",
      label: "Interfacial DMI",
      subtitle: "Néel-type chiral exchange Dind with interface normal n̂",
      required: false,
    },
    {
      kind: "bulk_dmi",
      label: "Bulk DMI",
      subtitle: "Bloch-type B20 chiral exchange Dbulk (m · ∇ × m)",
      required: false,
    },
    {
      kind: "elasticity",
      label: "Continuum elasticity",
      subtitle: "Elastic stiffness tensor C_ijkl, density ρ, and mechanical damping",
      required: false,
    },
    {
      kind: "magnetoelastic",
      label: "Magnetoelastic coupling",
      subtitle: "Bidirectional magnetostrictive coupling B1, B2 & Melcher lattice rotation",
      required: false,
    },
  ];
}

export interface ObjectVdwThermoLlbSummary {
  vdwAPerpSummary: string;
  tcFieldSummary: string;
  strainLawEnabled: boolean;
  strainLawSummary: string;
  dynamicsKind: "llg" | "llb";
  dynamicsSummary: string;
}

export function summarizeObjectVdwThermoLlb(input: {
  sceneObj: SceneObject | undefined;
  matProps: Record<string, unknown>;
  studyRec: Record<string, unknown> | null;
}): ObjectVdwThermoLlbSummary {
  const { sceneObj, matProps, studyRec } = input;
  const aPerpField = findObjectMaterialParameterField(sceneObj, "aex_perp");
  const aPerpVal =
    typeof matProps.A_perp === "number" && Number.isFinite(matProps.A_perp)
      ? matProps.A_perp
      : null;
  const vdwAPerpSummary = aPerpField
    ? `Spatial field (${String(aPerpField.kind ?? "field")})`
    : aPerpVal !== null
      ? `${Number((aPerpVal * 1e12).toPrecision(3))} pJ/m`
      : "Isotropic (A_⊥ = A_∥)";

  const tcField = findObjectMaterialParameterField(sceneObj, "tc");
  const tcVal =
    typeof matProps.Tc === "number" && Number.isFinite(matProps.Tc)
      ? matProps.Tc
      : null;
  const tcFieldSummary = tcField
    ? `Spatial Tc(r) (${String(tcField.kind ?? "field")})`
    : tcVal !== null
      ? `Uniform Tc = ${tcVal} K`
      : "Not set (configure Tc / Tc(r))";

  const thermoRec = asJsonRecord(studyRec?.thermodynamics);
  const scalingRec = asJsonRecord(thermoRec?.scaling);
  const strainLawEnabled = scalingRec !== null;
  const strainLawSummary = strainLawEnabled
    ? `Active · Tc0=${scalingRec?.tc0_k ?? "—"} K${
        typeof scalingRec?.temperature_k === "number"
          ? ` · T=${scalingRec.temperature_k} K`
          : ""
      }${scalingRec?.allow_zero_ms !== false ? " · Ms=0 allowed" : ""}`
    : "Off · Click toggle or → to enable Kuz'min / power-law scaling";

  const dynRec = asJsonRecord(studyRec?.dynamics);
  const dynamicsKind: "llg" | "llb" =
    String(dynRec?.kind ?? "llg").trim().toLowerCase() === "llb" ? "llb" : "llg";
  const dynamicsSummary =
    dynamicsKind === "llb"
      ? `LLB · T=${dynRec?.temperature_k ?? 70} K · S=${dynRec?.spin_s ?? 1.5} · λ=${dynRec?.lambda_damp ?? 0.02}`
      : "LLG · Constant |m| = 1 (separated from LLB)";

  return {
    vdwAPerpSummary,
    tcFieldSummary,
    strainLawEnabled,
    strainLawSummary,
    dynamicsKind,
    dynamicsSummary,
  };
}

export async function commitToggleStrainThermodynamicLaw(input: {
  nextEnabled: boolean;
  matProps: Record<string, unknown>;
  sceneData: SceneResource | null | undefined;
  api: ControlRoomApi;
  authoringHistory: CommandContext["authoringHistory"];
  resources: ResourceInvalidationController;
  sessionScopeKey: string | null | undefined;
}): Promise<void> {
  const {
    nextEnabled,
    matProps,
    sceneData,
    api,
    authoringHistory,
    resources,
    sessionScopeKey,
  } = input;
  const sceneRev = resolveSceneResourceRevision(sceneData);
  const numericSceneRev =
    sceneRev !== null && Number.isFinite(Number(sceneRev))
      ? Number(sceneRev)
      : null;
  const tcDefault =
    typeof matProps.Tc === "number" && matProps.Tc > 0 ? matProps.Tc : 61.0;
  const nextThermo: JsonObject | null = nextEnabled
    ? {
        allow_zero_ms: true,
        scaling: {
          tc0_k: tcDefault,
          nu_a: 1.8,
          nu_k: 3.0,
          nu_d: 1.8,
          kuzmin_s: 1.6,
          kuzmin_beta: 0.36,
          temperature_k: 70.0,
          allow_zero_ms: true,
          chi_pm_curie_constant_k: 0.0,
        },
      }
    : null;
  await runAuthoringMutationWithHistory(
    {
      api,
      authoringHistory,
      sessionScopeKey,
    },
    nextEnabled
      ? "Enable StrainThermodynamicLaw"
      : "Disable StrainThermodynamicLaw",
    async ({ baseRevision }) => {
      const tx = await api.model.commitTransaction(
        {
          kind: "merge_patch",
          base_revision: baseRevision ?? numericSceneRev ?? 0,
          merge_patch: { study: { thermodynamics: nextThermo } },
        },
        sessionScopeKey ? { sessionScopeKey } : undefined,
      );
      publishCommittedSceneResource(
        resources,
        tx.committed_scene,
        tx.scene_revision,
        undefined,
        true,
        sessionScopeKey,
        api.resourceCacheScope,
      );
      resources.invalidate(MODEL_STUDY_PATH, tx.scene_revision);
      resources.invalidate(MODEL_SCENE_PATH, tx.scene_revision);
      resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, tx.scene_revision);
      resources.invalidate(PHYSICS_GRAPH_RESOURCE_KEY, tx.scene_revision);
      return tx;
    },
  );
}

export interface ObjectVdwThermoLlbSectionProps {
  readonly objectId: string;
  readonly draft: ObjectPhysicsMatrixDraft;
  readonly selectNode: (next: Omit<Selection, "moduleSource">) => void;
  readonly onToggleStrainLaw: (nextEnabled: boolean) => void;
}

export function ObjectVdwThermoLlbSection({
  objectId,
  draft,
  selectNode,
  onToggleStrainLaw,
}: ObjectVdwThermoLlbSectionProps) {
  const exchangeNodeId = `model:object:${objectId}:physics:module:exchange`;
  const thermoNodeId = `model:object:${objectId}:physics:module:thermodynamics`;
  const llbNodeId = "model:physics:global:module:llb_dynamics";

  return (
    <div
      className="flex flex-col gap-1.5"
      data-slot="object-physics-vdw-thermo-llb"
    >
      <div className="flex items-center justify-between gap-2 rounded-md border border-[var(--fm-border)] bg-[var(--fm-surface-2)] px-2.5 py-2">
        <div className="min-w-0 flex-1">
          <div className="text-xs font-medium text-[var(--fm-text)]">
            Interlayer vdW exchange A_⊥
          </div>
          <p className="truncate text-xs text-[var(--fm-text-muted)]">
            {draft.vdwAPerpSummary}
          </p>
        </div>
        <Button
          aria-label="Configure vdW A_perp exchange"
          size="sm"
          type="button"
          variant="ghost"
          onClick={() =>
            selectNode({
              kind: "physics.module",
              label: "Symmetric Exchange",
              nodeId: exchangeNodeId,
              objectId,
              ref: {
                kind: "physics.module",
                nodeId: exchangeNodeId,
                physicsActivation: "active",
                physicsModuleId: "exchange",
                physicsModuleKind: "exchange",
                physicsScopeKind: "object",
                type: "physics-module",
              },
            })
          }
        >
          <ArrowRight aria-hidden="true" size={12} />
        </Button>
      </div>
      <div className="flex items-center justify-between gap-2 rounded-md border border-[var(--fm-border)] bg-[var(--fm-surface-2)] px-2.5 py-2">
        <div className="min-w-0 flex-1">
          <div className="text-xs font-medium text-[var(--fm-text)]">
            StrainThermodynamicLaw &amp; T_c(r)
          </div>
          <p className="truncate text-xs text-[var(--fm-text-muted)]">
            {draft.tcFieldSummary} · {draft.strainLawSummary}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <Switch
            aria-label="Toggle StrainThermodynamicLaw"
            checked={draft.strainLawEnabled}
            onCheckedChange={onToggleStrainLaw}
          />
          <Button
            aria-label="Configure Tc field and StrainThermodynamicLaw"
            size="sm"
            type="button"
            variant="ghost"
            onClick={() =>
              selectNode({
                kind: "physics.module",
                label: "Strain Thermodynamics & Tc(r)",
                nodeId: thermoNodeId,
                objectId,
                ref: {
                  kind: "physics.module",
                  nodeId: thermoNodeId,
                  physicsActivation: draft.strainLawEnabled
                    ? "active"
                    : "inactive",
                  physicsModuleId: "thermodynamics",
                  physicsModuleKind: "thermodynamics",
                  physicsScopeKind: "object",
                  type: "physics-module",
                },
              })
            }
          >
            <ArrowRight aria-hidden="true" size={12} />
          </Button>
        </div>
      </div>
      <div className="flex items-center justify-between gap-2 rounded-md border border-[var(--fm-border)] bg-[var(--fm-surface-2)] px-2.5 py-2">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5 text-xs font-medium text-[var(--fm-text)]">
            <span>Dynamics regime</span>
            <Badge variant={draft.dynamicsKind === "llb" ? "accent" : "secondary"}>
              {draft.dynamicsKind.toUpperCase()}
            </Badge>
          </div>
          <p className="truncate text-xs text-[var(--fm-text-muted)]">
            {draft.dynamicsSummary}
          </p>
        </div>
        <Button
          aria-label="Configure LLG or LLB dynamics"
          size="sm"
          type="button"
          variant="ghost"
          onClick={() =>
            selectNode({
              kind: "physics.module",
              label: "Spin Dynamics (LLG / LLB)",
              nodeId: llbNodeId,
              objectId: null,
              ref: {
                kind: "physics.module",
                nodeId: llbNodeId,
                physicsActivation:
                  draft.dynamicsKind === "llb" ? "active" : "inactive",
                physicsModuleId: "llb_dynamics",
                physicsModuleKind: "llb_dynamics",
                physicsScopeKind: "global",
                type: "physics-module",
              },
            })
          }
        >
          <ArrowRight aria-hidden="true" size={12} />
        </Button>
      </div>
    </div>
  );
}
