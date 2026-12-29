"use client";

import {
  Cpu,
  Database,
  Eye,
  FileCode2,
  GitBranch,
  Layers,
  Play,
  SlidersHorizontal,
  Table2,
} from "lucide-react";
import { useContext, useMemo, useState } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import {
  findSweepNodeInTree,
  readStudyStageSource,
} from "@/shared/domain/study/studyStageSource";
import {
  computeEffectiveSweepParallelism,
  computeSweepAxisCaseCount,
  detectCoerciveOrReversingFieldScan,
  formatFieldRetentionLabel,
  formatInvalidationScopeLabel,
  formatStatePolicyLabel,
  formatSweepLoopDefaultLabel,
  formatSweepPolicyBadge,
  inferSweepInvalidationScope,
  MAX_SWEEP_WORKERS,
  resolveAxisSampleCount,
  SWEEP_SHA256_HEX_RE,
  type SweepExpandedCaseRow,
} from "@/shared/domain/study/sweepLoopModel";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Switch } from "@/shared/ui/Switch";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import type { InspectorFact, InspectorSpec } from "../../../template";
import type { StudyPipelineSweepPatchInput } from "../../../panels/StudyStageAuthoringModel";
import { useKernelStudyAuthoring } from "../../../panels/study/useConnectedStudyAuthoring";
import { StageSpecHost } from "../../../panels/stages/StageSharedControls";
import { stageBreadcrumbs } from "./stageShared";
import {
  buildSweepLoopNotices,
  buildSweepPythonSnippet,
  collectSweepValidationErrors,
  createFallbackSweepDraft,
  defaultWireRoutingForTarget,
  draftFromPipelineSweepNode,
  draftFromSweepSnapshot,
  draftToSweepPatchInput,
  estimate3DStorageLabel,
  fieldRetentionFromDraft,
  statePolicyFromDraft,
  type SweepChildStageDescriptor,
  type SweepLoopStageDraft,
  type SweepLoopStageTestSnapshot,
  type SweepPilotRunRequest,
} from "./sweepLoopStageDraft";
import {
  SweepAxesEditor,
  SweepCaseTableSectionHost,
} from "./SweepLoopStageEditors";

export {
  buildSweepPythonSnippet,
  collectSweepValidationErrors,
  draftFromSweepSnapshot,
  draftToSweepPatchInput,
  type SweepChildStageDescriptor,
  type SweepLoopStageDraft,
  type SweepLoopStageTestSnapshot,
  type SweepPilotRunRequest,
};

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
