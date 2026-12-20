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
import { useContext, useMemo, useRef } from "react";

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
  formatFieldRetentionLabel,
  formatInvalidationScopeLabel,
  formatStatePolicyLabel,
  formatSweepLoopDefaultLabel,
  formatSweepPolicyBadge,
  inferSweepInvalidationScope,
  MAX_SWEEP_WORKERS,
  MU0_T_PER_APM,
  siToDisplayValue,
  type SweepExpandedCaseRow,
} from "@/shared/domain/study/sweepLoopModel";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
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
  hasStatelessDownstreamStage?: boolean;
}

export interface SweepPilotRunRequest {
  sweepId: string;
  caseIndex: 0;
  label: string;
}

interface SweepLoopStageDraft {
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
  adaptiveEnabled: boolean;
  adaptiveMaxDepth: number;
  adaptiveMaxAdditionalCases: number;
  adaptiveMinStepSi: number;
  adaptiveOverlapTrigger: number;
  adaptiveEquilibriumJumpTrigger: number;
  adaptiveHolonomyTrigger: boolean;
  routingTarget: "auto" | "local" | "microlab_pool";
  maxWorkers: number;
  partition: string;
  pilotFirst: boolean;
  invalidationScopeOverride: StudyPipelineSweepInvalidationScope | null;
  childStageIds: readonly string[];
  hasStatelessDownstreamStage: boolean;
  carryPorts: readonly StudyPipelineSweepCarryPort[];
  rollbackSupervisor: Record<string, unknown> | null;
}

function collectSweepChildStageMetadata(
  children: readonly StudyPipelineTreeNode[],
): { childStageIds: string[]; hasStatelessDownstreamStage: boolean } {
  const childStageIds: string[] = [];
  let hasStatelessDownstreamStage = false;
  const visit = (nodes: readonly StudyPipelineTreeNode[]) => {
    for (const node of nodes) {
      if (node.nodeKind === "stage") {
        if (node.entry.queueId) childStageIds.push(node.entry.queueId);
        const kind = (node.entry.stageKind ?? "").toLowerCase();
        if (kind === "eigenmodes" || kind === "frequency_response") {
          hasStatelessDownstreamStage = true;
        }
      } else if (node.nodeKind === "group") {
        visit(node.children);
      }
    }
  };
  visit(children);
  return { childStageIds, hasStatelessDownstreamStage };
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

function draftFromSnapshot(
  snapshot: SweepLoopStageTestSnapshot,
): SweepLoopStageDraft {
  const policy = snapshot.state_policy;
  const seed =
    policy.kind === "independent" ? policy.seed : undefined;
  const carryPorts =
    policy.kind === "continuation" || policy.kind === "pipelined_continuation"
      ? (policy.carry_ports ?? [])
      : [];
  const rollbackSupervisor =
    policy.kind === "continuation" || policy.kind === "pipelined_continuation"
      ? (policy.rollback_supervisor ?? null)
      : null;
  const sequentialPrefixStageId =
    policy.kind === "pipelined_continuation"
      ? policy.sequential_prefix_until_stage_id
      : (snapshot.childStageIds?.find((id) => id.includes("relax")) ??
          snapshot.childStageIds?.[0] ??
          "eq");
  const bisection = snapshot.adaptive_bisection;
  const routing = snapshot.compute_routing;

  return {
    sweepId: snapshot.id,
    label: snapshot.label,
    enabled: snapshot.enabled,
    axes: snapshot.axes.map((axis) => ({
      ...axis,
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
    adaptiveEnabled: bisection?.enabled ?? false,
    adaptiveMaxDepth: bisection?.max_depth ?? 3,
    adaptiveMaxAdditionalCases: bisection?.max_additional_cases ?? 16,
    adaptiveMinStepSi: bisection?.min_step_si ?? 1e-3 / MU0_T_PER_APM,
    adaptiveOverlapTrigger: bisection?.overlap_trigger_threshold ?? 0.75,
    adaptiveEquilibriumJumpTrigger: bisection?.equilibrium_jump_trigger ?? 0.15,
    adaptiveHolonomyTrigger: bisection?.holonomy_trigger ?? true,
    routingTarget: normalizeRoutingTarget(routing?.default),
    maxWorkers: routing?.max_workers ?? 8,
    partition: "proxima",
    pilotFirst: true,
    invalidationScopeOverride: snapshot.invalidation_scope ?? null,
    childStageIds: snapshot.childStageIds ?? [],
    hasStatelessDownstreamStage: snapshot.hasStatelessDownstreamStage ?? true,
    carryPorts,
    rollbackSupervisor,
  };
}

function draftFromPipelineSweepNode(
  node: StudyPipelineSweepNodeSnapshot,
): SweepLoopStageDraft {
  const meta = collectSweepChildStageMetadata(node.children);
  return draftFromSnapshot({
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
  return draftFromSnapshot({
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
      default: "microlab_pool",
      max_workers: 8,
    },
    childStageIds: ["set_field_1", "relax_1", "eigen_1"],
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
              artifact_id: draft.seedArtifactId,
              content_sha256: draft.seedContentSha256,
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
    sequential_prefix_until_stage_id: draft.sequentialPrefixStageId,
  };
}

function fieldRetentionFromDraft(
  draft: SweepLoopStageDraft,
): StudyPipelineModalFieldRetentionPolicy {
  return {
    policy: draft.retentionPolicy,
    top_k: draft.retentionPolicy === "top_modes" ? Math.max(1, Math.round(draft.retentionTopK)) : null,
    stride: draft.retentionPolicy === "stride" ? Math.max(1, Math.round(draft.retentionStride)) : null,
    store_equilibrium_m: draft.storeEquilibriumM,
  };
}

function draftToSweepPatchInput(
  draft: SweepLoopStageDraft,
): StudyPipelineSweepPatchInput {
  const axes = draft.axes.map((axis) => {
    const expanded = expandSweepAxisGeneratorValuesSi(axis.generator);
    return {
      ...axis,
      values_si: expanded.error ? [...axis.values_si] : expanded.values,
    };
  });
  const routingDefault =
    draft.routingTarget === "microlab_pool"
      ? "pcss_per_compute"
      : draft.routingTarget;
  return {
    id: draft.sweepId,
    label: draft.label.trim() || formatSweepLoopDefaultLabel(axes, computeSweepAxisCaseCount(axes, draft.combinator).count),
    enabled: draft.enabled,
    axes,
    combinator: draft.combinator,
    state_policy: statePolicyFromDraft(draft),
    field_retention: fieldRetentionFromDraft(draft),
    adaptive_bisection: {
      enabled: draft.adaptiveEnabled,
      max_depth: Math.max(1, Math.min(8, Math.round(draft.adaptiveMaxDepth))),
      max_additional_cases: Math.max(
        1,
        Math.min(512, Math.round(draft.adaptiveMaxAdditionalCases)),
      ),
      min_step_si: draft.adaptiveEnabled ? draft.adaptiveMinStepSi : null,
      overlap_trigger_threshold: draft.adaptiveOverlapTrigger,
      equilibrium_jump_trigger: draft.adaptiveEquilibriumJumpTrigger,
      holonomy_trigger: draft.adaptiveHolonomyTrigger,
    },
    compute_routing: {
      default: routingDefault,
      max_workers: Math.max(
        1,
        Math.min(MAX_SWEEP_WORKERS, Math.round(draft.maxWorkers)),
      ),
    },
  };
}

function estimate3DStorageLabel(
  totalCases: number,
  retention: StudyPipelineModalFieldRetentionPolicy,
): string {
  if (totalCases <= 0) return "0 MB";
  const modesPerRetainedCase =
    retention.policy === "spectrum_only"
      ? 0
      : retention.policy === "top_modes"
        ? Math.max(1, retention.top_k ?? 1)
        : 12;
  const retainedCaseCount =
    retention.policy === "stride"
      ? Math.ceil(totalCases / Math.max(1, retention.stride ?? 1))
      : retention.policy === "spectrum_only"
        ? 0
        : totalCases;
  // Nominal estimate: ~0.45 MB per complex 3D eigenmode slice + ~0.2 MB per equilibrium m slice
  const eqMb = retention.store_equilibrium_m ? totalCases * 0.2 : 0;
  const modalMb = retainedCaseCount * modesPerRetainedCase * 0.45;
  const totalMb = eqMb + modalMb;
  if (totalMb >= 1024) return `~${(totalMb / 1024).toFixed(2)} GB`;
  return `~${totalMb.toFixed(1)} MB`;
}

function buildSweepPythonSnippet(draft: SweepLoopStageDraft): string {
  const axesLines = draft.axes.map((axis) => {
    const g = axis.generator;
    const unit = axis.display_unit ?? axis.si_unit;
    if (g.kind === "linspace") {
      const s = siToDisplayValue(g.start_si, axis.si_unit, unit);
      const e = siToDisplayValue(g.stop_si, axis.si_unit, unit);
      return `        ${axis.name}=fm.linspace(${Number(s.toPrecision(6))}, ${Number(e.toPrecision(6))}, ${g.count}, unit="${unit}"),`;
    }
    if (g.kind === "logspace") {
      const s = siToDisplayValue(g.start_si, axis.si_unit, unit);
      const e = siToDisplayValue(g.stop_si, axis.si_unit, unit);
      return `        ${axis.name}=fm.logspace(${Number(s.toPrecision(6))}, ${Number(e.toPrecision(6))}, ${g.count}, unit="${unit}"),`;
    }
    if (g.kind === "symmetric_loop") {
      const peak = siToDisplayValue(g.peak_si, axis.si_unit, unit);
      return `        ${axis.name}=fm.symmetric_loop(${Number(peak.toPrecision(6))}, points_per_branch=${g.points_per_branch}, unit="${unit}"),`;
    }
    const vals = g.values_si
      .slice(0, 8)
      .map((v) => Number(siToDisplayValue(v, axis.si_unit, unit).toPrecision(6)))
      .join(", ");
    return `        ${axis.name}=fm.explicit([${vals}${g.values_si.length > 8 ? ", ..." : ""}], unit="${unit}"),`;
  });

  const retentionArg =
    draft.retentionPolicy === "top_modes"
      ? `{"policy": "top_modes", "top_k": ${Math.max(1, Math.round(draft.retentionTopK))}, "store_equilibrium_m": ${draft.storeEquilibriumM ? "True" : "False"}}`
      : draft.retentionPolicy === "stride"
        ? `{"policy": "stride", "stride": ${Math.max(1, Math.round(draft.retentionStride))}, "store_equilibrium_m": ${draft.storeEquilibriumM ? "True" : "False"}}`
        : `{"policy": "${draft.retentionPolicy}", "store_equilibrium_m": ${draft.storeEquilibriumM ? "True" : "False"}}`;

  return [
    "with study.sweep(",
    `    label=${JSON.stringify(draft.label || draft.sweepId)},`,
    `    axes=dict(`,
    ...axesLines,
    "    ),",
    `    combinator=${JSON.stringify(draft.combinator)},`,
    `    state_policy=${JSON.stringify(draft.statePolicyKind)},`,
    `    field_retention=${retentionArg},`,
    `    max_workers=${Math.max(1, Math.min(MAX_SWEEP_WORKERS, Math.round(draft.maxWorkers)))},`,
    ") as sw:",
    "    study.set_field(b_ext=(sw.axes[0], 0.0, 0.0))",
    "    study.relax(torque_tolerance=1e-4)",
    "    study.eigenmodes(count=12)",
  ].join("\n");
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

  const countResult = computeSweepAxisCaseCount(draft.axes, draft.combinator);
  if (countResult.error) {
    notices.push({
      id: "axes-validation-error",
      tone: "err",
      title: "Invalid sweep axis definition",
      text: countResult.error,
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
                  sequentialPrefixStageId:
                    ctx.draft.childStageIds.find((id) => id.includes("relax")) ??
                    ctx.draft.childStageIds[0] ??
                    "eq",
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
                        sequentialPrefixStageId:
                          ctx.draft.childStageIds.find((id) => id.includes("relax")) ??
                          ctx.draft.childStageIds[0] ??
                          "eq",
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
    const nextIndex = axes.length + 1;
    const newAxis: StudyPipelineSweepAxisSnapshot = {
      name: `param_${nextIndex}`,
      target_path: "interactions.zeeman.field_a_per_m[1]",
      generator: {
        kind: "linspace",
        start_si: 0,
        stop_si: 100e-3 / MU0_T_PER_APM,
        count: 5,
      },
      si_unit: "A/m",
      display_unit: "mT",
      values_si: expandSweepAxisGeneratorValuesSi({
        kind: "linspace",
        start_si: 0,
        stop_si: 100e-3 / MU0_T_PER_APM,
        count: 5,
      }).values,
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
        const unitLabel = (axis.display_unit ?? axis.si_unit).trim() || axis.si_unit;
        const unitChoices = displayUnitsForSiUnit(axis.si_unit);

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
                aria-label={`Remove axis ${axis.name || index + 1}`}
                disabled={axes.length <= 1}
                size="sm"
                type="button"
                variant="ghost"
                onClick={() => handleRemoveAxis(index)}
              >
                <Trash2 size={12} />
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

              <label className="fm-sweep-axis-field">
                <span>SI unit</span>
                <select
                  aria-label={`Axis ${index + 1} SI unit`}
                  className="fm-sweep-native-select"
                  value={axis.si_unit}
                  onChange={(e) => {
                    const nextSi = e.target.value;
                    const nextDisplay = displayUnitsForSiUnit(nextSi)[0] ?? nextSi;
                    updateAxis(index, (curr) => ({
                      ...curr,
                      si_unit: nextSi,
                      display_unit: nextDisplay,
                    }));
                  }}
                >
                  {CANONICAL_SWEEP_SI_UNITS.map((unit) => (
                    <option key={unit} value={unit}>
                      {unit}
                    </option>
                  ))}
                </select>
              </label>

              <label className="fm-sweep-axis-field">
                <span>Display unit</span>
                <select
                  aria-label={`Axis ${index + 1} display unit`}
                  className="fm-sweep-native-select"
                  value={unitLabel}
                  onChange={(e) =>
                    updateAxis(index, (curr) => ({
                      ...curr,
                      display_unit: e.target.value,
                    }))
                  }
                >
                  {unitChoices.map((u) => (
                    <option key={u} value={u}>
                      {u}
                    </option>
                  ))}
                </select>
              </label>

              <label className="fm-sweep-axis-field">
                <span>Generator</span>
                <select
                  aria-label={`Axis ${index + 1} generator`}
                  className="fm-sweep-native-select"
                  value={axis.generator.kind}
                  onChange={(e) => {
                    const nextKind = e.target.value as StudyPipelineSweepAxisGenerator["kind"];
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
                      const maxAbs = Math.max(
                        1e-6,
                        ...axis.values_si.map((v) => Math.abs(v)),
                      );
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
                  <option value="linspace">Linspace</option>
                  <option value="logspace">Logspace</option>
                  <option value="explicit_list">Explicit list</option>
                  <option value="symmetric_loop">Symmetric loop</option>
                </select>
              </label>

              {axis.generator.kind === "linspace" || axis.generator.kind === "logspace" ? (
                <>
                  <label className="fm-sweep-axis-field">
                    <span>Start ({unitLabel})</span>
                    <Input
                      aria-label={`Axis ${index + 1} start`}
                      type="number"
                      value={Number(
                        siToDisplayValue(
                          axis.generator.start_si,
                          axis.si_unit,
                          unitLabel,
                        ).toPrecision(6),
                      )}
                      onChange={(e) => {
                        const parsed = Number(e.target.value);
                        if (!Number.isFinite(parsed)) return;
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          start_si: displayToSiValue(parsed, axis.si_unit, unitLabel),
                        });
                      }}
                    />
                  </label>
                  <label className="fm-sweep-axis-field">
                    <span>Stop ({unitLabel})</span>
                    <Input
                      aria-label={`Axis ${index + 1} stop`}
                      type="number"
                      value={Number(
                        siToDisplayValue(
                          axis.generator.stop_si,
                          axis.si_unit,
                          unitLabel,
                        ).toPrecision(6),
                      )}
                      onChange={(e) => {
                        const parsed = Number(e.target.value);
                        if (!Number.isFinite(parsed)) return;
                        if (
                          axis.generator.kind !== "linspace" &&
                          axis.generator.kind !== "logspace"
                        ) {
                          return;
                        }
                        updateGenerator({
                          ...axis.generator,
                          stop_si: displayToSiValue(parsed, axis.si_unit, unitLabel),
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
                    <span>Peak ({unitLabel})</span>
                    <Input
                      aria-label={`Axis ${index + 1} peak`}
                      type="number"
                      value={Number(
                        siToDisplayValue(
                          axis.generator.peak_si,
                          axis.si_unit,
                          unitLabel,
                        ).toPrecision(6),
                      )}
                      onChange={(e) => {
                        const parsed = Number(e.target.value);
                        if (!Number.isFinite(parsed)) return;
                        if (axis.generator.kind !== "symmetric_loop") return;
                        updateGenerator({
                          ...axis.generator,
                          peak_si: displayToSiValue(parsed, axis.si_unit, unitLabel),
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
                  <span>Values ({unitLabel}, comma-separated)</span>
                  <Input
                    aria-label={`Axis ${index + 1} explicit values`}
                    defaultValue={axis.generator.values_si
                      .map((v) =>
                        Number(siToDisplayValue(v, axis.si_unit, unitLabel).toPrecision(6)),
                      )
                      .join(", ")}
                    onBlur={(e) => {
                      const parsed = e.target.value
                        .split(",")
                        .map((part) => Number(part.trim()))
                        .filter((v) => Number.isFinite(v))
                        .map((v) => displayToSiValue(v, axis.si_unit, unitLabel));
                      if (parsed.length > 0) {
                        updateGenerator({
                          kind: "explicit_list",
                          values_si: parsed,
                        });
                      }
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
        <Plus data-icon="inline-start" size={12} />
        Add sweep axis
      </Button>
    </div>
  );
}

export function SweepLoopStageInspectorPanel({
  selection,
  testSnapshot,
  onRunPilotCase,
  onPreviewCaseIn3D,
}: InspectorPanelProps & {
  testSnapshot?: SweepLoopStageTestSnapshot;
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
      onCommitSweep={(draft) => commitSweepLoopNode(draftToSweepPatchInput(draft))}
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
  onCommitSweep?: (draft: SweepLoopStageDraft) => Promise<boolean>;
  onPreviewCaseIn3D?: (caseRow: SweepExpandedCaseRow) => void;
  onRunPilotCase?: (req: SweepPilotRunRequest) => void | Promise<void>;
  testSnapshot?: SweepLoopStageTestSnapshot;
}) {
  const sweepId =
    testSnapshot?.id ??
    hydratedBaseline?.sweepId ??
    (selection.ref?.type === "study-stage" && selection.ref.stageId
      ? selection.ref.stageId
      : "sweep_1");

  const baseline = useMemo<SweepLoopStageDraft>(() => {
    if (testSnapshot) return draftFromSnapshot(testSnapshot);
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
                computeSweepAxisCaseCount(ctx.draft.axes, ctx.draft.combinator).count > 0
                  ? {
                      caseIndex: 0,
                      caseId: "case_0000",
                      tupleIndices: ctx.draft.axes.map(() => 0),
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
          const countCheck = computeSweepAxisCaseCount(d.axes, d.combinator);
          const policy = statePolicyFromDraft(d);
          if (countCheck.error) {
            return { tone: "err", label: "Invalid axes" };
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
        const scope = inferSweepInvalidationScope(d.axes, d.invalidationScopeOverride);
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
            tone: scope === "geometry_and_mesh" ? "warn" : undefined,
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
                <SweepCasePreviewTable
                  axes={ctx.draft.axes}
                  combinator={ctx.draft.combinator}
                  fieldRetention={fieldRetentionFromDraft(ctx.draft)}
                  statePolicy={statePolicyFromDraft(ctx.draft)}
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
              key: "partition",
              label: "Slurm partition",
              type: "text",
              mono: true,
              placeholder: "proxima",
              showWhen: (d) => d.routingTarget !== "local",
            },
            {
              key: "pilotFirst",
              label: "Run Pilot Case (#0) for auto-sizing first",
              type: "switch",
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
              format: (d) =>
                estimate3DStorageLabel(
                  computeSweepAxisCaseCount(d.axes, d.combinator).count,
                  fieldRetentionFromDraft(d),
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
              <Play data-icon="inline-start" size={12} />
              Run Pilot Case (#0)
            </Button>
          ),
        },
      ],
      details: (d) => {
        const count = computeSweepAxisCaseCount(d.axes, d.combinator).count;
        const scope = inferSweepInvalidationScope(d.axes, d.invalidationScopeOverride);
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
            value: d.childStageIds.length > 0 ? d.childStageIds.join(", ") : "None",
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
          if (onCommitSweep) {
            return onCommitSweep(draft);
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
      sweepId,
      titleLabel,
    ],
  );

  return <StageSpecHost baseline={baseline} selection={selection} spec={spec} />;
}
