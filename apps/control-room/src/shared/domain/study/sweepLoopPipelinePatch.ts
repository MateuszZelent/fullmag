import { DEFAULT_RELAX_TORQUE_APM } from "@/shared/domain/physics/torqueUnits";

import { readStudyStageSource } from "./studyStageSource";
import { MU0_T_PER_APM, normalizeWireDisplayUnit } from "./sweepLoopModel";

type JsonPrimitive = string | number | boolean | null;
type JsonValue = JsonPrimitive | JsonObject | JsonValue[];
type JsonObject = { [key: string]: JsonValue };

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function collectPipelineNodeIds(nodes: readonly unknown[], out: Set<string>): void {
  for (const value of nodes) {
    const node = asRecord(value);
    if (!node) continue;
    if (typeof node.id === "string" && node.id.trim()) {
      out.add(node.id.trim());
    }
    if (Array.isArray(node.children)) {
      collectPipelineNodeIds(node.children, out);
    }
  }
}

function allocateUniquePipelineId(prefix: string, used: Set<string>): string {
  let suffix = 1;
  while (used.has(`${prefix}_${suffix}`)) {
    suffix += 1;
  }
  const id = `${prefix}_${suffix}`;
  used.add(id);
  return id;
}

const FLAT_TO_PIPELINE_PRIMITIVE_KINDS: Readonly<Record<string, string>> = {
  add_field_drive: "add_field_drive",
  antenna_field_solve: "antenna_field_solve",
  autosave: "autosave",
  change_device: "change_device",
  eigenmodes: "eigenmodes",
  fft_response: "fft_response",
  frequency_response: "frequency_response",
  hysteresis: "hysteresis",
  relax: "relax",
  run: "run",
  save_state: "save_state",
  set_field: "set_field",
  table_autosave: "table_autosave",
};

function flatStageToPipelinePrimitiveNode(
  rawStage: unknown,
  index: number,
  usedIds: Set<string>,
): JsonObject {
  const stage = asRecord(rawStage) ?? {};
  const rawKind =
    typeof stage.kind === "string" && stage.kind.trim()
      ? stage.kind.trim().toLowerCase()
      : "relax";
  const stageKind = FLAT_TO_PIPELINE_PRIMITIVE_KINDS[rawKind] ?? "relax";
  const candidateId =
    typeof stage.stage_id === "string" && stage.stage_id.trim()
      ? stage.stage_id.trim()
      : `${stageKind}_${index + 1}`;
  let id: string;
  if (usedIds.has(candidateId)) {
    id = allocateUniquePipelineId(stageKind, usedIds);
  } else {
    usedIds.add(candidateId);
    id = candidateId;
  }
  const label =
    typeof stage.label === "string" && stage.label.trim()
      ? stage.label.trim()
      : `${stageKind.replace(/_/g, " ")} ${index + 1}`;
  const payload: JsonObject = {};
  for (const [key, value] of Object.entries(stage)) {
    if (key === "kind" || key === "stage_id" || key === "entrypoint_kind" || key === "label") {
      continue;
    }
    payload[key] = structuredClone(value) as JsonValue;
  }
  return {
    node_kind: "primitive",
    id,
    label,
    enabled: stage.enabled !== false,
    stage_kind: stageKind,
    payload,
  };
}

function makeLinspaceValuesSi(startSi: number, stopSi: number, count: number): number[] {
  if (count <= 1) return [startSi];
  const step = (stopSi - startSi) / (count - 1);
  return Array.from({ length: count }, (_, idx) =>
    idx === count - 1 ? stopSi : startSi + step * idx,
  );
}

export interface StudyPipelineMergePatchTransaction {
  readonly kind: "merge_patch";
  readonly base_revision: number;
  readonly merge_patch: {
    readonly study: {
      readonly study_pipeline: JsonObject;
      readonly requested_backend?: "fem";
      readonly backend?: "fem";
      readonly fem_magnetization_order?: 1;
      readonly requested_precision?: "double";
      readonly requested_mode?: "strict";
    };
  };
}

export interface AddStudyPipelineSweepPatchResult {
  readonly request: StudyPipelineMergePatchTransaction;
  readonly sweepNode: JsonObject;
  readonly sweepId: string;
  readonly sweepLabel: string;
  readonly sweepIndex: number;
}

/**
 * Appends a canonical `SweepLoopNode` to `study.study_pipeline` (`version: "study_pipeline.v3"`).
 * When the scene currently uses a flat `study.stages` array, existing flat stages are preserved
 * as leading `primitive` nodes so no user-authored stages are dropped during upgrade.
 */
export function buildAddStudyPipelineSweepMergePatch(
  baseRevision: number,
  scene: unknown,
  preset: "sweep" | "fmr" = "sweep",
): AddStudyPipelineSweepPatchResult {
  const study = asRecord(asRecord(scene)?.study);
  const source = readStudyStageSource(study);
  if (source.kind === "invalid") {
    throw new Error(source.error ?? "The canonical Study pipeline is invalid.");
  }

  const usedIds = new Set<string>();
  let basePipeline: JsonObject = {};
  let existingNodes: JsonValue[];
  if (source.kind === "pipeline") {
    const pipeline = asRecord(study?.study_pipeline) as JsonObject | null;
    if (!pipeline || !Array.isArray(pipeline.nodes)) {
      throw new Error("The canonical Study pipeline nodes list is unavailable.");
    }
    basePipeline = pipeline;
    existingNodes = structuredClone(pipeline.nodes) as JsonValue[];
    collectPipelineNodeIds(existingNodes, usedIds);
  } else {
    const flatStages = Array.isArray(study?.stages) ? study.stages : [];
    existingNodes = flatStages.map((stage, idx) =>
      flatStageToPipelinePrimitiveNode(stage, idx, usedIds),
    );
  }

  const sweepId = allocateUniquePipelineId("sweep_loop", usedIds);
  const sweepNumber = sweepId.slice("sweep_loop_".length);
  const sweepLabel = preset === "fmr" ? `FMR field sweep ${sweepNumber}` : `Sweep Loop ${sweepNumber}`;
  const setFieldId = allocateUniquePipelineId(`${sweepId}_set_field`, usedIds);
  const relaxId = allocateUniquePipelineId(`${sweepId}_relax`, usedIds);
  const responseId = preset === "fmr" ? allocateUniquePipelineId(`${sweepId}_response`, usedIds) : null;

  const startSi = preset === "fmr" ? 0.030 / MU0_T_PER_APM : 0;
  const stopSi = (preset === "fmr" ? 0.029 : 0.1) / MU0_T_PER_APM;
  const count = preset === "fmr" ? 2 : 5;
  const valuesSi = makeLinspaceValuesSi(startSi, stopSi, count);

  const sweepNode: JsonObject = {
    node_kind: "sweep",
    id: sweepId,
    label: sweepLabel,
    enabled: true,
    axes: [
      {
        name: "B_ext_x",
        target_path: "interactions.zeeman.field_a_per_m[0]",
        generator: {
          kind: "linspace",
          start_si: startSi,
          stop_si: stopSi,
          count,
        },
        si_unit: "A/m",
        display_unit: normalizeWireDisplayUnit("mT"),
        values_si: valuesSi,
      },
    ],
    combinator: "product",
    state_policy: preset === "fmr"
      ? {
          kind: "pipelined_continuation",
          sequential_prefix_until_stage_id: relaxId,
          carry_ports: [{
            from_stage_id: relaxId, from_port: "final_state",
            to_stage_id: relaxId, to_port: "initial_state",
          }],
        }
      : { kind: "independent", seed: { kind: "authored_initial_state" } },
    invalidation_scope: "equilibrium_fixed_mesh",
    field_retention: preset === "fmr"
      ? { policy: "spectrum_only", store_equilibrium_m: true }
      : { policy: "top_modes", top_k: 6, store_equilibrium_m: true },
    children: [
      ...(preset === "fmr" ? [] : [{
        node_kind: "primitive",
        id: setFieldId,
        label: "Set External Field",
        enabled: true,
        stage_kind: "set_field",
        payload: {
          h_ext_a_per_m_expr: ["$sw.B_ext_x", 0.0, 0.0],
        },
      }]),
      {
        node_kind: "primitive",
        id: relaxId,
        label: "Relax Equilibrium",
        enabled: true,
        stage_kind: "relax",
        payload: {
          ...(preset === "fmr" ? { algorithm: "projected_gradient_bb" } : {}),
          ...(preset === "fmr"
            ? { torque_tolerance_apm: 1e-4, max_steps: 50000 }
            : { torque_tolerance_a_per_m: DEFAULT_RELAX_TORQUE_APM }),
        },
      },
      ...(responseId ? [{
        node_kind: "primitive",
        id: responseId,
        label: "Driven FMR response",
        enabled: true,
        stage_kind: "frequency_response",
        payload: {
          calculation_mode: "fmr_response",
          equilibrium_source: "relax",
          frequency_calculation_mode: "fmr_response",
          frequency_equilibrium_source: "relax",
          include_demag: true,
          frequency_include_demag: true,
          damping_policy: "include",
          frequency_damping_policy: "include",
          normalization: "unit_l2",
          bc: "free",
          magnetostatic_bc: "open",
          solver_method: "auto",
          frequency_solver_method: "auto",
          frequency_values_hz: makeLinspaceValuesSi(1e9, 4e9, 301),
          frequency_excitation_field_au_per_m: [0, 1, 0],
          excitation_phase_rad: 0,
          frequency_excitation_phase_rad: 0,
          frequency_observable: "absorbed_power_density",
        },
      }] : []),
    ],
  };

  const nextNodes = [...existingNodes, sweepNode];
  return {
    request: {
      kind: "merge_patch",
      base_revision: baseRevision,
      merge_patch: {
        study: {
          ...(preset === "fmr" ? {
            backend: "fem" as const, requested_backend: "fem" as const,
            fem_magnetization_order: 1 as const, requested_precision: "double" as const,
            requested_mode: "strict" as const,
          } : {}),
          study_pipeline: {
            ...basePipeline,
            version: "study_pipeline.v3",
            nodes: nextNodes,
          },
        },
      },
    },
    sweepNode,
    sweepId,
    sweepLabel,
    sweepIndex: nextNodes.length - 1,
  };
}

/**
 * Removes a node (such as a `SweepLoopNode`) by `id` from `study.study_pipeline`.
 */
export function buildRemoveStudyPipelineNodeMergePatch(
  targetNodeId: string,
  baseRevision: number,
  scene: unknown,
): StudyPipelineMergePatchTransaction {
  const study = asRecord(asRecord(scene)?.study);
  const source = readStudyStageSource(study);
  if (source.kind !== "pipeline") {
    throw new Error(source.error ?? "The canonical Study pipeline is unavailable.");
  }
  const pipeline = asRecord(study?.study_pipeline) as JsonObject | null;
  if (!pipeline || !Array.isArray(pipeline.nodes)) {
    throw new Error("The canonical Study pipeline nodes list is unavailable.");
  }

  let removed = false;
  const filterNodes = (values: JsonValue[]): JsonValue[] => {
    const out: JsonValue[] = [];
    for (const value of values) {
      const node = asRecord(value) as JsonObject | null;
      if (node && node.id === targetNodeId) {
        removed = true;
        continue;
      }
      if (
        node &&
        (node.node_kind === "group" || node.node_kind === "sweep") &&
        Array.isArray(node.children)
      ) {
        out.push({ ...node, children: filterNodes(node.children as JsonValue[]) });
      } else {
        out.push(value);
      }
    }
    return out;
  };

  const nextNodes = filterNodes(pipeline.nodes as JsonValue[]);
  if (!removed) {
    throw new Error(`Study pipeline node '${targetNodeId}' was not found.`);
  }

  return {
    kind: "merge_patch",
    base_revision: baseRevision,
    merge_patch: {
      study: {
        study_pipeline: {
          ...pipeline,
          nodes: nextNodes,
        },
      },
    },
  };
}

/** Returns true if a node with `targetNodeId` exists in `study.study_pipeline`. */
export function hasStudyPipelineNode(scene: unknown, targetNodeId: string): boolean {
  const study = asRecord(asRecord(scene)?.study);
  const source = readStudyStageSource(study);
  if (source.kind !== "pipeline") return false;
  const pipeline = asRecord(study?.study_pipeline);
  if (!pipeline || !Array.isArray(pipeline.nodes)) return false;
  const ids = new Set<string>();
  collectPipelineNodeIds(pipeline.nodes, ids);
  return ids.has(targetNodeId);
}
