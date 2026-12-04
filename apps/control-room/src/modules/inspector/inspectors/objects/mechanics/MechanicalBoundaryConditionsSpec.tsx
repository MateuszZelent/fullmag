"use client";

import { Plus, Shield, SlidersHorizontal, Trash2 } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import { MODEL_PHYSICS_GRAPH_PATH } from "@/kernel/api/apiPaths";
import {
  acknowledgedAuthoringSceneRevision,
  invalidateAuthoringMutationDependents,
} from "@/kernel/authoring/authoringMutationInvalidation";
import { useKernel } from "@/kernel/KernelContext";
import {
  publishCommittedSceneResource,
  useSceneResource,
} from "@/kernel/resources/geometryLifecycleResources";
import type { Selection } from "@/kernel/selection/selectionTypes";
import {
  buildDeleteMechanicalBcMergePatch,
  buildMechanicsValidationContext,
  buildUpsertMechanicalBcMergePatch,
  defaultMechanicalBc,
  extractSceneMechanicalBcs,
  formatMechanicalBcLabel,
  formatMechanicalBcSummary,
  MECHANICAL_BC_KIND_LABELS,
  MECHANICAL_BC_KINDS,
  MECHANICAL_BC_SHORT_LABELS,
  MECHANICAL_FACE_OPTIONS,
  PERIODIC_PAIR_OPTIONS,
  validateMechanicalBoundaryCondition,
  type MechanicalBoundaryConditionIR,
  type MechanicalBoundaryConditionKind,
} from "@/shared/domain/physics/mechanicsAuthoring";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/shared/ui/AlertDialog";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import type { InspectorPanelProps } from "../../../inspectorTypes";
import {
  buildRootSelection,
  FREQUENCY_UNITS,
  LENGTH_UNITS,
  SpecInspectorHost,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorFact, InspectorNotice, InspectorSpec } from "../../../template";

interface MechanicalBcSummaryRow {
  readonly index: number;
  readonly bc: MechanicalBoundaryConditionIR;
  readonly label: string;
  readonly summary: string;
  readonly kindLabel: string;
}

interface MechanicalBcsRootDraft {
  readonly rows: readonly MechanicalBcSummaryRow[];
}

export interface MechanicalBcEditorDraft {
  readonly isNew: boolean;
  readonly editIndex: number | null;
  readonly kind: MechanicalBoundaryConditionKind;
  readonly surface: string;
  readonly u: readonly [number, number, number];
  readonly t: readonly [number, number, number];
  readonly pairId: string;
  readonly pmlFacesText: string;
  readonly pmlWidthM: number;
  readonly pmlTargetReflection: number;
  readonly pmlF0Hz: number;
}

function normalizeBcKind(raw: string | undefined): MechanicalBoundaryConditionKind {
  if (raw && (MECHANICAL_BC_KINDS as readonly string[]).includes(raw)) {
    return raw as MechanicalBoundaryConditionKind;
  }
  return "clamped";
}

export function hydrateMechanicalBcDraft(
  bc: MechanicalBoundaryConditionIR,
  editIndex: number | null,
  isNew: boolean,
): MechanicalBcEditorDraft {
  return {
    isNew,
    editIndex,
    kind: bc.kind,
    surface:
      bc.kind === "periodic"
        ? "z-"
        : bc.kind === "ade_cfs_pml"
          ? bc.faces[0] ?? "x-"
          : bc.surface,
    u: bc.kind === "prescribed_displacement" ? [bc.u[0], bc.u[1], bc.u[2]] : [0, 0, 0],
    t: bc.kind === "prescribed_traction" ? [bc.t[0], bc.t[1], bc.t[2]] : [0, 0, 1e6],
    pairId: bc.kind === "periodic" ? bc.pair_id : "x_faces",
    pmlFacesText: bc.kind === "ade_cfs_pml" ? bc.faces.join(", ") : "x-, x+",
    pmlWidthM: bc.kind === "ade_cfs_pml" ? bc.width_m : 100e-9,
    pmlTargetReflection: bc.kind === "ade_cfs_pml" ? bc.target_reflection : 1e-6,
    pmlF0Hz: bc.kind === "ade_cfs_pml" ? bc.f0_hz : 5e9,
  };
}

export function buildMechanicalBcFromDraft(
  draft: MechanicalBcEditorDraft,
): MechanicalBoundaryConditionIR {
  const surface = draft.surface.trim();
  switch (draft.kind) {
    case "clamped":
      return { kind: "clamped", surface };
    case "traction_free":
      return { kind: "traction_free", surface };
    case "roller_symmetry":
      return { kind: "roller_symmetry", surface };
    case "lysmer_kuhlemeyer":
      return { kind: "lysmer_kuhlemeyer", surface };
    case "prescribed_displacement":
      return {
        kind: "prescribed_displacement",
        surface,
        u: [draft.u[0], draft.u[1], draft.u[2]],
      };
    case "prescribed_traction":
      return {
        kind: "prescribed_traction",
        surface,
        t: [draft.t[0], draft.t[1], draft.t[2]],
      };
    case "periodic":
      return {
        kind: "periodic",
        pair_id: draft.pairId.trim(),
      };
    case "ade_cfs_pml":
      return {
        kind: "ade_cfs_pml",
        faces: draft.pmlFacesText
          .split(/[,;]+/)
          .map((token) => token.trim())
          .filter((token) => token.length > 0),
        width_m: draft.pmlWidthM,
        target_reflection: draft.pmlTargetReflection,
        f0_hz: draft.pmlF0Hz,
      };
  }
}

/* ── Root Overview Panel (`physics.mechanical-bcs`) ── */

export function MechanicalBoundaryConditionsInspectorPanel({
  selection,
}: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [pendingDelete, setPendingDelete] = useState<MechanicalBcSummaryRow | null>(null);

  const bcs = useMemo(() => extractSceneMechanicalBcs(scene.data), [scene.data]);
  const rows = useMemo<readonly MechanicalBcSummaryRow[]>(
    () =>
      bcs.map((bc, index) => ({
        index,
        bc,
        label: formatMechanicalBcLabel(bc, index),
        summary: formatMechanicalBcSummary(bc),
        kindLabel: MECHANICAL_BC_SHORT_LABELS[bc.kind],
      })),
    [bcs],
  );
  const baseline = useMemo<MechanicalBcsRootDraft>(() => ({ rows }), [rows]);

  const openNewBcDraft = useCallback(
    (
      kind: MechanicalBoundaryConditionKind,
      selectNode: (next: Omit<Selection, "moduleSource">) => void,
    ) => {
      const nodeId = `model:physics:mechanical-bcs:draft:${kind}`;
      selectNode({
        kind: "physics.mechanical-bc",
        label: `New ${MECHANICAL_BC_SHORT_LABELS[kind]} BC`,
        nodeId,
        objectId: null,
        ref: {
          defaultKind: kind,
          draft: true,
          kind: "physics.mechanical-bc",
          nodeId,
          type: "mechanical-bc",
        },
      });
    },
    [],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    const { mergePatch } = buildDeleteMechanicalBcMergePatch(bcs, target.index);
    const tx = await kernel.api.model.commitTransaction({
      kind: "merge_patch",
      base_revision: scene.data?.revision ?? null,
      merge_patch: mergePatch,
    });
    const rev = acknowledgedAuthoringSceneRevision(tx);
    if (tx.committed_scene) {
      publishCommittedSceneResource(kernel.resources, tx.committed_scene, rev);
    }
    invalidateAuthoringMutationDependents(kernel.resources, "interaction", rev);
    kernel.resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, rev);
  }, [bcs, kernel.api.model, kernel.resources, pendingDelete, scene.data?.revision]);

  const spec = useMemo<InspectorSpec<MechanicalBcsRootDraft>>(
    () => ({
      id: "physics.mechanical-bcs-root",
      header: {
        breadcrumbs: [
          {
            id: "session",
            label: "Session Model",
            selection: buildRootSelection("session.root", "model:session", "Session Model"),
          },
          {
            id: "global",
            label: "Global Physics",
            selection: buildRootSelection(
              "physics.scope.global",
              "model:physics:global",
              "Global Physics",
            ),
          },
          { id: "mechanical-bcs", label: "Mechanical BCs" },
        ],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: Shield,
        title: () => "Mechanical Boundary Conditions",
        kindLabel: "Elasticity & magnetoelastic boundary constraints",
        entityId: "model:physics:mechanical-bcs",
        statePill: (draft) => ({
          tone: draft.rows.length > 0 ? "ok" : "neutral",
          label: `${draft.rows.length} BCs`,
        }),
      },
      facts: (draft): readonly InspectorFact[] => [
        { id: "total", label: "Total BCs", value: String(draft.rows.length) },
        {
          id: "dirichlet",
          label: "Dirichlet / Clamped",
          value: String(
            draft.rows.filter(
              (r) => r.bc.kind === "clamped" || r.bc.kind === "prescribed_displacement",
            ).length,
          ),
        },
      ],
      sections: [
        {
          id: "mechanical-bcs-create",
          title: "Add mechanical boundary condition",
          icon: Plus,
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <div className="grid grid-cols-2 gap-1.5" data-slot="mechanical-bc-starters">
                  {MECHANICAL_BC_KINDS.map((kind) => (
                    <Button
                      key={kind}
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => openNewBcDraft(kind, ctx.selectNode)}
                    >
                      <Plus aria-hidden="true" size={12} />
                      <span>{MECHANICAL_BC_SHORT_LABELS[kind]}</span>
                    </Button>
                  ))}
                </div>
              ),
            },
          ],
        },
        {
          id: "mechanical-bcs-table",
          title: "Configured mechanical BCs",
          icon: Shield,
          defaultOpen: true,
          emptyState: (d) =>
            d.rows.length === 0
              ? {
                  icon: Shield,
                  title: "No mechanical boundary conditions configured",
                  description:
                    "Add clamped, Dirichlet, traction, roller symmetry, periodic, Lysmer-Kuhlemeyer Robin damper, or ADE-CFS PML constraints.",
                }
              : null,
          rows: [
            {
              type: "table",
              wide: true,
              showWhen: (d) => d.rows.length > 0,
              rowKey: (rawRow) => String((rawRow as MechanicalBcSummaryRow).index),
              rows: (d) => d.rows,
              onSelectRow: (rawRow, ctx) => {
                const row = rawRow as MechanicalBcSummaryRow;
                const nodeId = `model:physics:mechanical-bcs:${row.index}`;
                ctx.selectNode({
                  kind: "physics.mechanical-bc",
                  label: row.label,
                  nodeId,
                  objectId: null,
                  ref: {
                    kind: "physics.mechanical-bc",
                    mechanicalBcIndex: row.index,
                    nodeId,
                    type: "mechanical-bc",
                  },
                });
              },
              columns: [
                {
                  id: "label",
                  header: "Constraint",
                  renderCell: (rawRow) => {
                    const row = rawRow as MechanicalBcSummaryRow;
                    return (
                      <div className="flex flex-col">
                        <span className="font-medium text-[var(--fm-text)]">{row.label}</span>
                        <span className="text-xs text-[var(--fm-text-muted)]">{row.summary}</span>
                      </div>
                    );
                  },
                },
                {
                  id: "kind",
                  header: "Type",
                  renderCell: (rawRow) => (
                    <Badge variant="secondary">
                      {(rawRow as MechanicalBcSummaryRow).kindLabel}
                    </Badge>
                  ),
                },
                {
                  id: "actions",
                  header: "",
                  align: "right",
                  renderCell: (rawRow) => {
                    const row = rawRow as MechanicalBcSummaryRow;
                    return (
                      <Button
                        aria-label={`Delete ${row.label}`}
                        size="icon"
                        type="button"
                        variant="ghost"
                        onClick={(event) => {
                          event.stopPropagation();
                          setPendingDelete(row);
                        }}
                      >
                        <Trash2 aria-hidden="true" size={13} />
                      </Button>
                    );
                  },
                },
              ],
            },
          ],
        },
      ],
      commitBar: {
        mode: "immediate",
        statusMessage: () =>
          "Select a mechanical boundary condition to edit its face selector, vector values, or absorber parameters",
      },
    }),
    [openNewBcDraft],
  );

  return (
    <SpecInspectorHost baseline={baseline} selection={selection} spec={spec}>
      <AlertDialog
        open={pendingDelete !== null}
        onOpenChange={(open) => {
          if (!open) setPendingDelete(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              Delete mechanical BC &ldquo;{pendingDelete?.label ?? ""}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This removes the mechanical boundary condition from scene.mechanical_bcs.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleConfirmDelete()}>
              Delete BC
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}

/* ── Single Item / Draft Editor Panel (`physics.mechanical-bc`) ── */

export function MechanicalBoundaryConditionInspectorPanel({
  selection,
}: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);

  const bcs = useMemo(() => extractSceneMechanicalBcs(scene.data), [scene.data]);
  const ref = selection.ref?.type === "mechanical-bc" ? selection.ref : null;
  const isDraft =
    Boolean(ref?.draft) || Boolean(selection.nodeId?.includes(":draft"));
  const editIndex =
    !isDraft && typeof ref?.mechanicalBcIndex === "number"
      ? ref.mechanicalBcIndex
      : null;
  const existingBc =
    editIndex !== null && editIndex >= 0 && editIndex < bcs.length
      ? bcs[editIndex]!
      : null;

  const defaultObjectId = useMemo(() => {
    const elObj = scene.data?.elasticity_modules?.[0];
    if (elObj && typeof elObj.object_id === "string" && elObj.object_id.trim()) {
      return elObj.object_id.trim();
    }
    return scene.data?.objects?.[0]?.id ?? null;
  }, [scene.data?.elasticity_modules, scene.data?.objects]);

  const defaultKind = normalizeBcKind(ref?.defaultKind);

  const baseline = useMemo<MechanicalBcEditorDraft>(() => {
    if (existingBc && editIndex !== null) {
      return hydrateMechanicalBcDraft(existingBc, editIndex, false);
    }
    return hydrateMechanicalBcDraft(
      defaultMechanicalBc(defaultKind, defaultObjectId),
      null,
      true,
    );
  }, [defaultKind, defaultObjectId, editIndex, existingBc]);

  const objectChoices = useMemo(
    () =>
      (scene.data?.objects ?? [])
        .filter((obj) => Boolean(obj?.id))
        .map((obj) => ({ id: obj.id, name: obj.name || obj.id })),
    [scene.data?.objects],
  );

  const validateDraft = useCallback(
    (draft: MechanicalBcEditorDraft): string | null => {
      const candidate = buildMechanicalBcFromDraft(draft);
      const ctx = buildMechanicsValidationContext(scene.data, {
        existingBcs: bcs,
        editingBcIndex: draft.isNew ? null : draft.editIndex,
      });
      return validateMechanicalBoundaryCondition(candidate, ctx);
    },
    [bcs, scene.data],
  );

  const handleDelete = useCallback(async () => {
    if (editIndex === null) return;
    setConfirmDeleteOpen(false);
    const { mergePatch } = buildDeleteMechanicalBcMergePatch(bcs, editIndex);
    const tx = await kernel.api.model.commitTransaction({
      kind: "merge_patch",
      base_revision: scene.data?.revision ?? null,
      merge_patch: mergePatch,
    });
    const rev = acknowledgedAuthoringSceneRevision(tx);
    if (tx.committed_scene) {
      publishCommittedSceneResource(kernel.resources, tx.committed_scene, rev);
    }
    invalidateAuthoringMutationDependents(kernel.resources, "interaction", rev);
    kernel.resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, rev);
    kernel.selection.set(
      buildRootSelection(
        "physics.mechanical-bcs",
        "model:physics:mechanical-bcs",
        "Mechanical BCs",
      ),
      "inspector",
    );
  }, [bcs, editIndex, kernel.api.model, kernel.resources, kernel.selection, scene.data?.revision]);

  const spec = useMemo<InspectorSpec<MechanicalBcEditorDraft>>(
    () => ({
      id: "physics.mechanical-bc",
      header: {
        breadcrumbs: [
          {
            id: "session",
            label: "Session Model",
            selection: buildRootSelection("session.root", "model:session", "Session Model"),
          },
          {
            id: "mechanical-bcs",
            label: "Mechanical BCs",
            selection: buildRootSelection(
              "physics.mechanical-bcs",
              "model:physics:mechanical-bcs",
              "Mechanical BCs",
            ),
          },
          {
            id: "item",
            label: baseline.isNew
              ? "New BC"
              : formatMechanicalBcLabel(buildMechanicalBcFromDraft(baseline), editIndex ?? undefined),
          },
        ],
        actions: !baseline.isNew
          ? [
              {
                id: "delete-mechanical-bc",
                label: "Delete BC",
                icon: Trash2,
                tone: "danger",
                onRun: () => {
                  setConfirmDeleteOpen(true);
                },
              },
            ]
          : [],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: SlidersHorizontal,
        title: (d) =>
          d.isNew
            ? `New ${MECHANICAL_BC_SHORT_LABELS[d.kind]} BC`
            : formatMechanicalBcLabel(buildMechanicalBcFromDraft(d), d.editIndex ?? undefined),
        kindLabel: "Mechanical boundary condition (scene.mechanical_bcs)",
        entityId: selection.nodeId ?? "model:physics:mechanical-bcs:draft",
        statePill: (d) => ({
          tone: validateDraft(d) ? "err" : d.isNew ? "info" : "ok",
          label: validateDraft(d) ? "Invalid" : d.isNew ? "Draft" : "Active",
        }),
      },
      facts: (d): readonly InspectorFact[] => [
        { id: "kind", label: "Type", value: MECHANICAL_BC_SHORT_LABELS[d.kind] },
        {
          id: "target",
          label: d.kind === "periodic" ? "Pair" : "Target",
          value:
            d.kind === "periodic"
              ? d.pairId || "Unassigned"
              : d.kind === "ade_cfs_pml"
                ? d.pmlFacesText || "Unassigned"
                : d.surface || "Unassigned",
        },
      ],
      notices: (d): readonly InspectorNotice<MechanicalBcEditorDraft>[] => {
        const err = validateDraft(d);
        return err
          ? [{ id: "bc-validation", tone: "err", title: "Validation error", text: err }]
          : [];
      },
      sections: [
        {
          id: "mechanical-bc-definition",
          title: "Boundary condition definition",
          icon: Shield,
          defaultOpen: true,
          rows: [
            {
              key: "kind",
              type: "select",
              label: "Boundary condition type",
              options: MECHANICAL_BC_KINDS.map((kind) => ({
                value: kind,
                label: MECHANICAL_BC_KIND_LABELS[kind],
              })),
            },
            {
              key: "surface",
              type: "text",
              mono: true,
              label: "Surface selector (<face> or <object>:<face>)",
              placeholder: defaultObjectId ? `${defaultObjectId}:z-` : "z-",
              showWhen: (d) => d.kind !== "periodic" && d.kind !== "ade_cfs_pml",
              validate: (_v, d) =>
                d.kind !== "periodic" && d.kind !== "ade_cfs_pml" ? validateDraft(d) : null,
            },
            {
              type: "custom",
              wide: true,
              label: "Quick face presets",
              showWhen: (d) => d.kind !== "periodic" && d.kind !== "ade_cfs_pml",
              render: (ctx) => {
                const ownerPrefix = ctx.draft.surface.includes(":")
                  ? `${ctx.draft.surface.split(":")[0]?.trim()}:`
                  : defaultObjectId
                    ? `${defaultObjectId}:`
                    : "";
                return (
                  <div className="flex flex-col gap-1.5 text-xs">
                    <div className="flex flex-wrap gap-1">
                      {MECHANICAL_FACE_OPTIONS.map((face) => (
                        <Button
                          key={face.value}
                          size="sm"
                          type="button"
                          variant="ghost"
                          onClick={() => ctx.setField("surface", `${ownerPrefix}${face.value}`)}
                        >
                          {face.value}
                        </Button>
                      ))}
                    </div>
                    {objectChoices.length > 0 ? (
                      <div className="flex flex-wrap items-center gap-1 text-xs text-[var(--fm-text-muted)]">
                        <span>Scope to object:</span>
                        <Button
                          size="sm"
                          type="button"
                          variant="ghost"
                          onClick={() => {
                            const face = ctx.draft.surface.includes(":")
                              ? ctx.draft.surface.split(":").slice(1).join(":").trim() || "z-"
                              : ctx.draft.surface.trim() || "z-";
                            ctx.setField("surface", face);
                          }}
                        >
                          Global
                        </Button>
                        {objectChoices.map((obj) => (
                          <Button
                            key={obj.id}
                            size="sm"
                            type="button"
                            variant="ghost"
                            onClick={() => {
                              const face = ctx.draft.surface.includes(":")
                                ? ctx.draft.surface.split(":").slice(1).join(":").trim() || "z-"
                                : ctx.draft.surface.trim() || "z-";
                              ctx.setField("surface", `${obj.id}:${face}`);
                            }}
                          >
                            {obj.id}
                          </Button>
                        ))}
                      </div>
                    ) : null}
                  </div>
                );
              },
            },
            {
              key: "u",
              type: "vector3",
              label: "Prescribed displacement u [m]",
              showWhen: (d) => d.kind === "prescribed_displacement",
            },
            {
              key: "t",
              type: "vector3",
              label: "Prescribed surface traction t [Pa]",
              showWhen: (d) => d.kind === "prescribed_traction",
            },
            {
              key: "pairId",
              type: "select",
              label: "Periodic axis pair (pair_id)",
              showWhen: (d) => d.kind === "periodic",
              options: PERIODIC_PAIR_OPTIONS,
              validate: (_v, d) => (d.kind === "periodic" ? validateDraft(d) : null),
            },
            {
              key: "pmlFacesText",
              type: "text",
              mono: true,
              label: "ADE-CFS PML faces (comma-separated)",
              placeholder: "x-, x+",
              showWhen: (d) => d.kind === "ade_cfs_pml",
              validate: (_v, d) => (d.kind === "ade_cfs_pml" ? validateDraft(d) : null),
            },
            {
              key: "pmlWidthM",
              type: "quantity",
              label: "PML thickness",
              symbol: <>w</>,
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
              showWhen: (d) => d.kind === "ade_cfs_pml",
            },
            {
              key: "pmlTargetReflection",
              type: "number",
              label: "Target reflection coefficient R (0 < R < 1)",
              step: 1e-6,
              showWhen: (d) => d.kind === "ade_cfs_pml",
            },
            {
              key: "pmlF0Hz",
              type: "quantity",
              label: "Center frequency",
              symbol: (
                <>
                  f<sub>0</sub>
                </>
              ),
              units: FREQUENCY_UNITS,
              defaultDisplayUnit: "GHz",
              min: 0,
              minExclusive: true,
              showWhen: (d) => d.kind === "ade_cfs_pml",
            },
          ],
        },
      ],
      commitBar: {
        mode: "staged",
        applyLabel: baseline.isNew ? "Add Mechanical BC" : "Apply",
        allowCleanApply: baseline.isNew,
        lockReason: (d) => validateDraft(d),
        onApply: async (draft) => {
          const err = validateDraft(draft);
          if (err) throw new Error(err);
          const built = buildMechanicalBcFromDraft(draft);
          const { mergePatch, nextIndex } = buildUpsertMechanicalBcMergePatch(
            bcs,
            built,
            draft.isNew ? null : draft.editIndex,
          );
          const tx = await kernel.api.model.commitTransaction({
            kind: "merge_patch",
            base_revision: scene.data?.revision ?? null,
            merge_patch: mergePatch,
          });
          const rev = acknowledgedAuthoringSceneRevision(tx);
          if (tx.committed_scene) {
            publishCommittedSceneResource(kernel.resources, tx.committed_scene, rev);
          }
          invalidateAuthoringMutationDependents(kernel.resources, "interaction", rev);
          kernel.resources.invalidate(MODEL_PHYSICS_GRAPH_PATH, rev);
          const nodeId = `model:physics:mechanical-bcs:${nextIndex}`;
          kernel.selection.set(
            {
              kind: "physics.mechanical-bc",
              label: formatMechanicalBcLabel(built, nextIndex),
              nodeId,
              objectId: null,
              ref: {
                kind: "physics.mechanical-bc",
                mechanicalBcIndex: nextIndex,
                nodeId,
                type: "mechanical-bc",
              },
            },
            "inspector",
          );
        },
      },
    }),
    [
      baseline,
      bcs,
      defaultObjectId,
      editIndex,
      kernel.api.model,
      kernel.resources,
      kernel.selection,
      objectChoices,
      scene.data?.revision,
      selection.nodeId,
      validateDraft,
    ],
  );

  return (
    <SpecInspectorHost baseline={baseline} selection={selection} spec={spec}>
      <AlertDialog open={confirmDeleteOpen} onOpenChange={setConfirmDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete mechanical boundary condition?</AlertDialogTitle>
            <AlertDialogDescription>
              This removes this boundary condition from scene.mechanical_bcs.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleDelete()}>
              Delete BC
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}
