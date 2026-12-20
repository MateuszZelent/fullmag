"use client";

import {
  Cpu,
  Database,
  Eye,
  FileCode2,
  GitBranch,
  Layers,
  Play,
  Plus,
  SlidersHorizontal,
  Table2,
  Trash2,
} from "lucide-react";
import { useContext, useMemo, useRef, useState } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  findSweepNodeInTree,
  readStudyStageSource,
  type StudyPipelineAdaptiveBisectionPolicy,
  type StudyPipelineModalFieldRetentionKind,
  type StudyPipelineModalFieldRetentionPolicy,
  type StudyPipelineSweepAxisGenerator,
  type StudyPipelineSweepAxisSnapshot,
  type StudyPipelineSweepCarryPort,
  type StudyPipelineSweepCombinator,
  type StudyPipelineSweepComputeRouting,
  type StudyPipelineSweepInvalidationScope,
  type StudyPipelineSweepNodeSnapshot,
  type StudyPipelineSweepStatePolicy,
  type StudyPipelineTreeNode,
} from "@/shared/domain/study/studyStageSource";
import {
  CANONICAL_SWEEP_SI_UNITS,
  computeEffectiveSweepParallelism,
  computeSweepAxisCaseCount,
  detectCoerciveOrReversingFieldScan,
  displayToSiValue,
  displayUnitsForSiUnit,
  expandSweepAxisGeneratorValuesSi,
  formatDisplayUnitUiLabel,
  formatFieldRetentionLabel,
  formatInvalidationScopeLabel,
  formatStatePolicyLabel,
  formatSweepLoopDefaultLabel,
  formatSweepPolicyBadge,
  inferSweepInvalidationScope,
  MAX_SWEEP_WORKERS,
  MU0_T_PER_APM,
  normalizeWireDisplayUnit,
  resolveAxisSampleCount,
  siToDisplayValue,
  SWEEP_SHA256_HEX_RE,
  validateSweepAxes,
  type SweepExpandedCaseRow,
} from "@/shared/domain/study/sweepLoopModel";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";
import { runScopedViewTransition } from "@/shared/utils/scopedViewTransition";
import { useEditableRowKeys } from "@/shared/utils/useEditableRowKeys";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import type {
  InspectorFact,
  InspectorNotice,
  InspectorSpec,
} from "../../../template";
import type { StudyPipelineSweepPatchInput } from "../../../panels/StudyStageAuthoringModel";
import { useKernelStudyAuthoring } from "../../../panels/study/useConnectedStudyAuthoring";
import { StageSpecHost } from "../../../panels/stages/StageSharedControls";
import { stageBreadcrumbs } from "./stageShared";
import { SweepCasePreviewTable } from "./SweepCasePreviewTable";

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
          childStages.push({ id: node.entry.queueId, kind });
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

function pickDefaultSequentialPrefixStageId(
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

function defaultWireRoutingForTarget(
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

function draftFromPipelineSweepNode(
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

function createFallbackSweepDraft(sweepId: string): SweepLoopStageDraft {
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

function statePolicyFromDraft(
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

function fieldRetentionFromDraft(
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

function estimate3DStorageLabel(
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
    statePolicyExpr = `fm.SweepStatePolicy.pipelined_continuation(sequential_prefix_until_stage_id=${JSON.stringify(draft.sequentialPrefixStageId.trim())})`;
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
    `    study.b_ext(sw.${primaryAxisName}, 0.0, 0.0)`,
    "    study.stages.add_relax(tolT=1e-4)",
    "    study.stages.add_eigenmodes(count=12)",
  ];
  return lines.join("\n");
}

function buildSweepLoopNotices(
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

function formatEditableNumber(value: number): string {
  if (!Number.isFinite(value)) return "";
  return String(Number(value.toPrecision(6)));
}

/**
 * Controlled numeric text input that preserves intermediate editing states
 * like `""`, `"-"`, or `"-300."` without clobbering them to `0`, while staying
 * synchronized when the external value or display unit changes (e.g. Revert).
 */
function AxisNumericTextInput({
  ariaLabel,
  displayValue,
  onCommitDisplayNumber,
}: {
  ariaLabel: string;
  displayValue: number;
  onCommitDisplayNumber: (nextDisplayValue: number) => void;
}) {
  const formattedProp = formatEditableNumber(displayValue);
  const [editing, setEditing] = useState<{
    source: string;
    text: string;
  } | null>(null);

  const inputValue =
    editing && editing.source === formattedProp ? editing.text : formattedProp;

  return (
    <Input
      aria-label={ariaLabel}
      inputMode="decimal"
      type="text"
      value={inputValue}
      onBlur={() => {
        setEditing(null);
      }}
      onChange={(e) => {
        const raw = e.target.value;
        const trimmed = raw.trim();
        const isPartial =
          trimmed === "" ||
          trimmed === "-" ||
          trimmed === "+" ||
          trimmed === "." ||
          trimmed === "-." ||
          trimmed === "+." ||
          /[eE][+-]?$/.test(trimmed);
        if (isPartial) {
          setEditing({ source: formattedProp, text: raw });
          return;
        }
        const parsed = Number(trimmed);
        if (Number.isFinite(parsed)) {
          const nextFormatted = formatEditableNumber(parsed);
          setEditing({ source: nextFormatted, text: raw });
          onCommitDisplayNumber(parsed);
        } else {
          setEditing({ source: formattedProp, text: raw });
        }
      }}
    />
  );
}

/**
 * Controlled comma-separated list input for `explicit_list` axes that stays
 * synchronized with `display_unit`, `si_unit`, and external `Revert`.
 */
function AxisExplicitListInput({
  ariaLabel,
  valuesSi,
  siUnit,
  wireDisplayUnit,
  onCommitValuesSi,
}: {
  ariaLabel: string;
  valuesSi: readonly number[];
  siUnit: string;
  wireDisplayUnit: string;
  onCommitValuesSi: (nextValuesSi: number[]) => void;
}) {
  const formattedProp = useMemo(
    () =>
      valuesSi
        .map((v) =>
          formatEditableNumber(siToDisplayValue(v, siUnit, wireDisplayUnit)),
        )
        .join(", "),
    [siUnit, valuesSi, wireDisplayUnit],
  );
  const [editing, setEditing] = useState<{
    source: string;
    text: string;
  } | null>(null);

  const inputValue =
    editing && editing.source === formattedProp ? editing.text : formattedProp;

  const commitRaw = (raw: string) => {
    const tokens = raw
      .split(",")
      .map((part) => part.trim())
      .filter((part) => part.length > 0);
    if (tokens.length === 0) return;
    const parsed: number[] = [];
    for (const token of tokens) {
      const num = Number(token);
      if (!Number.isFinite(num)) return;
      parsed.push(displayToSiValue(num, siUnit, wireDisplayUnit));
    }
    onCommitValuesSi(parsed);
  };

  return (
    <Input
      aria-label={ariaLabel}
      type="text"
      value={inputValue}
      onBlur={(e) => {
        commitRaw(e.target.value);
        setEditing(null);
      }}
      onChange={(e) => {
        const raw = e.target.value;
        setEditing({ source: formattedProp, text: raw });
      }}
    />
  );
}

function maxAbsMagnitude(values: readonly number[], floor = 1e-6): number {
  let maxAbs = floor;
  for (let i = 0; i < values.length; i += 1) {
    const abs = Math.abs(values[i]!);
    if (Number.isFinite(abs) && abs > maxAbs) {
      maxAbs = abs;
    }
  }
  return maxAbs;
}

function pickUniqueAxisName(
  existingAxes: readonly StudyPipelineSweepAxisSnapshot[],
): string {
  const used = new Set(existingAxes.map((a) => a.name));
  let suffix = existingAxes.length + 1;
  while (used.has(`param_${suffix}`)) {
    suffix += 1;
  }
  return `param_${suffix}`;
}

function SweepAxesEditor({
  axes,
  onChange,
}: {
  axes: readonly StudyPipelineSweepAxisSnapshot[];
  onChange: (next: StudyPipelineSweepAxisSnapshot[]) => void;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const axisRowKeys = useEditableRowKeys(axes.map((a) => a.name));

  const updateAxis = (
    index: number,
    updater: (axis: StudyPipelineSweepAxisSnapshot) => StudyPipelineSweepAxisSnapshot,
  ) => {
    const next = axes.map((axis, idx) => (idx === index ? updater(axis) : axis));
    onChange(next);
  };

  const handleAddAxis = () => {
    const nextName = pickUniqueAxisName(axes);
    const generator: StudyPipelineSweepAxisGenerator = {
      kind: "linspace",
      start_si: 0,
      stop_si: 100e-3 / MU0_T_PER_APM,
      count: 5,
    };
    const newAxis: StudyPipelineSweepAxisSnapshot = {
      name: nextName,
      target_path: "interactions.zeeman.field_a_per_m[1]",
      generator,
      si_unit: "A/m",
      display_unit: "mT",
      values_si: expandSweepAxisGeneratorValuesSi(generator).values,
    };
    runScopedViewTransition(listRef.current, () => {
      axisRowKeys.append(newAxis.name);
      onChange([...axes, newAxis]);
    });
  };

  const handleRemoveAxis = (index: number) => {
    runScopedViewTransition(listRef.current, () => {
      axisRowKeys.remove(index);
      onChange(axes.filter((_, idx) => idx !== index));
    });
  };

  return (
    <div ref={listRef} className="fm-sweep-axes-editor">
      {axes.map((axis, index) => {
        const wireUnit =
          normalizeWireDisplayUnit(axis.display_unit ?? axis.si_unit) || axis.si_unit;
        const unitUiLabel = formatDisplayUnitUiLabel(wireUnit);
        const unitChoices = displayUnitsForSiUnit(axis.si_unit);
        const cannotRemove = axes.length <= 1;

        const updateGenerator = (nextGenerator: StudyPipelineSweepAxisGenerator) => {
          const expanded = expandSweepAxisGeneratorValuesSi(nextGenerator);
          updateAxis(index, (curr) => ({
            ...curr,
            generator: nextGenerator,
            values_si: expanded.error ? curr.values_si : expanded.values,
          }));
        };

        return (
          <div key={axisRowKeys.keys[index]} className="fm-sweep-axis-card">
            <div className="fm-sweep-axis-card__header">
              <strong className="fm-sweep-axis-card__title">
                Axis {index + 1}: {axis.name || "unnamed"}
              </strong>
              <Button
                aria-label={
                  cannotRemove
                    ? "Cannot remove the only sweep axis"
                    : `Remove axis ${axis.name || index + 1}`
                }
                disabled={cannotRemove}
                size="sm"
                title={
                  cannotRemove
                    ? "At least one sweep axis is required"
                    : `Remove axis ${axis.name || index + 1}`
                }
                type="button"
                variant="ghost"
                onClick={() => handleRemoveAxis(index)}
              >
                <Trash2 aria-hidden="true" size={12} />
              </Button>
            </div>

            <div className="fm-sweep-axis-card__grid">
              <label className="fm-sweep-axis-field">
                <span>Axis ID</span>
                <Input
                  aria-label={`Axis ${index + 1} ID`}
                  value={axis.name}
                  onChange={(e) => {
                    const nextName = e.target.value;
                    axisRowKeys.rename(index, nextName);
                    updateAxis(index, (curr) => ({ ...curr, name: nextName }));
                  }}
                />
              </label>

              <label className="fm-sweep-axis-field">
                <span>Target path</span>
                <Input
                  aria-label={`Axis ${index + 1} target path`}
                  value={axis.target_path}
                  onChange={(e) =>
                    updateAxis(index, (curr) => ({
                      ...curr,
                      target_path: e.target.value,
                    }))
                  }
                />
              </label>

              <div className="fm-sweep-axis-field">
                <span>SI unit</span>
                <Select
                  value={axis.si_unit}
                  onValueChange={(nextSi) => {
                    const nextDisplay = displayUnitsForSiUnit(nextSi)[0] ?? nextSi;
                    updateAxis(index, (curr) => ({
                      ...curr,
                      si_unit: nextSi,
                      display_unit: nextDisplay,
                    }));
                  }}
                >
                  <SelectTrigger aria-label={`Axis ${index + 1} SI unit`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {CANONICAL_SWEEP_SI_UNITS.map((unit) => (
                      <SelectItem key={unit} value={unit}>
                        {unit}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="fm-sweep-axis-field">
                <span>Display unit</span>
                <Select
                  value={unitChoices.includes(wireUnit) ? wireUnit : unitChoices[0] ?? axis.si_unit}
                  onValueChange={(nextWireUnit) =>
                    updateAxis(index, (curr) => ({
                      ...curr,
                      display_unit: normalizeWireDisplayUnit(nextWireUnit),
                    }))
                  }
                >
                  <SelectTrigger aria-label={`Axis ${index + 1} display unit`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {unitChoices.map((u) => (
                      <SelectItem key={u} value={u}>
                        {formatDisplayUnitUiLabel(u)}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="fm-sweep-axis-field">
                <span>Generator</span>
                <Select
                  value={axis.generator.kind}
                  onValueChange={(value) => {
                    const nextKind = value as StudyPipelineSweepAxisGenerator["kind"];
                    if (nextKind === "linspace") {
                      updateGenerator({
                        kind: "linspace",
                        start_si: axis.values_si[0] ?? 0,
                        stop_si: axis.values_si[axis.values_si.length - 1] ?? 1,
                        count: Math.max(2, axis.values_si.length || 5),
                      });
                    } else if (nextKind === "logspace") {
                      updateGenerator({
                        kind: "logspace",
                        start_si: Math.max(1e-6, Math.abs(axis.values_si[0] ?? 1)),
                        stop_si: Math.max(
                          1e-5,
                          Math.abs(axis.values_si[axis.values_si.length - 1] ?? 10),
                        ),
                        count: Math.max(2, axis.values_si.length || 5),
                      });
                    } else if (nextKind === "symmetric_loop") {
                      const maxAbs = maxAbsMagnitude(axis.values_si, 1e-6);
                      updateGenerator({
                        kind: "symmetric_loop",
                        peak_si: maxAbs,
                        points_per_branch: 11,
                      });
                    } else {
                      updateGenerator({
                        kind: "explicit_list",
                        values_si:
                          axis.values_si.length > 0 ? [...axis.values_si] : [0, 1],
                      });
                    }
                  }}
                >
                  <SelectTrigger aria-label={`Axis ${index + 1} generator`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="linspace">Linspace</SelectItem>
                    <SelectItem value="logspace">Logspace</SelectItem>
                    <SelectItem value="explicit_list">Explicit list</SelectItem>
                    <SelectItem value="symmetric_loop">Symmetric loop</SelectItem>
                  </SelectContent>
                </Select>
              </div>

              {axis.generator.kind === "linspace" ||
              axis.generator.kind === "logspace" ? (
                <>
                  <label className="fm-sweep-axis-field">
                    <span>Start ({unitUiLabel})</span>
                    <AxisNumericTextInput
                      ariaLabel={`Axis ${index + 1} start`}
                      displayValue={siToDisplayValue(
                        axis.generator.start_si,
                        axis.si_unit,
                        wireUnit,
                      )}
                      onCommitDisplayNumber={(parsed) => {
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          start_si: displayToSiValue(parsed, axis.si_unit, wireUnit),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Stop ({unitUiLabel})</span>
                    <AxisNumericTextInput
                      ariaLabel={`Axis ${index + 1} stop`}
                      displayValue={siToDisplayValue(
                        axis.generator.stop_si,
                        axis.si_unit,
                        wireUnit,
                      )}
                      onCommitDisplayNumber={(parsed) => {
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          stop_si: displayToSiValue(parsed, axis.si_unit, wireUnit),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Count</span>
                    <Input
                      aria-label={`Axis ${index + 1} count`}
                      min={1}
                      type="number"
                      value={axis.generator.count}
                      onChange={(e) => {
                        const parsed = Number.parseInt(e.target.value, 10);
                        if (!Number.isFinite(parsed)) return;
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          count: parsed,
                        });
                      }}
                    />
                  </label>
                </>
              ) : null}

              {axis.generator.kind === "symmetric_loop" ? (
                <>
                  <label className="fm-sweep-axis-field">
                    <span>Peak ({unitUiLabel})</span>
                    <AxisNumericTextInput
                      ariaLabel={`Axis ${index + 1} peak`}
                      displayValue={siToDisplayValue(
                        axis.generator.peak_si,
                        axis.si_unit,
                        wireUnit,
                      )}
                      onCommitDisplayNumber={(parsed) => {
                        if (axis.generator.kind !== "symmetric_loop") return;
                        updateGenerator({
                          ...axis.generator,
                          peak_si: displayToSiValue(parsed, axis.si_unit, wireUnit),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Points / branch</span>
                    <Input
                      aria-label={`Axis ${index + 1} points per branch`}
                      min={2}
                      type="number"
                      value={axis.generator.points_per_branch}
                      onChange={(e) => {
                        const parsed = Number.parseInt(e.target.value, 10);
                        if (!Number.isFinite(parsed)) return;
                        if (axis.generator.kind !== "symmetric_loop") return;
                        updateGenerator({
                          ...axis.generator,
                          points_per_branch: parsed,
                        });
                      }}
                    />
                  </label>
                </>
              ) : null}

              {axis.generator.kind === "explicit_list" ? (
                <label className="fm-sweep-axis-field fm-sweep-axis-field--full">
                  <span>Values ({unitUiLabel}, comma-separated)</span>
                  <AxisExplicitListInput
                    ariaLabel={`Axis ${index + 1} explicit values`}
                    siUnit={axis.si_unit}
                    valuesSi={axis.generator.values_si}
                    wireDisplayUnit={wireUnit}
                    onCommitValuesSi={(valuesSi) => {
                      updateGenerator({
                        kind: "explicit_list",
                        values_si: valuesSi,
                      });
                    }}
                  />
                </label>
              ) : null}
            </div>
          </div>
        );
      })}

      <Button
        size="sm"
        type="button"
        variant="secondary"
        onClick={handleAddAxis}
      >
        <Plus aria-hidden="true" data-icon="inline-start" size={12} />
        Add sweep axis
      </Button>
    </div>
  );
}

/**
 * Memoizes `statePolicy` and `fieldRetention` by primitive fields so editing
 * unrelated loop fields (e.g. `label` or `maxWorkers`) does not force
 * `SweepCasePreviewTable` to recompute `expandSweepCases`.
 */
function SweepCaseTableSectionHost({
  axes,
  combinator,
  statePolicyKind,
  seedKind,
  seedArtifactId,
  seedContentSha256,
  sequentialPrefixStageId,
  retentionPolicy,
  retentionTopK,
  retentionStride,
  storeEquilibriumM,
  sweepLabel,
  onPreviewCaseIn3D,
}: {
  axes: readonly StudyPipelineSweepAxisSnapshot[];
  combinator: StudyPipelineSweepCombinator;
  statePolicyKind: SweepLoopStageDraft["statePolicyKind"];
  seedKind: SweepLoopStageDraft["seedKind"];
  seedArtifactId: string;
  seedContentSha256: string;
  sequentialPrefixStageId: string;
  retentionPolicy: StudyPipelineModalFieldRetentionKind;
  retentionTopK: number;
  retentionStride: number;
  storeEquilibriumM: boolean;
  sweepLabel: string;
  onPreviewCaseIn3D: (row: SweepExpandedCaseRow) => void;
}) {
  const statePolicy = useMemo<StudyPipelineSweepStatePolicy>(() => {
    if (statePolicyKind === "independent") {
      return {
        kind: "independent",
        seed:
          seedKind === "pinned_artifact"
            ? {
                kind: "pinned_artifact",
                artifact_id: seedArtifactId,
                content_sha256: seedContentSha256,
              }
            : { kind: "authored_initial_state" },
      };
    }
    if (statePolicyKind === "continuation") {
      return { kind: "continuation", carry_ports: [] };
    }
    return {
      kind: "pipelined_continuation",
      carry_ports: [],
      sequential_prefix_until_stage_id: sequentialPrefixStageId,
    };
  }, [
    seedArtifactId,
    seedContentSha256,
    seedKind,
    sequentialPrefixStageId,
    statePolicyKind,
  ]);

  const fieldRetention = useMemo<StudyPipelineModalFieldRetentionPolicy>(
    () => ({
      policy: retentionPolicy,
      top_k: retentionPolicy === "top_modes" ? retentionTopK : null,
      stride: retentionPolicy === "stride" ? retentionStride : null,
      store_equilibrium_m: storeEquilibriumM,
    }),
    [retentionPolicy, retentionStride, retentionTopK, storeEquilibriumM],
  );

  return (
    <SweepCasePreviewTable
      axes={axes}
      combinator={combinator}
      fieldRetention={fieldRetention}
      statePolicy={statePolicy}
      sweepLabel={sweepLabel}
      onPreviewCaseIn3D={onPreviewCaseIn3D}
    />
  );
}

export function SweepLoopStageInspectorPanel({
  selection,
  testSnapshot,
  onCommitSweep,
  onRunPilotCase,
  onPreviewCaseIn3D,
}: InspectorPanelProps & {
  testSnapshot?: SweepLoopStageTestSnapshot;
  onCommitSweep?: (
    patch: StudyPipelineSweepPatchInput,
  ) => Promise<boolean> | boolean;
  onRunPilotCase?: (req: SweepPilotRunRequest) => void | Promise<void>;
  onPreviewCaseIn3D?: (caseRow: SweepExpandedCaseRow) => void;
}) {
  const kernel = useContext(KernelContext);
  if (kernel && !testSnapshot) {
    return (
      <ConnectedSweepLoopStageInspectorPanel
        selection={selection}
        onPreviewCaseIn3D={onPreviewCaseIn3D}
        onRunPilotCase={onRunPilotCase}
      />
    );
  }
  return (
    <SweepLoopStageInspectorPanelView
      selection={selection}
      testSnapshot={testSnapshot}
      onCommitSweep={onCommitSweep}
      onPreviewCaseIn3D={onPreviewCaseIn3D}
      onRunPilotCase={onRunPilotCase}
    />
  );
}

function ConnectedSweepLoopStageInspectorPanel({
  selection,
  onRunPilotCase,
  onPreviewCaseIn3D,
}: InspectorPanelProps & {
  onRunPilotCase?: (req: SweepPilotRunRequest) => void | Promise<void>;
  onPreviewCaseIn3D?: (caseRow: SweepExpandedCaseRow) => void;
}) {
  const { commitSweepLoopNode, lastAuthoringError, sceneData } =
    useKernelStudyAuthoring(selection);

  const sweepId =
    selection.ref?.type === "study-stage" && selection.ref.stageId
      ? selection.ref.stageId
      : "sweep_1";

  const hydratedBaseline = useMemo<SweepLoopStageDraft>(() => {
    const source = readStudyStageSource(sceneData?.study);
    const node = findSweepNodeInTree(source.treeNodes, sweepId);
    if (node) return draftFromPipelineSweepNode(node);
    return createFallbackSweepDraft(sweepId);
  }, [sceneData?.study, sweepId]);

  return (
    <SweepLoopStageInspectorPanelView
      hydratedBaseline={hydratedBaseline}
      lastAuthoringError={lastAuthoringError}
      selection={selection}
      onCommitSweep={(patch) => commitSweepLoopNode(patch)}
      onPreviewCaseIn3D={onPreviewCaseIn3D}
      onRunPilotCase={onRunPilotCase}
    />
  );
}

function SweepLoopStageInspectorPanelView({
  hydratedBaseline,
  lastAuthoringError = null,
  onCommitSweep,
  onPreviewCaseIn3D,
  onRunPilotCase,
  selection,
  testSnapshot,
}: InspectorPanelProps & {
  hydratedBaseline?: SweepLoopStageDraft;
  lastAuthoringError?: string | null;
  onCommitSweep?: (
    patch: StudyPipelineSweepPatchInput,
  ) => Promise<boolean> | boolean;
  onPreviewCaseIn3D?: (caseRow: SweepExpandedCaseRow) => void;
  onRunPilotCase?: (req: SweepPilotRunRequest) => void | Promise<void>;
  testSnapshot?: SweepLoopStageTestSnapshot;
}) {
  // Non-persisted runtime execution controls live outside the staged scene draft
  // so editing them never dirties CommitBar or vanishes after Apply.
  const [pilotPartition, setPilotPartition] = useState("proxima");
  const [pilotFirst, setPilotFirst] = useState(true);

  const sweepId =
    testSnapshot?.id ??
    hydratedBaseline?.sweepId ??
    (selection.ref?.type === "study-stage" && selection.ref.stageId
      ? selection.ref.stageId
      : "sweep_1");

  const baseline = useMemo<SweepLoopStageDraft>(() => {
    if (testSnapshot) return draftFromSweepSnapshot(testSnapshot);
    if (hydratedBaseline) return hydratedBaseline;
    return createFallbackSweepDraft(sweepId);
  }, [hydratedBaseline, sweepId, testSnapshot]);

  const titleLabel =
    baseline.label.trim() ||
    formatSweepLoopDefaultLabel(
      baseline.axes,
      computeSweepAxisCaseCount(baseline.axes, baseline.combinator).count,
    );

  const spec = useMemo<InspectorSpec<SweepLoopStageDraft>>(
    () => ({
      id: "study.stage.sweep_loop",
      header: {
        breadcrumbs: stageBreadcrumbs(titleLabel),
        canFitView: true,
        primaryHeaderAction: {
          label: "Run Pilot Case (#0)",
          icon: Play,
          onRun: async (ctx) => {
            const payload: SweepPilotRunRequest = {
              sweepId: ctx.draft.sweepId,
              caseIndex: 0,
              label: ctx.draft.label || ctx.draft.sweepId,
              partition: pilotPartition,
              pilotFirst,
            };
            if (onRunPilotCase) {
              await onRunPilotCase(payload);
            } else {
              ctx.notify(
                "Pilot case (#0) queued",
                `Sizing pilot run for ${payload.label} (${payload.sweepId})`,
              );
            }
          },
        },
        extraMenuActions: [
          {
            id: "preview-case-0",
            label: "Preview Case in 3D",
            icon: Eye,
            onSelect: (ctx) => {
              const firstCase =
                computeSweepAxisCaseCount(ctx.draft.axes, ctx.draft.combinator)
                  .count > 0
                  ? {
                      caseIndex: 0,
                      caseId: "case_0000",
                      tupleIndices:
                        ctx.draft.combinator === "zip"
                          ? [0]
                          : ctx.draft.axes.map(() => 0),
                      axisValuesSi: Object.fromEntries(
                        ctx.draft.axes.map((a) => [a.name, a.values_si[0] ?? 0]),
                      ),
                      stateLabel: "Initial",
                      retain3DField: ctx.draft.retentionPolicy !== "spectrum_only",
                      retentionLabel: formatFieldRetentionLabel(
                        fieldRetentionFromDraft(ctx.draft),
                      ),
                    }
                  : null;
              if (firstCase && onPreviewCaseIn3D) {
                onPreviewCaseIn3D(firstCase);
              } else {
                ctx.notify(
                  "3D case preview requested",
                  firstCase
                    ? `Previewing ${firstCase.caseId} for ${ctx.draft.sweepId}`
                    : "No valid cases available for 3D preview.",
                );
              }
            },
          },
          {
            id: "export-python-sweep",
            label: "Export Python snippet",
            icon: FileCode2,
            onSelect: (ctx) => {
              ctx.openCodePreview(
                "Parametric Sweep Loop (Python DSL)",
                "python",
                buildSweepPythonSnippet(ctx.draft),
              );
            },
          },
        ],
      },
      identity: {
        domain: "study",
        icon: Layers,
        title: (d) =>
          d.label.trim() ||
          formatSweepLoopDefaultLabel(
            d.axes,
            computeSweepAxisCaseCount(d.axes, d.combinator).count,
          ),
        renameFieldKey: "label",
        kindLabel: "Parametric sweep loop",
        entityId: sweepId,
        statePill: (d) => {
          const errors = collectSweepValidationErrors(d);
          const countCheck = computeSweepAxisCaseCount(d.axes, d.combinator);
          const policy = statePolicyFromDraft(d);
          if (errors.length > 0 || countCheck.error) {
            return { tone: "err", label: "Invalid sweep" };
          }
          const badge = formatSweepPolicyBadge(policy, countCheck.count, d.enabled);
          if (!d.enabled) {
            return { tone: "stale", label: badge };
          }
          const coercive = detectCoerciveOrReversingFieldScan(d.axes);
          if (coercive.isCoerciveScan && d.statePolicyKind === "independent") {
            return { tone: "warn", label: badge };
          }
          return { tone: "ok", label: badge };
        },
      },
      facts: (d): readonly InspectorFact[] => {
        const count = computeSweepAxisCaseCount(d.axes, d.combinator).count;
        const policy = statePolicyFromDraft(d);
        const scope = inferSweepInvalidationScope(
          d.axes,
          d.invalidationScopeOverride,
        );
        const retention = fieldRetentionFromDraft(d);
        return [
          {
            id: "cases",
            label: "Cases",
            value: `${count} pts`,
          },
          {
            id: "policy",
            label: "Policy",
            value: formatStatePolicyLabel(policy),
          },
          {
            id: "invalidation",
            label: "Invalidation",
            value: formatInvalidationScopeLabel(scope),
            tone:
              scope === "unknown"
                ? "err"
                : scope === "geometry_and_mesh"
                  ? "warn"
                  : undefined,
          },
          {
            id: "retention",
            label: "Retention",
            value: formatFieldRetentionLabel(retention),
          },
        ];
      },
      modeTabs: [
        { id: "axes", label: "Axes & Range" },
        { id: "state", label: "State & Retention" },
        { id: "cases", label: "Case Table" },
        { id: "pcss", label: "PCSS Sizing" },
      ],
      notices: (d) => buildSweepLoopNotices(d, lastAuthoringError),
      sections: [
        {
          id: "loop-combinator",
          title: "Loop Identity & Combinator",
          icon: SlidersHorizontal,
          modeTabId: "axes",
          defaultOpen: true,
          summary: (d) =>
            `${d.combinator === "zip" ? "Zip" : "Product"} · ${computeSweepAxisCaseCount(d.axes, d.combinator).count} pts`,
          rows: [
            {
              key: "label",
              label: "Loop label",
              type: "text",
              placeholder: "Bias Field B_x [10 -> 300 mT]",
            },
            {
              key: "enabled",
              label: "Include loop in study",
              type: "switch",
            },
            {
              key: "combinator",
              label: "Axis combinator",
              type: "segmented",
              structural: true,
              options: [
                { value: "product", label: "Product (Cartesian)" },
                { value: "zip", label: "Zip (paired)" },
              ],
            },
          ],
        },
        {
          id: "sweep-axes",
          title: "Sweep Axes & Generators",
          icon: Layers,
          modeTabId: "axes",
          defaultOpen: true,
          summary: (d) => d.axes.map((a) => a.name).join(" × ") || "No axes",
          rows: [
            {
              type: "custom",
              wide: true,
              render: ({ draft, patchDraft }) => (
                <SweepAxesEditor
                  axes={draft.axes}
                  onChange={(axes) =>
                    patchDraft({
                      axes,
                      invalidationScopeOverride: null,
                    })
                  }
                />
              ),
            },
          ],
        },
        {
          id: "state-policy",
          title: "Causal State Policy",
          icon: GitBranch,
          modeTabId: "state",
          defaultOpen: true,
          summary: (d) => formatStatePolicyLabel(statePolicyFromDraft(d)),
          rows: [
            {
              key: "statePolicyKind",
              label: "Inter-case state policy",
              type: "segmented",
              structural: true,
              options: [
                { value: "independent", label: "Independent" },
                { value: "continuation", label: "Continuation" },
                { value: "pipelined_continuation", label: "Pipelined" },
              ],
            },
            {
              key: "seedKind",
              label: "Initial state seed",
              type: "select",
              structural: true,
              showWhen: (d) => d.statePolicyKind === "independent",
              options: [
                { value: "authored_initial_state", label: "Authored initial state" },
                { value: "pinned_artifact", label: "Pinned checkpoint artifact" },
              ],
            },
            {
              key: "seedArtifactId",
              label: "Pinned artifact ID",
              type: "text",
              mono: true,
              showWhen: (d) =>
                d.statePolicyKind === "independent" &&
                d.seedKind === "pinned_artifact",
              validate: (val, d) =>
                d.statePolicyKind === "independent" &&
                d.seedKind === "pinned_artifact" &&
                !val.trim()
                  ? "Artifact ID is required for pinned_artifact seeding."
                  : null,
            },
            {
              key: "seedContentSha256",
              label: "Pinned artifact SHA-256",
              type: "text",
              mono: true,
              placeholder: "64-character hex SHA-256 digest",
              showWhen: (d) =>
                d.statePolicyKind === "independent" &&
                d.seedKind === "pinned_artifact",
              validate: (val, d) =>
                d.statePolicyKind === "independent" &&
                d.seedKind === "pinned_artifact" &&
                !SWEEP_SHA256_HEX_RE.test(val.trim())
                  ? "content_sha256 must be a 64-character hex SHA-256 digest."
                  : null,
            },
            {
              key: "sequentialPrefixStageId",
              label: "Sequential prefix until stage ID",
              type: "text",
              mono: true,
              showWhen: (d) => d.statePolicyKind === "pipelined_continuation",
              hint: "Stages up to this ID carry magnetization serially; downstream spectral stages fan out.",
              validate: (val, d) =>
                d.statePolicyKind === "pipelined_continuation" && !val.trim()
                  ? "Sequential prefix stage ID is required."
                  : null,
            },
          ],
        },
        {
          id: "field-retention",
          title: "3D Modal Field Retention",
          icon: Database,
          modeTabId: "state",
          defaultOpen: true,
          summary: (d) => formatFieldRetentionLabel(fieldRetentionFromDraft(d)),
          rows: [
            {
              key: "retentionPolicy",
              label: "Eigenvector 3D retention",
              type: "segmented",
              structural: true,
              options: [
                { value: "all", label: "All 3D" },
                { value: "top_modes", label: "Top K" },
                { value: "stride", label: "Stride K" },
                { value: "spectrum_only", label: "Spectrum only" },
              ],
            },
            {
              key: "retentionTopK",
              label: "Retained top modes (K)",
              type: "number",
              integer: true,
              min: 1,
              max: 256,
              showWhen: (d) => d.retentionPolicy === "top_modes",
            },
            {
              key: "retentionStride",
              label: "Case stride (every K-th)",
              type: "number",
              integer: true,
              min: 1,
              max: 1000,
              showWhen: (d) => d.retentionPolicy === "stride",
            },
            {
              key: "storeEquilibriumM",
              label: "Store equilibrium m₀(r) per case",
              type: "switch",
            },
          ],
        },
        {
          id: "adaptive-refinement",
          title: "Adaptive Bisection Refinement",
          icon: SlidersHorizontal,
          modeTabId: "state",
          defaultOpen: false,
          summary: (d) =>
            d.adaptiveEnabled
              ? `Enabled · depth ${d.adaptiveMaxDepth}, +${d.adaptiveMaxAdditionalCases} max`
              : "Disabled",
          rows: [
            {
              key: "adaptiveEnabled",
              label: "Enable adaptive midpoint bisection",
              type: "switch",
              structural: true,
            },
            {
              key: "adaptiveMaxDepth",
              label: "Maximum bisection depth",
              type: "number",
              integer: true,
              min: 1,
              max: 8,
              showWhen: (d) => d.adaptiveEnabled,
            },
            {
              key: "adaptiveMaxAdditionalCases",
              label: "Max additional cases",
              type: "number",
              integer: true,
              min: 1,
              max: 512,
              showWhen: (d) => d.adaptiveEnabled,
            },
            {
              key: "adaptiveMinStepSi",
              label: "Minimum step width (SI)",
              type: "number",
              min: 0,
              showWhen: (d) => d.adaptiveEnabled,
              validate: (val, d) =>
                d.adaptiveEnabled && (!Number.isFinite(val) || val <= 0)
                  ? "Minimum step width (SI) must be strictly positive."
                  : null,
            },
            {
              key: "adaptiveOverlapTrigger",
              label: "Overlap trigger threshold",
              type: "number",
              min: 0.05,
              max: 0.99,
              step: 0.05,
              showWhen: (d) => d.adaptiveEnabled,
            },
            {
              key: "adaptiveEquilibriumJumpTrigger",
              label: "Equilibrium jump trigger (Δm)",
              type: "number",
              min: 0.01,
              max: 1.99,
              step: 0.01,
              showWhen: (d) => d.adaptiveEnabled,
            },
            {
              key: "adaptiveHolonomyTrigger",
              label: "Refine around 2D holonomy defects",
              type: "switch",
              showWhen: (d) => d.adaptiveEnabled,
            },
          ],
        },
        {
          id: "case-table",
          title: "Case Schedule Preview",
          icon: Table2,
          modeTabId: "cases",
          defaultOpen: true,
          summary: (d) =>
            `${computeSweepAxisCaseCount(d.axes, d.combinator).count} cases`,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <SweepCaseTableSectionHost
                  axes={ctx.draft.axes}
                  combinator={ctx.draft.combinator}
                  retentionPolicy={ctx.draft.retentionPolicy}
                  retentionStride={ctx.draft.retentionStride}
                  retentionTopK={ctx.draft.retentionTopK}
                  seedArtifactId={ctx.draft.seedArtifactId}
                  seedContentSha256={ctx.draft.seedContentSha256}
                  seedKind={ctx.draft.seedKind}
                  sequentialPrefixStageId={ctx.draft.sequentialPrefixStageId}
                  statePolicyKind={ctx.draft.statePolicyKind}
                  storeEquilibriumM={ctx.draft.storeEquilibriumM}
                  sweepLabel={ctx.draft.label || ctx.draft.sweepId}
                  onPreviewCaseIn3D={(row) => {
                    if (onPreviewCaseIn3D) {
                      onPreviewCaseIn3D(row);
                    } else {
                      ctx.notify(
                        "3D case preview requested",
                        `Case #${row.caseIndex} (${row.caseId})`,
                      );
                    }
                  }}
                />
              ),
            },
          ],
        },
        {
          id: "pcss-sizing",
          title: "Compute Routing & PCSS Sizing",
          icon: Cpu,
          modeTabId: "pcss",
          defaultOpen: true,
          summary: (d) =>
            `${d.routingTarget === "microlab_pool" ? "MicroLab Pool" : d.routingTarget === "local" ? "Local" : "Auto"} · ${d.maxWorkers} workers`,
          rows: [
            {
              key: "routingTarget",
              label: "Execution target",
              type: "segmented",
              structural: true,
              options: [
                { value: "auto", label: "Auto" },
                { value: "local", label: "Local" },
                { value: "microlab_pool", label: "MicroLab Pool" },
              ],
            },
            {
              key: "maxWorkers",
              label: "Requested max workers",
              type: "number",
              integer: true,
              min: 1,
              max: MAX_SWEEP_WORKERS,
            },
            {
              type: "readonly",
              label: "Effective parallelism",
              format: (d) => {
                const count = computeSweepAxisCaseCount(d.axes, d.combinator).count;
                const estimate = computeEffectiveSweepParallelism(
                  statePolicyFromDraft(d),
                  count,
                  d.maxWorkers,
                  d.hasStatelessDownstreamStage,
                );
                return estimate.summary;
              },
            },
            {
              type: "readonly",
              label: "Estimated 3D Zarr volume",
              mono: true,
              format: (d) => {
                const totalCases = computeSweepAxisCaseCount(
                  d.axes,
                  d.combinator,
                ).count;
                const outerAxisLen =
                  d.combinator === "zip"
                    ? totalCases
                    : d.axes.length > 0
                      ? resolveAxisSampleCount(d.axes[0]!)
                      : 0;
                return estimate3DStorageLabel(
                  totalCases,
                  outerAxisLen,
                  fieldRetentionFromDraft(d),
                );
              },
            },
            {
              type: "custom",
              label: "Pilot submission options (session-local)",
              wide: true,
              render: ({ draft }) => (
                <div className="fm-sweep-runtime-sizing">
                  {draft.routingTarget !== "local" ? (
                    <label className="fm-sweep-axis-field">
                      <span>Slurm partition</span>
                      <Input
                        aria-label="Slurm partition"
                        placeholder="proxima"
                        value={pilotPartition}
                        onChange={(e) => setPilotPartition(e.target.value)}
                      />
                    </label>
                  ) : null}
                  <div className="fm-sweep-runtime-sizing__row">
                    <span>Run Pilot Case (#0) for auto-sizing first</span>
                    <Switch
                      aria-label="Run Pilot Case (#0) for auto-sizing first"
                      checked={pilotFirst}
                      onCheckedChange={setPilotFirst}
                    />
                  </div>
                  <p className="fm-sweep-runtime-sizing__hint">
                    Session-local submission parameters used when launching Pilot Case (#0);
                    not persisted in study_pipeline.v3.
                  </p>
                </div>
              ),
            },
          ],
          footer: (ctx) => (
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={() => {
                const payload: SweepPilotRunRequest = {
                  sweepId: ctx.draft.sweepId,
                  caseIndex: 0,
                  label: ctx.draft.label || ctx.draft.sweepId,
                  partition: pilotPartition,
                  pilotFirst,
                };
                if (onRunPilotCase) {
                  void onRunPilotCase(payload);
                } else {
                  ctx.notify(
                    "Pilot case (#0) queued",
                    `Sizing pilot run for ${payload.label} (${payload.sweepId})`,
                  );
                }
              }}
            >
              <Play aria-hidden="true" data-icon="inline-start" size={12} />
              Run Pilot Case (#0)
            </Button>
          ),
        },
      ],
      details: (d) => {
        const count = computeSweepAxisCaseCount(d.axes, d.combinator).count;
        const scope = inferSweepInvalidationScope(
          d.axes,
          d.invalidationScopeOverride,
        );
        const eff = computeEffectiveSweepParallelism(
          statePolicyFromDraft(d),
          count,
          d.maxWorkers,
          d.hasStatelessDownstreamStage,
        );
        return [
          { label: "Sweep ID", value: d.sweepId, mono: true },
          { label: "Invalidation scope", value: scope, mono: true },
          {
            label: "Child stages",
            value:
              d.childStageIds.length > 0 ? d.childStageIds.join(", ") : "None",
            mono: true,
          },
          {
            label: "Effective workers",
            value: String(eff.effectiveWorkers),
            mono: true,
          },
        ];
      },
      toPythonModuleSnippet: (d) => buildSweepPythonSnippet(d),
      commitBar: {
        mode: "staged",
        lockReason: (draft) => collectSweepValidationErrors(draft)[0] ?? null,
        confirmApply: (draft, base) => {
          const prevScope = inferSweepInvalidationScope(
            base.axes,
            base.invalidationScopeOverride,
          );
          const nextScope = inferSweepInvalidationScope(
            draft.axes,
            draft.invalidationScopeOverride,
          );
          if (
            prevScope !== "geometry_and_mesh" &&
            nextScope === "geometry_and_mesh"
          ) {
            return {
              title: "Rebuild mesh per sweep case?",
              description:
                "The edited axis targets geometry or mesh sizing, changing invalidation_scope to geometry_and_mesh so mesh generation runs inside the loop per case.",
              confirmLabel: "Apply sweep changes",
            };
          }
          return null;
        },
        onApply: async (draft) => {
          if (collectSweepValidationErrors(draft).length > 0) {
            return false;
          }
          if (onCommitSweep) {
            return onCommitSweep(draftToSweepPatchInput(draft));
          }
          return true;
        },
      },
    }),
    [
      lastAuthoringError,
      onCommitSweep,
      onPreviewCaseIn3D,
      onRunPilotCase,
      pilotFirst,
      pilotPartition,
      sweepId,
      titleLabel,
    ],
  );

  return (
    <StageSpecHost
      baseline={baseline}
      deriveFieldPatch={(key, value) => {
        if (
          key === "adaptiveEnabled" ||
          key === "adaptiveMaxDepth" ||
          key === "adaptiveMaxAdditionalCases" ||
          key === "adaptiveMinStepSi" ||
          key === "adaptiveOverlapTrigger" ||
          key === "adaptiveEquilibriumJumpTrigger" ||
          key === "adaptiveHolonomyTrigger"
        ) {
          return { hasAdaptiveBisection: true };
        }
        if (key === "routingTarget") {
          const nextTarget = value as SweepLoopStageDraft["routingTarget"];
          return {
            hasComputeRouting: true,
            routingDefaultRaw: defaultWireRoutingForTarget(nextTarget),
          };
        }
        if (key === "maxWorkers") {
          return { hasComputeRouting: true };
        }
        return null;
      }}
      selection={selection}
      spec={spec}
    />
  );
}
