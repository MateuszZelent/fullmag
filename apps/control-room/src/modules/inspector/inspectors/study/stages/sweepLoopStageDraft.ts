import type {
  StudyPipelineAdaptiveBisectionPolicy,
  StudyPipelineModalFieldRetentionKind,
  StudyPipelineModalFieldRetentionPolicy,
  StudyPipelineSweepAxisGenerator,
  StudyPipelineSweepAxisSnapshot,
  StudyPipelineSweepCarryPort,
  StudyPipelineSweepCombinator,
  StudyPipelineSweepComputeRouting,
  StudyPipelineSweepInvalidationScope,
  StudyPipelineSweepNodeSnapshot,
  StudyPipelineSweepStatePolicy,
  StudyPipelineTreeNode,
} from "@/shared/domain/study/studyStageSource";
import {
  computeSweepAxisCaseCount,
  detectCoerciveOrReversingFieldScan,
  expandSweepAxisGeneratorValuesSi,
  formatSweepLoopDefaultLabel,
  MAX_SWEEP_WORKERS,
  MU0_T_PER_APM,
  normalizeWireDisplayUnit,
  siToDisplayValue,
  SWEEP_SHA256_HEX_RE,
  validateSweepAxes,
} from "@/shared/domain/study/sweepLoopModel";

import type { InspectorNotice } from "../../../template";
import type { StudyPipelineSweepPatchInput } from "../../../panels/StudyStageAuthoringModel";


const NON_EXECUTABLE_CONFIG_STAGE_KINDS = new Set([
  "set_field",
  "set_current",
  "set_transport_current",
  "set_spin_torque_enabled",
  "add_field_drive",
  "add_mask_field_drive",
  "update_mask_field_drive",
  "remove_field_drive",
  "table_autosave",
  "autosave",
]);

export interface SweepChildStageDescriptor {
  id: string;
  kind: string;
  payload?: Record<string, unknown>;
}

export interface SweepLoopStageTestSnapshot {
  id: string;
  label: string;
  enabled: boolean;
  axes: StudyPipelineSweepAxisSnapshot[];
  combinator: StudyPipelineSweepCombinator;
  state_policy: StudyPipelineSweepStatePolicy;
  invalidation_scope?: StudyPipelineSweepInvalidationScope | null;
  field_retention: StudyPipelineModalFieldRetentionPolicy;
  adaptive_bisection?: StudyPipelineAdaptiveBisectionPolicy | null;
  compute_routing?: StudyPipelineSweepComputeRouting | null;
  childStageIds?: readonly string[];
  childStages?: readonly SweepChildStageDescriptor[];
  hasStatelessDownstreamStage?: boolean;
}

export interface SweepPilotRunRequest {
  sweepId: string;
  caseIndex: 0;
  label: string;
  partition: string;
  pilotFirst: boolean;
}

export interface SweepLoopStageDraft {
  sweepId: string;
  label: string;
  enabled: boolean;
  axes: StudyPipelineSweepAxisSnapshot[];
  combinator: StudyPipelineSweepCombinator;
  statePolicyKind: "independent" | "continuation" | "pipelined_continuation";
  seedKind: "authored_initial_state" | "pinned_artifact";
  seedArtifactId: string;
  seedContentSha256: string;
  sequentialPrefixStageId: string;
  retentionPolicy: StudyPipelineModalFieldRetentionKind;
  retentionTopK: number;
  retentionStride: number;
  storeEquilibriumM: boolean;
  hasAdaptiveBisection: boolean;
  adaptiveEnabled: boolean;
  adaptiveMaxDepth: number;
  adaptiveMaxAdditionalCases: number;
  adaptiveMinStepSi: number;
  adaptiveOverlapTrigger: number;
  adaptiveEquilibriumJumpTrigger: number;
  adaptiveSoftModeFrequencyHz: number | null;
  adaptiveHolonomyTrigger: boolean;
  hasComputeRouting: boolean;
  routingTarget: "auto" | "local" | "microlab_pool";
  routingDefaultRaw: string;
  routingStageKindRoutes: Readonly<Record<string, string>>;
  maxWorkers: number;
  invalidationScopeOverride: StudyPipelineSweepInvalidationScope | null;
  childStageIds: readonly string[];
  childStages: readonly SweepChildStageDescriptor[];
  hasStatelessDownstreamStage: boolean;
  carryPorts: readonly StudyPipelineSweepCarryPort[];
  rollbackSupervisor: Record<string, unknown> | null;
}

function collectSweepChildStageMetadata(
  children: readonly StudyPipelineTreeNode[],
): {
  childStageIds: string[];
  childStages: SweepChildStageDescriptor[];
  hasStatelessDownstreamStage: boolean;
} {
  const childStageIds: string[] = [];
  const childStages: SweepChildStageDescriptor[] = [];
  let hasStatelessDownstreamStage = false;
  const visit = (nodes: readonly StudyPipelineTreeNode[]) => {
    for (const node of nodes) {
      if (node.nodeKind === "stage") {
        const kind = (node.entry.stageKind ?? "").toLowerCase();
        if (node.entry.queueId) {
          childStageIds.push(node.entry.queueId);
          childStages.push({ id: node.entry.queueId, kind, payload: node.entry.payload });
        }
        if (kind === "eigenmodes" || kind === "frequency_response") {
          hasStatelessDownstreamStage = true;
        }
      } else if (node.nodeKind === "group") {
        visit(node.children);
      }
    }
  };
  visit(children);
  return { childStageIds, childStages, hasStatelessDownstreamStage };
}

export function pickDefaultSequentialPrefixStageId(
  childStages: readonly SweepChildStageDescriptor[],
  childStageIds: readonly string[],
): string {
  const relaxStage = childStages.find((s) => s.kind === "relax");
  if (relaxStage) return relaxStage.id;
  const firstExecutable = childStages.find(
    (s) => !NON_EXECUTABLE_CONFIG_STAGE_KINDS.has(s.kind),
  );
  if (firstExecutable) return firstExecutable.id;
  const idMatch = childStageIds.find(
    (id) => !id.toLowerCase().includes("set_field"),
  );
  return idMatch ?? "eq";
}

function normalizeRoutingTarget(
  raw: string | undefined,
): "auto" | "local" | "microlab_pool" {
  const lower = (raw ?? "auto").trim().toLowerCase();
  if (lower === "local") return "local";
  if (lower === "microlab_pool" || lower.startsWith("pcss")) {
    return "microlab_pool";
  }
  return "auto";
}

export function defaultWireRoutingForTarget(
  target: "auto" | "local" | "microlab_pool",
): string {
  if (target === "microlab_pool") return "pcss_per_compute";
  return target;
}

export function draftFromSweepSnapshot(
  snapshot: SweepLoopStageTestSnapshot,
): SweepLoopStageDraft {
  const policy = snapshot.state_policy;
  const seed = policy.kind === "independent" ? policy.seed : undefined;
  const carryPorts =
    policy.kind === "continuation" || policy.kind === "pipelined_continuation"
      ? (policy.carry_ports ?? [])
      : [];
  const rollbackSupervisor =
    policy.kind === "continuation" || policy.kind === "pipelined_continuation"
      ? (policy.rollback_supervisor ?? null)
      : null;
  const childStages =
    snapshot.childStages ??
    (snapshot.childStageIds ?? []).map((id) => ({
      id,
      kind: id.toLowerCase().includes("set_field")
        ? "set_field"
        : id.toLowerCase().includes("relax")
          ? "relax"
          : id.toLowerCase().includes("eigen")
            ? "eigenmodes"
            : "run",
    }));
  const childStageIds =
    snapshot.childStageIds ?? childStages.map((s) => s.id);
  const sequentialPrefixStageId =
    policy.kind === "pipelined_continuation"
      ? policy.sequential_prefix_until_stage_id
      : pickDefaultSequentialPrefixStageId(childStages, childStageIds);
  const bisection = snapshot.adaptive_bisection;
  const routing = snapshot.compute_routing;

  return {
    sweepId: snapshot.id,
    label: snapshot.label,
    enabled: snapshot.enabled,
    axes: snapshot.axes.map((axis) => ({
      ...axis,
      display_unit: axis.display_unit
        ? normalizeWireDisplayUnit(axis.display_unit)
        : null,
      values_si: [...axis.values_si],
      generator:
        axis.generator.kind === "explicit_list"
          ? { kind: "explicit_list", values_si: [...axis.generator.values_si] }
          : { ...axis.generator },
    })),
    combinator: snapshot.combinator,
    statePolicyKind: policy.kind,
    seedKind: seed?.kind ?? "authored_initial_state",
    seedArtifactId: seed?.kind === "pinned_artifact" ? seed.artifact_id : "",
    seedContentSha256:
      seed?.kind === "pinned_artifact" ? seed.content_sha256 : "",
    sequentialPrefixStageId,
    retentionPolicy: snapshot.field_retention.policy,
    retentionTopK: snapshot.field_retention.top_k ?? 6,
    retentionStride: snapshot.field_retention.stride ?? 2,
    storeEquilibriumM: snapshot.field_retention.store_equilibrium_m,
    hasAdaptiveBisection: bisection != null,
    adaptiveEnabled: bisection?.enabled ?? false,
    adaptiveMaxDepth: bisection?.max_depth ?? 3,
    adaptiveMaxAdditionalCases: bisection?.max_additional_cases ?? 16,
    adaptiveMinStepSi: bisection?.min_step_si ?? 1e-3 / MU0_T_PER_APM,
    adaptiveOverlapTrigger: bisection?.overlap_trigger_threshold ?? 0.75,
    adaptiveEquilibriumJumpTrigger: bisection?.equilibrium_jump_trigger ?? 0.15,
    adaptiveSoftModeFrequencyHz: bisection?.soft_mode_frequency_hz ?? null,
    adaptiveHolonomyTrigger: bisection?.holonomy_trigger ?? true,
    hasComputeRouting: routing != null,
    routingTarget: normalizeRoutingTarget(routing?.default),
    routingDefaultRaw: routing?.default ?? "auto",
    routingStageKindRoutes: routing?.stage_kind_routes
      ? { ...routing.stage_kind_routes }
      : {},
    maxWorkers: routing?.max_workers ?? 8,
    invalidationScopeOverride: snapshot.invalidation_scope ?? null,
    childStageIds,
    childStages,
    hasStatelessDownstreamStage: snapshot.hasStatelessDownstreamStage ?? true,
    carryPorts,
    rollbackSupervisor,
  };
}

export function draftFromPipelineSweepNode(
  node: StudyPipelineSweepNodeSnapshot,
): SweepLoopStageDraft {
  const meta = collectSweepChildStageMetadata(node.children);
  return draftFromSweepSnapshot({
    id: node.id,
    label: node.label,
    enabled: node.nodeEnabled,
    axes: node.axes,
    combinator: node.combinator,
    state_policy: node.state_policy,
    invalidation_scope: node.invalidation_scope,
    field_retention: node.field_retention,
    adaptive_bisection: node.adaptive_bisection,
    compute_routing: node.compute_routing,
    childStageIds: meta.childStageIds,
    childStages: meta.childStages,
    hasStatelessDownstreamStage: meta.hasStatelessDownstreamStage,
  });
}

export function createFallbackSweepDraft(sweepId: string): SweepLoopStageDraft {
  const startSi = 10e-3 / MU0_T_PER_APM;
  const stopSi = 300e-3 / MU0_T_PER_APM;
  const generator: StudyPipelineSweepAxisGenerator = {
    kind: "linspace",
    start_si: startSi,
    stop_si: stopSi,
    count: 11,
  };
  const values = expandSweepAxisGeneratorValuesSi(generator).values;
  return draftFromSweepSnapshot({
    id: sweepId,
    label: "Bias Field Sweep",
    enabled: true,
    axes: [
      {
        name: "B_x",
        target_path: "interactions.zeeman.field_a_per_m[0]",
        generator,
        si_unit: "A/m",
        display_unit: "mT",
        values_si: values,
      },
    ],
    combinator: "product",
    state_policy: {
      kind: "pipelined_continuation",
      carry_ports: [
        {
          from_stage_id: "relax_1",
          from_port: "final_state",
          to_stage_id: "relax_1",
          to_port: "initial_state",
        },
      ],
      sequential_prefix_until_stage_id: "relax_1",
    },
    invalidation_scope: "equilibrium_fixed_mesh",
    field_retention: {
      policy: "top_modes",
      top_k: 6,
      store_equilibrium_m: true,
    },
    compute_routing: {
      default: "pcss_per_compute",
      max_workers: 8,
    },
    childStages: [
      { id: "set_field_1", kind: "set_field" },
      { id: "relax_1", kind: "relax" },
      { id: "eigen_1", kind: "eigenmodes" },
    ],
    hasStatelessDownstreamStage: true,
  });
}

export function statePolicyFromDraft(
  draft: SweepLoopStageDraft,
): StudyPipelineSweepStatePolicy {
  if (draft.statePolicyKind === "independent") {
    return {
      kind: "independent",
      seed:
        draft.seedKind === "pinned_artifact"
          ? {
              kind: "pinned_artifact",
              artifact_id: draft.seedArtifactId.trim(),
              content_sha256: draft.seedContentSha256.trim(),
            }
          : { kind: "authored_initial_state" },
    };
  }
  if (draft.statePolicyKind === "continuation") {
    return {
      kind: "continuation",
      carry_ports: [...draft.carryPorts],
      rollback_supervisor: draft.rollbackSupervisor,
    };
  }
  return {
    kind: "pipelined_continuation",
    carry_ports: [...draft.carryPorts],
    rollback_supervisor: draft.rollbackSupervisor,
    sequential_prefix_until_stage_id: draft.sequentialPrefixStageId.trim(),
  };
}

export function fieldRetentionFromDraft(
  draft: SweepLoopStageDraft,
): StudyPipelineModalFieldRetentionPolicy {
  return {
    policy: draft.retentionPolicy,
    top_k:
      draft.retentionPolicy === "top_modes"
        ? Math.max(1, Math.round(draft.retentionTopK))
        : null,
    stride:
      draft.retentionPolicy === "stride"
        ? Math.max(1, Math.round(draft.retentionStride))
        : null,
    store_equilibrium_m: draft.storeEquilibriumM,
  };
}

export function collectSweepValidationErrors(
  draft: SweepLoopStageDraft,
): string[] {
  const errors: string[] = [];

  const axesCheck = validateSweepAxes(draft.axes, draft.combinator);
  errors.push(...axesCheck.errors);

  if (
    draft.statePolicyKind === "pipelined_continuation" &&
    !draft.sequentialPrefixStageId.trim()
  ) {
    errors.push(
      "Pipelined continuation requires a non-empty sequential_prefix_until_stage_id.",
    );
  }

  if (
    draft.statePolicyKind === "independent" &&
    draft.seedKind === "pinned_artifact"
  ) {
    if (!draft.seedArtifactId.trim()) {
      errors.push("Pinned artifact seed requires a non-empty artifact_id.");
    }
    if (!SWEEP_SHA256_HEX_RE.test(draft.seedContentSha256.trim())) {
      errors.push(
        "Pinned artifact seed content_sha256 must be a 64-character hex SHA-256 digest.",
      );
    }
  }

  if (draft.retentionPolicy === "top_modes" && (!Number.isInteger(draft.retentionTopK) || draft.retentionTopK < 1)) {
    errors.push("field_retention.top_k must be an integer >= 1.");
  }

  if (draft.retentionPolicy === "stride" && (!Number.isInteger(draft.retentionStride) || draft.retentionStride < 1)) {
    errors.push("field_retention.stride must be an integer >= 1.");
  }

  if (
    draft.adaptiveEnabled &&
    (!Number.isFinite(draft.adaptiveMinStepSi) || draft.adaptiveMinStepSi <= 0)
  ) {
    errors.push(
      "adaptive_bisection.min_step_si must be finite and strictly positive when enabled.",
    );
  }

  return errors;
}

export function draftToSweepPatchInput(
  draft: SweepLoopStageDraft,
): StudyPipelineSweepPatchInput {
  const axes = draft.axes.map((axis) => {
    const expanded = expandSweepAxisGeneratorValuesSi(axis.generator);
    return {
      ...axis,
      display_unit: axis.display_unit
        ? normalizeWireDisplayUnit(axis.display_unit)
        : null,
      values_si: expanded.error ? [...axis.values_si] : expanded.values,
    };
  });

  const patch: StudyPipelineSweepPatchInput = {
    id: draft.sweepId,
    label:
      draft.label.trim() ||
      formatSweepLoopDefaultLabel(
        axes,
        computeSweepAxisCaseCount(axes, draft.combinator).count,
      ),
    enabled: draft.enabled,
    axes,
    combinator: draft.combinator,
    state_policy: statePolicyFromDraft(draft),
    invalidation_scope: draft.invalidationScopeOverride,
    field_retention: fieldRetentionFromDraft(draft),
  };

  if (draft.hasAdaptiveBisection) {
    patch.adaptive_bisection = {
      enabled: draft.adaptiveEnabled,
      max_depth: Math.max(1, Math.min(8, Math.round(draft.adaptiveMaxDepth))),
      max_additional_cases: Math.max(
        1,
        Math.min(512, Math.round(draft.adaptiveMaxAdditionalCases)),
      ),
      min_step_si: draft.adaptiveEnabled ? draft.adaptiveMinStepSi : null,
      overlap_trigger_threshold: draft.adaptiveOverlapTrigger,
      equilibrium_jump_trigger: draft.adaptiveEquilibriumJumpTrigger,
      soft_mode_frequency_hz: draft.adaptiveSoftModeFrequencyHz,
      holonomy_trigger: draft.adaptiveHolonomyTrigger,
    };
  }

  if (draft.hasComputeRouting) {
    patch.compute_routing = {
      default:
        draft.routingDefaultRaw.trim() ||
        defaultWireRoutingForTarget(draft.routingTarget),
      stage_kind_routes:
        Object.keys(draft.routingStageKindRoutes).length > 0
          ? { ...draft.routingStageKindRoutes }
          : undefined,
      max_workers: Math.max(
        1,
        Math.min(MAX_SWEEP_WORKERS, Math.round(draft.maxWorkers)),
      ),
    };
  }

  return patch;
}

export function estimate3DStorageLabel(
  totalCases: number,
  outerAxisLen: number,
  retention: StudyPipelineModalFieldRetentionPolicy,
): string {
  if (totalCases <= 0) return "0 MB";
  const modesPerRetainedCase =
    retention.policy === "spectrum_only"
      ? 0
      : retention.policy === "top_modes"
        ? Math.max(1, retention.top_k ?? 1)
        : 12;
  let retainedCaseCount = totalCases;
  if (retention.policy === "spectrum_only") {
    retainedCaseCount = 0;
  } else if (retention.policy === "stride") {
    const stride = Math.max(1, retention.stride ?? 1);
    const outerLen = Math.max(0, Math.min(totalCases, outerAxisLen));
    const retainedOuterCount =
      outerLen <= 0
        ? 0
        : Math.floor((outerLen - 1) / stride) +
          1 +
          ((outerLen - 1) % stride !== 0 ? 1 : 0);
    const innerLen =
      outerLen > 0 ? Math.max(1, Math.round(totalCases / outerLen)) : 1;
    retainedCaseCount = Math.min(totalCases, retainedOuterCount * innerLen);
  }
  const eqMb = retention.store_equilibrium_m ? totalCases * 0.2 : 0;
  const modalMb = retainedCaseCount * modesPerRetainedCase * 0.45;
  const totalMb = eqMb + modalMb;
  if (totalMb >= 1024) return `~${(totalMb / 1024).toFixed(2)} GB`;
  return `~${totalMb.toFixed(1)} MB`;
}

function formatPyFloat(val: number): string {
  if (!Number.isFinite(val)) return "0.0";
  const rounded = Number(val.toPrecision(6));
  const text = String(rounded);
  return text.includes(".") || text.includes("e") || text.includes("E")
    ? text
    : `${text}.0`;
}

/**
 * Generates a canonical Task 3 Python DSL snippet compatible with
 * `fullmag.model.sweep` (`fm.SweepAxis`, `fm.SweepStatePolicy`,
 * `fm.FieldRetention`, `fm.SweepComputeRouting`) and `study.sweep(...)`.
 */
function pythonLiteral(value: unknown): string {
  if (value === null || value === undefined) return "None";
  if (typeof value === "boolean") return value ? "True" : "False";
  if (Array.isArray(value)) return `[${value.map(pythonLiteral).join(", ")}]`;
  if (typeof value === "object") {
    return `{${Object.entries(value).map(([key, item]) => `${JSON.stringify(key)}: ${pythonLiteral(item)}`).join(", ")}}`;
  }
  return JSON.stringify(value) ?? "None";
}

export function buildSweepPythonSnippet(draft: SweepLoopStageDraft): string {
  const axesLines = draft.axes.map((axis) => {
    const g = axis.generator;
    const wireUnit =
      normalizeWireDisplayUnit(axis.display_unit ?? axis.si_unit) || axis.si_unit;
    let valuesExpr: string;
    if (g.kind === "linspace") {
      const s = siToDisplayValue(g.start_si, axis.si_unit, wireUnit);
      const e = siToDisplayValue(g.stop_si, axis.si_unit, wireUnit);
      valuesExpr = `fm.linspace(${formatPyFloat(s)}, ${formatPyFloat(e)}, ${g.count})`;
    } else if (g.kind === "logspace") {
      const s = siToDisplayValue(g.start_si, axis.si_unit, wireUnit);
      const e = siToDisplayValue(g.stop_si, axis.si_unit, wireUnit);
      valuesExpr = `fm.logspace(${formatPyFloat(s)}, ${formatPyFloat(e)}, ${g.count})`;
    } else if (g.kind === "symmetric_loop") {
      const peak = siToDisplayValue(g.peak_si, axis.si_unit, wireUnit);
      valuesExpr = `fm.symmetric_loop(${formatPyFloat(peak)}, points_per_branch=${g.points_per_branch})`;
    } else {
      const vals = g.values_si
        .map((v) => formatPyFloat(siToDisplayValue(v, axis.si_unit, wireUnit)))
        .join(", ");
      valuesExpr = `[${vals}]`;
    }
    return `        fm.SweepAxis(${JSON.stringify(axis.name)}, ${valuesExpr}, unit=${JSON.stringify(wireUnit)}, target_path=${JSON.stringify(axis.target_path)}),`;
  });

  const response = draft.childStages.find(stage => stage.kind === "frequency_response");
  const isSimpleFmr = draft.childStages.length === 2 &&
    draft.childStages[0]?.kind === "relax" && response?.payload != null &&
    Array.isArray(response.payload.frequency_values_hz);
  if (response && !isSimpleFmr) {
    return "# This sweep contains additional or unsupported stages. Export the full study to preserve them.";
  }
  let statePolicyExpr: string;
  if (draft.statePolicyKind === "independent") {
    if (draft.seedKind === "pinned_artifact") {
      statePolicyExpr = `fm.SweepStatePolicy.independent(seed=fm.SweepInitialStateSeed.pinned_artifact(artifact_id=${JSON.stringify(draft.seedArtifactId.trim())}, content_sha256=${JSON.stringify(draft.seedContentSha256.trim())}))`;
    } else {
      statePolicyExpr = "fm.SweepStatePolicy.independent()";
    }
  } else if (draft.statePolicyKind === "continuation") {
    statePolicyExpr = "fm.SweepStatePolicy.continuation()";
  } else {
    const carry = isSimpleFmr && draft.carryPorts.length
      ? `, carry_ports=[${draft.carryPorts.map(port =>
          `fm.PortCarryRule(${Object.entries(port).map(([key, value]) => `${key}=${pythonLiteral(value)}`).join(", ")})`
        ).join(", ")}]` : "";
    statePolicyExpr = `fm.SweepStatePolicy.pipelined_continuation(sequential_prefix_until_stage_id=${JSON.stringify(draft.sequentialPrefixStageId.trim())}${carry})`;
  }

  const eqFlag = draft.storeEquilibriumM ? "True" : "False";
  let retentionExpr: string;
  if (draft.retentionPolicy === "top_modes") {
    retentionExpr = `fm.FieldRetention.top_modes(${Math.max(1, Math.round(draft.retentionTopK))}, store_equilibrium_m=${eqFlag})`;
  } else if (draft.retentionPolicy === "stride") {
    retentionExpr = `fm.FieldRetention.stride(${Math.max(1, Math.round(draft.retentionStride))}, store_equilibrium_m=${eqFlag})`;
  } else if (draft.retentionPolicy === "spectrum_only") {
    retentionExpr = `fm.FieldRetention.spectrum_only(store_equilibrium_m=${eqFlag})`;
  } else {
    retentionExpr = `fm.FieldRetention.all(store_equilibrium_m=${eqFlag})`;
  }

  const extraArgs: string[] = [];
  if (draft.hasComputeRouting) {
    const routesEntries = Object.entries(draft.routingStageKindRoutes);
    const routesPart =
      routesEntries.length > 0
        ? `, stage_kind_routes=${JSON.stringify(draft.routingStageKindRoutes)}`
        : "";
    extraArgs.push(
      `    compute_routing=fm.SweepComputeRouting(default=${JSON.stringify(draft.routingDefaultRaw.trim() || defaultWireRoutingForTarget(draft.routingTarget))}${routesPart}, max_workers=${Math.max(1, Math.min(MAX_SWEEP_WORKERS, Math.round(draft.maxWorkers)))}),`,
    );
  }

  const primaryAxisName = draft.axes[0]?.name || "param_1";
  let stageLines: string[];
  if (isSimpleFmr && response?.payload) {
    const relax = draft.childStages[0];
    const rp = relax.payload ?? {};
    const fp = response.payload;
    const relaxArgs: Array<[string, unknown]> = [["stage_id", relax.id]];
    if (rp.algorithm !== undefined) relaxArgs.push(["algorithm", rp.algorithm]);
    if (rp.torque_tolerance_apm !== undefined) relaxArgs.push(["tol", Number(rp.torque_tolerance_apm)]);
    if (rp.max_steps !== undefined) relaxArgs.push(["max_steps", Number(rp.max_steps)]);
    const responseArgs: Array<[string, unknown]> = [
      ["stage_id", response.id], ["frequencies_hz", fp.frequency_values_hz],
    ];
    const fields: Array<[string, string, string]> = [
      ["excitation_field_au_per_m", "frequency_excitation_field_au_per_m", "excitation_field_au_per_m"],
      ["excitation_phase_rad", "frequency_excitation_phase_rad", "excitation_phase_rad"],
      ["observable", "frequency_observable", "observable"],
      ["equilibrium_source", "frequency_equilibrium_source", "equilibrium_source"],
      ["include_demag", "frequency_include_demag", "include_demag"],
      ["damping_policy", "frequency_damping_policy", "damping_policy"],
      ["normalization", "frequency_normalization", "normalization"],
      ["bc", "frequency_spin_wave_bc", "bc"],
      ["magnetostatic_bc", "frequency_magnetostatic_bc", "magnetostatic_bc"],
      ["solver_method", "frequency_solver_method", "solver_method"],
      ["k_vector", "frequency_k_vector", "k_vector"],
      ["k_sampling", "frequency_k_sampling", "k_sampling"],
    ];
    for (const [arg, primary, fallback] of fields) {
      const value = fp[primary] ?? fp[fallback];
      if (value !== undefined) responseArgs.push([arg, value]);
    }
    const args = (entries: Array<[string, unknown]>) =>
      entries.map(([key, value]) => `${key}=${pythonLiteral(value)}`).join(", ");
    stageLines = [
      `    study.stages.add_relax(${args(relaxArgs)})`,
      `    study.stages.add_frequency_response(${args(responseArgs)})`,
    ];
  } else {
    stageLines = [
      `    study.b_ext(sw.${primaryAxisName}, 0.0, 0.0)`,
      "    study.stages.add_relax(tolT=1e-4)",
      "    study.stages.add_eigenmodes(count=12)",
    ];
  }
  const lines = [
    "with study.sweep(",
    `    ${JSON.stringify(draft.sweepId)},`,
    `    label=${JSON.stringify(draft.label || draft.sweepId)},`,
    "    axes=[",
    ...axesLines,
    "    ],",
    `    combinator=${JSON.stringify(draft.combinator)},`,
    `    state_policy=${statePolicyExpr},`,
    `    field_retention=${retentionExpr},`,
    ...extraArgs,
    ") as sw:",
    ...stageLines,
  ];
  return lines.join("\n");
}

export function buildSweepLoopNotices(
  draft: SweepLoopStageDraft,
  lastAuthoringError: string | null,
): InspectorNotice<SweepLoopStageDraft>[] {
  const notices: InspectorNotice<SweepLoopStageDraft>[] = [];

  if (lastAuthoringError) {
    notices.push({
      id: "authoring-error",
      tone: "err",
      title: "Unable to save sweep loop",
      text: lastAuthoringError,
    });
  }

  const axesValidation = validateSweepAxes(draft.axes, draft.combinator);
  for (let i = 0; i < axesValidation.errors.length; i += 1) {
    notices.push({
      id: `axes-validation-error-${i}`,
      tone: "err",
      title: "Invalid sweep axis definition",
      text: axesValidation.errors[i]!,
    });
  }

  if (
    draft.statePolicyKind === "pipelined_continuation" &&
    !draft.sequentialPrefixStageId.trim()
  ) {
    notices.push({
      id: "pipelined-prefix-missing",
      tone: "err",
      title: "Sequential prefix stage required",
      text: "Pipelined continuation must specify sequential_prefix_until_stage_id (e.g. the Relax equilibrium stage).",
      focusFieldKey: "sequentialPrefixStageId",
    });
  }

  if (
    draft.statePolicyKind === "independent" &&
    draft.seedKind === "pinned_artifact"
  ) {
    if (!draft.seedArtifactId.trim()) {
      notices.push({
        id: "seed-artifact-missing",
        tone: "err",
        title: "Pinned artifact ID required",
        text: "Specify an artifact_id for pinned_artifact initial state seeding.",
        focusFieldKey: "seedArtifactId",
      });
    }
    if (!SWEEP_SHA256_HEX_RE.test(draft.seedContentSha256.trim())) {
      notices.push({
        id: "seed-sha256-invalid",
        tone: "err",
        title: "Valid SHA-256 digest required",
        text: "Pinned artifact seed requires a 64-character hexadecimal content_sha256 digest.",
        focusFieldKey: "seedContentSha256",
      });
    }
  }

  if (
    draft.adaptiveEnabled &&
    (!Number.isFinite(draft.adaptiveMinStepSi) || draft.adaptiveMinStepSi <= 0)
  ) {
    notices.push({
      id: "adaptive-min-step-invalid",
      tone: "err",
      title: "Minimum adaptive step required",
      text: "adaptive_bisection.min_step_si must be finite and strictly positive when adaptive refinement is enabled.",
      focusFieldKey: "adaptiveMinStepSi",
    });
  }

  // Physics warning: coercive / reversing / descending field scan with independent state policy
  const coercive = detectCoerciveOrReversingFieldScan(draft.axes);
  if (coercive.isCoerciveScan && draft.statePolicyKind === "independent") {
    const recommended = draft.hasStatelessDownstreamStage
      ? "pipelined_continuation"
      : "continuation";
    notices.push({
      id: "coercive-independent-warning",
      tone: "warn",
      title: "Independent parallelization breaks hysteresis history",
      text: `${coercive.reason} Selecting independent resets magnetization history on the hysteresis loop at every case; use continuation or pipelined_continuation to preserve causal branch evolution.`,
      focusFieldKey: "statePolicyKind",
      quickFix: {
        label:
          recommended === "pipelined_continuation"
            ? "Switch to Pipelined Continuation"
            : "Switch to Continuation",
        onApply: (ctx) => {
          ctx.patchDraft({
            statePolicyKind: recommended,
            ...(recommended === "pipelined_continuation" &&
            !ctx.draft.sequentialPrefixStageId.trim()
              ? {
                  sequentialPrefixStageId: pickDefaultSequentialPrefixStageId(
                    ctx.draft.childStages,
                    ctx.draft.childStageIds,
                  ),
                }
              : {}),
          });
        },
      },
    });
  }

  // Pure continuation parallelism clamping notice
  if (draft.statePolicyKind === "continuation" && draft.maxWorkers > 1) {
    notices.push({
      id: "continuation-serial-clamp",
      tone: "warn",
      title: "Pure continuation clamps workers to serial execution",
      text: `Requested max_workers = ${draft.maxWorkers}, but pure single-branch continuation executes serially so the orchestrator clamps effective_max_workers = 1 (pure_continuation_chain_serial).`,
      focusFieldKey: "maxWorkers",
      ...(draft.hasStatelessDownstreamStage
        ? {
            quickFix: {
              label: "Switch to Pipelined Continuation",
              onApply: (ctx) => {
                ctx.patchDraft({
                  statePolicyKind: "pipelined_continuation",
                  ...(!ctx.draft.sequentialPrefixStageId.trim()
                    ? {
                        sequentialPrefixStageId: pickDefaultSequentialPrefixStageId(
                          ctx.draft.childStages,
                          ctx.draft.childStageIds,
                        ),
                      }
                    : {}),
                });
              },
            },
          }
        : {}),
    });
  }

  return notices;
}

