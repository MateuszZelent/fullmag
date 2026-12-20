import {
  SWEEP_SHA256_HEX_RE,
  type StudyPipelineAdaptiveBisectionPolicy,
  type StudyPipelineModalFieldRetentionKind,
  type StudyPipelineModalFieldRetentionPolicy,
  type StudyPipelineSweepAxisGenerator,
  type StudyPipelineSweepAxisSnapshot,
  type StudyPipelineSweepCarryPort,
  type StudyPipelineSweepCombinator,
  type StudyPipelineSweepComputeRouting,
  type StudyPipelineSweepInitialSeed,
  type StudyPipelineSweepInvalidationScope,
  type StudyPipelineSweepStatePolicy,
} from "./sweepLoopModel";

export type {
  StudyPipelineAdaptiveBisectionPolicy,
  StudyPipelineModalFieldRetentionKind,
  StudyPipelineModalFieldRetentionPolicy,
  StudyPipelineSweepAxisGenerator,
  StudyPipelineSweepAxisSnapshot,
  StudyPipelineSweepCarryPort,
  StudyPipelineSweepCombinator,
  StudyPipelineSweepComputeRouting,
  StudyPipelineSweepInitialSeed,
  StudyPipelineSweepInvalidationScope,
  StudyPipelineSweepStatePolicy,
};

/** Read the executable source without overwriting definition IDs with queue IDs. */
export interface StudyStageSourceEntry {
  payload: Record<string, unknown>;
  queueId: string | null;
  stageKind: string | null;
  label: string | null;
  enabled: boolean;
  nodeEnabled?: boolean;
  ancestorsEnabled?: boolean;
  groupIds: readonly string[];
}

export interface StudyPipelineSweepNodeSnapshot {
  id: string;
  label: string;
  enabled: boolean;
  nodeEnabled: boolean;
  ancestorsEnabled: boolean;
  notes?: string | null;
  source?: string | null;
  axes: StudyPipelineSweepAxisSnapshot[];
  combinator: StudyPipelineSweepCombinator;
  state_policy: StudyPipelineSweepStatePolicy;
  invalidation_scope?: StudyPipelineSweepInvalidationScope | null;
  field_retention: StudyPipelineModalFieldRetentionPolicy;
  adaptive_bisection?: StudyPipelineAdaptiveBisectionPolicy | null;
  compute_routing?: StudyPipelineSweepComputeRouting | null;
  groupIds: readonly string[];
  children: StudyPipelineTreeNode[];
  rawNode: Record<string, unknown>;
}

export type StudyPipelineTreeNode =
  | {
      nodeKind: "stage";
      entryIndex: number;
      entry: StudyStageSourceEntry;
    }
  | {
      nodeKind: "group";
      id: string;
      label: string | null;
      enabled: boolean;
      nodeEnabled: boolean;
      ancestorsEnabled: boolean;
      collapsed: boolean;
      children: StudyPipelineTreeNode[];
    }
  | {
      nodeKind: "sweep";
      sweep: StudyPipelineSweepNodeSnapshot;
    };

export interface StudyStageSource {
  kind: "flat" | "pipeline" | "invalid";
  entries: StudyStageSourceEntry[];
  error: string | null;
  treeNodes?: StudyPipelineTreeNode[];
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function finiteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function numberArray(value: unknown): number[] | null {
  if (!Array.isArray(value)) return null;
  const out: number[] = [];
  for (const item of value) {
    if (typeof item !== "number" || !Number.isFinite(item)) return null;
    out.push(item);
  }
  return out;
}

function parseSweepAxisGenerator(
  value: unknown,
): StudyPipelineSweepAxisGenerator | null {
  const rec = record(value);
  if (!rec || typeof rec.kind !== "string") return null;
  switch (rec.kind) {
    case "linspace": {
      const start = finiteNumber(rec.start_si);
      const stop = finiteNumber(rec.stop_si);
      const count = finiteNumber(rec.count);
      if (start === null || stop === null || count === null) return null;
      return { kind: "linspace", start_si: start, stop_si: stop, count };
    }
    case "logspace": {
      const start = finiteNumber(rec.start_si);
      const stop = finiteNumber(rec.stop_si);
      const count = finiteNumber(rec.count);
      if (start === null || stop === null || count === null) return null;
      return { kind: "logspace", start_si: start, stop_si: stop, count };
    }
    case "explicit_list":
    case "explicit": {
      const values = numberArray(rec.values_si);
      if (!values) return null;
      return { kind: "explicit_list", values_si: values };
    }
    case "symmetric_loop": {
      const peak = finiteNumber(rec.peak_si);
      const ppb = finiteNumber(rec.points_per_branch);
      if (peak === null || ppb === null) return null;
      return { kind: "symmetric_loop", peak_si: peak, points_per_branch: ppb };
    }
    default:
      return null;
  }
}

function parseSweepAxis(value: unknown): StudyPipelineSweepAxisSnapshot | null {
  const rec = record(value);
  if (!rec) return null;
  const name = typeof rec.name === "string" ? rec.name : "";
  const targetPath = typeof rec.target_path === "string" ? rec.target_path : "";
  const siUnit = typeof rec.si_unit === "string" ? rec.si_unit : "1";
  const generator = parseSweepAxisGenerator(rec.generator);
  if (!generator) return null;
  const valuesSi =
    rec.values_si === undefined ? [] : numberArray(rec.values_si);
  if (!valuesSi) return null;
  return {
    name,
    target_path: targetPath,
    expression: typeof rec.expression === "string" ? rec.expression : null,
    generator,
    si_unit: siUnit,
    display_unit:
      typeof rec.display_unit === "string" ? rec.display_unit : null,
    values_si: valuesSi,
  };
}

function parseCarryPorts(value: unknown): StudyPipelineSweepCarryPort[] {
  if (!Array.isArray(value)) return [];
  const out: StudyPipelineSweepCarryPort[] = [];
  for (const item of value) {
    const rec = record(item);
    if (
      rec &&
      typeof rec.from_stage_id === "string" &&
      typeof rec.from_port === "string" &&
      typeof rec.to_stage_id === "string" &&
      typeof rec.to_port === "string"
    ) {
      out.push({
        from_stage_id: rec.from_stage_id,
        from_port: rec.from_port,
        to_stage_id: rec.to_stage_id,
        to_port: rec.to_port,
      });
    }
  }
  return out;
}

function parseSweepStatePolicy(
  value: unknown,
): StudyPipelineSweepStatePolicy | null {
  if (value === undefined) {
    return { kind: "independent", seed: { kind: "authored_initial_state" } };
  }
  const rec = record(value);
  if (!rec || typeof rec.kind !== "string") return null;
  if (rec.kind === "independent") {
    if (rec.seed === undefined) {
      return { kind: "independent", seed: { kind: "authored_initial_state" } };
    }
    const seedRec = record(rec.seed);
    if (!seedRec || typeof seedRec.kind !== "string") return null;
    if (seedRec.kind === "authored_initial_state") {
      return { kind: "independent", seed: { kind: "authored_initial_state" } };
    }
    if (seedRec.kind === "pinned_artifact") {
      if (
        typeof seedRec.artifact_id !== "string" ||
        !seedRec.artifact_id.trim() ||
        typeof seedRec.content_sha256 !== "string" ||
        !SWEEP_SHA256_HEX_RE.test(seedRec.content_sha256)
      ) {
        return null;
      }
      return {
        kind: "independent",
        seed: {
          kind: "pinned_artifact",
          artifact_id: seedRec.artifact_id,
          content_sha256: seedRec.content_sha256,
        },
      };
    }
    return null;
  }
  if (rec.kind === "continuation") {
    return {
      kind: "continuation",
      carry_ports: parseCarryPorts(rec.carry_ports),
      rollback_supervisor: record(rec.rollback_supervisor),
    };
  }
  if (rec.kind === "pipelined_continuation") {
    return {
      kind: "pipelined_continuation",
      carry_ports: parseCarryPorts(rec.carry_ports),
      rollback_supervisor: record(rec.rollback_supervisor),
      sequential_prefix_until_stage_id:
        typeof rec.sequential_prefix_until_stage_id === "string"
          ? rec.sequential_prefix_until_stage_id
          : "",
    };
  }
  return null;
}

function parseInvalidationScope(
  value: unknown,
): StudyPipelineSweepInvalidationScope | null {
  if (
    value === "spectral_only" ||
    value === "equilibrium_fixed_mesh" ||
    value === "geometry_and_mesh"
  ) {
    return value;
  }
  return null;
}

function parseFieldRetention(
  value: unknown,
): StudyPipelineModalFieldRetentionPolicy | null {
  if (value === undefined) {
    return {
      policy: "all",
      top_k: null,
      stride: null,
      store_equilibrium_m: true,
    };
  }
  const rec = record(value);
  if (!rec) return null;
  const rawPolicy = rec.policy === undefined ? "all" : rec.policy;
  if (
    rawPolicy !== "all" &&
    rawPolicy !== "top_modes" &&
    rawPolicy !== "stride" &&
    rawPolicy !== "spectrum_only"
  ) {
    return null;
  }
  return {
    policy: rawPolicy,
    top_k: finiteNumber(rec.top_k),
    stride: finiteNumber(rec.stride),
    store_equilibrium_m: rec.store_equilibrium_m !== false,
  };
}

function parseAdaptiveBisection(
  value: unknown,
): StudyPipelineAdaptiveBisectionPolicy | null {
  const rec = record(value);
  if (!rec) return null;
  return {
    enabled: rec.enabled === true,
    max_depth: finiteNumber(rec.max_depth) ?? 3,
    max_additional_cases: finiteNumber(rec.max_additional_cases) ?? 16,
    min_step_si: finiteNumber(rec.min_step_si),
    overlap_trigger_threshold: finiteNumber(rec.overlap_trigger_threshold) ?? 0.75,
    equilibrium_jump_trigger: finiteNumber(rec.equilibrium_jump_trigger) ?? 0.15,
    soft_mode_frequency_hz: finiteNumber(rec.soft_mode_frequency_hz),
    holonomy_trigger: rec.holonomy_trigger !== false,
  };
}

function parseComputeRouting(
  value: unknown,
): StudyPipelineSweepComputeRouting | null {
  const rec = record(value);
  if (!rec) return null;
  const routesRec = record(rec.stage_kind_routes);
  const stageKindRoutes: Record<string, string> = {};
  if (routesRec) {
    for (const [k, v] of Object.entries(routesRec)) {
      if (typeof v === "string") stageKindRoutes[k] = v;
    }
  }
  return {
    default: typeof rec.default === "string" ? rec.default : "local",
    stage_kind_routes:
      Object.keys(stageKindRoutes).length > 0 ? stageKindRoutes : undefined,
    max_workers: finiteNumber(rec.max_workers),
  };
}

export function findSweepNodeInTree(
  treeNodes: readonly StudyPipelineTreeNode[] | undefined,
  sweepId: string,
): StudyPipelineSweepNodeSnapshot | null {
  if (!treeNodes) return null;
  for (const node of treeNodes) {
    if (node.nodeKind === "sweep") {
      if (node.sweep.id === sweepId) return node.sweep;
      const nested = findSweepNodeInTree(node.sweep.children, sweepId);
      if (nested) return nested;
    } else if (node.nodeKind === "group") {
      const nested = findSweepNodeInTree(node.children, sweepId);
      if (nested) return nested;
    }
  }
  return null;
}

export function studyPipelineTreeHasSweeps(
  treeNodes: readonly StudyPipelineTreeNode[] | undefined,
): boolean {
  if (!treeNodes) return false;
  for (const node of treeNodes) {
    if (node.nodeKind === "sweep") return true;
    if (node.nodeKind === "group" && studyPipelineTreeHasSweeps(node.children)) {
      return true;
    }
  }
  return false;
}

export function readStudyStageSource(value: unknown): StudyStageSource {
  const study = record(value);
  const pipeline = study?.study_pipeline;
  if (pipeline === undefined || pipeline === null) {
    const stages = Array.isArray(study?.stages) ? study.stages : [];
    return {
      kind: "flat",
      error: null,
      entries: stages.map((payload) => ({
        payload: record(payload) ?? {},
        queueId: null,
        stageKind: null,
        label: null,
        enabled: true,
        groupIds: [],
      })),
    };
  }
  const document = record(pipeline);
  const entries: StudyStageSourceEntry[] = [];
  const treeNodes: StudyPipelineTreeNode[] = [];
  const ids = new Set<string>();
  const fail = (error: string): StudyStageSource => ({
    kind: "invalid",
    entries: [],
    error,
  });
  const nodes = document?.nodes === undefined ? [] : document.nodes;
  const version =
    document?.version === undefined ? "study_pipeline.v1" : document.version;
  if (
    !document ||
    (version !== "study_pipeline.v1" &&
      version !== "study_pipeline.v2" &&
      version !== "study_pipeline.v3") ||
    !Array.isArray(nodes)
  ) {
    return fail(
      "Unsupported or malformed study pipeline; the dormant flat list is not used.",
    );
  }
  const visit = (
    rawNodes: unknown[],
    enabled: boolean,
    groups: string[],
    targetTree: StudyPipelineTreeNode[],
  ): string | null => {
    for (const item of rawNodes) {
      const node = record(item);
      if (
        !node ||
        typeof node.id !== "string" ||
        !node.id.trim() ||
        ids.has(node.id)
      ) {
        return "Missing or duplicate study pipeline node ID.";
      }
      ids.add(node.id);
      if (node.enabled !== undefined && typeof node.enabled !== "boolean") {
        return "Malformed study pipeline enabled flag.";
      }
      const nodeEnabled = node.enabled !== false;
      const active = enabled && nodeEnabled;
      if (node.node_kind === "group") {
        const children = node.children === undefined ? [] : node.children;
        if (!Array.isArray(children)) {
          return "Malformed study pipeline group children.";
        }
        const childTree: StudyPipelineTreeNode[] = [];
        const error = visit(children, active, [...groups, node.id], childTree);
        if (error) return error;
        targetTree.push({
          nodeKind: "group",
          id: node.id,
          label: typeof node.label === "string" ? node.label : null,
          enabled: active,
          nodeEnabled,
          ancestorsEnabled: enabled,
          collapsed: node.collapsed === true,
          children: childTree,
        });
      } else if (node.node_kind === "sweep") {
        const rawAxes = node.axes === undefined ? [] : node.axes;
        if (!Array.isArray(rawAxes)) {
          return "Malformed study pipeline sweep axes.";
        }
        const axes: StudyPipelineSweepAxisSnapshot[] = [];
        for (const rawAxis of rawAxes) {
          const parsed = parseSweepAxis(rawAxis);
          if (!parsed) return "Malformed study pipeline sweep axis specification.";
          axes.push(parsed);
        }
        const rawCombinator =
          node.combinator === undefined ? "product" : node.combinator;
        if (rawCombinator !== "product" && rawCombinator !== "zip") {
          return "Malformed study pipeline sweep combinator.";
        }
        const statePolicy = parseSweepStatePolicy(node.state_policy);
        if (!statePolicy) {
          return "Malformed study pipeline sweep state_policy.";
        }
        const fieldRetention = parseFieldRetention(node.field_retention);
        if (!fieldRetention) {
          return "Malformed study pipeline sweep field_retention.";
        }
        const children = node.children === undefined ? [] : node.children;
        if (!Array.isArray(children)) {
          return "Malformed study pipeline sweep children.";
        }
        const childTree: StudyPipelineTreeNode[] = [];
        const error = visit(children, active, [...groups, node.id], childTree);
        if (error) return error;
        targetTree.push({
          nodeKind: "sweep",
          sweep: {
            id: node.id,
            label: typeof node.label === "string" ? node.label : "",
            enabled: active,
            nodeEnabled,
            ancestorsEnabled: enabled,
            notes: typeof node.notes === "string" ? node.notes : null,
            source: typeof node.source === "string" ? node.source : null,
            axes,
            combinator: rawCombinator,
            state_policy: statePolicy,
            invalidation_scope: parseInvalidationScope(node.invalidation_scope),
            field_retention: fieldRetention,
            adaptive_bisection: parseAdaptiveBisection(node.adaptive_bisection),
            compute_routing: parseComputeRouting(node.compute_routing),
            groupIds: [...groups],
            children: childTree,
            rawNode: node,
          },
        });
      } else if (node.node_kind === "primitive" || node.node_kind === "macro") {
        const rawPayload = node.node_kind === "macro" ? node.config : node.payload;
        const payload = record(rawPayload === undefined ? {} : rawPayload);
        const stageKind =
          node.node_kind === "primitive" ? node.stage_kind : node.macro_kind;
        if (!payload || typeof stageKind !== "string" || !stageKind.trim()) {
          return "Malformed study pipeline stage payload or kind.";
        }
        const entryIndex = entries.length;
        const entry: StudyStageSourceEntry = {
          payload,
          queueId: node.id,
          label: typeof node.label === "string" ? node.label : null,
          stageKind:
            node.node_kind === "macro" ? `macro:${stageKind}` : stageKind,
          enabled: active,
          nodeEnabled,
          ancestorsEnabled: enabled,
          groupIds: [...groups],
        };
        entries.push(entry);
        targetTree.push({
          nodeKind: "stage",
          entryIndex,
          entry,
        });
      } else {
        return "Unsupported study pipeline node kind.";
      }
    }
    return null;
  };
  const error = visit(nodes, true, [], treeNodes);
  if (error) return fail(error);
  return {
    kind: "pipeline",
    entries,
    error: null,
    ...(treeNodes.length > 0 ? { treeNodes } : {}),
  };
}
