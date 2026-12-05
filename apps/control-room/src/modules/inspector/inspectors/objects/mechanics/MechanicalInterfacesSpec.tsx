"use client";

import { GitCompareArrows, Plus, Trash2 } from "lucide-react";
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
  buildDeleteMechanicalInterfaceMergePatch,
  buildMechanicalInterfaceValidationContext,
  buildUpsertMechanicalInterfaceMergePatch,
  defaultMechanicalInterface,
  extractSceneMechanicalInterfaces,
  formatMechanicalInterfaceSummary,
  MECHANICAL_INTERFACE_KIND_LABELS,
  MECHANICAL_INTERFACE_SHORT_LABELS,
  mechanicalInterfaceDisplayLabel,
  validateMechanicalInterface,
  type MechanicalInterfaceIR,
} from "@/shared/domain/physics/mechanicalInterfaceAuthoring";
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
  SpecInspectorHost,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorFact, InspectorNotice, InspectorSpec } from "../../../template";
import {
  buildMechanicalInterfaceFromDraft,
  hydrateMechanicalInterfaceDraft,
  type MechanicalInterfaceEditorDraft,
} from "./mechanicalInterfaceDraft";

export {
  buildMechanicalInterfaceFromDraft,
  hydrateMechanicalInterfaceDraft,
  type MechanicalInterfaceEditorDraft,
};

interface MechanicalInterfaceSummaryRow {
  readonly iface: MechanicalInterfaceIR;
  readonly id: string;
  readonly pair: string;
  readonly summary: string;
}

interface MechanicalInterfacesRootDraft {
  readonly rows: readonly MechanicalInterfaceSummaryRow[];
}

/* ── Root Overview Panel (`physics.mechanical-interfaces`) ── */

export function MechanicalInterfacesInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [pendingDelete, setPendingDelete] = useState<MechanicalInterfaceSummaryRow | null>(null);

  const interfaces = useMemo(
    () => extractSceneMechanicalInterfaces(scene.data),
    [scene.data],
  );
  const rows = useMemo<readonly MechanicalInterfaceSummaryRow[]>(
    () =>
      interfaces.map((iface) => ({
        iface,
        id: iface.id,
        pair: `${iface.object_a || "?"} ↔ ${iface.object_b || "?"}`,
        summary: formatMechanicalInterfaceSummary(iface),
      })),
    [interfaces],
  );
  const baseline = useMemo<MechanicalInterfacesRootDraft>(() => ({ rows }), [rows]);

  const openNewInterfaceDraft = useCallback(
    (selectNode: (next: Omit<Selection, "moduleSource">) => void) => {
      const nodeId = "model:physics:mechanical-interfaces:draft:schoenberg_linear_slip";
      selectNode({
        kind: "physics.mechanical-interface",
        label: "New Schoenberg Interface",
        nodeId,
        objectId: null,
        ref: {
          defaultKind: "schoenberg_linear_slip",
          draft: true,
          kind: "physics.mechanical-interface",
          nodeId,
          type: "mechanical-interface",
        },
      });
    },
    [],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    const { mergePatch } = buildDeleteMechanicalInterfaceMergePatch(interfaces, target.id);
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
  }, [interfaces, kernel.api.model, kernel.resources, pendingDelete, scene.data?.revision]);

  const spec = useMemo<InspectorSpec<MechanicalInterfacesRootDraft>>(
    () => ({
      id: "physics.mechanical-interfaces-root",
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
          { id: "mechanical-interfaces", label: "Mechanical Interfaces" },
        ],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: GitCompareArrows,
        title: () => "Compliant Mechanical Interfaces",
        kindLabel: "Schoenberg linear-slip acoustic interfaces (scene.mechanical_interfaces)",
        entityId: "model:physics:mechanical-interfaces",
        statePill: (draft) => ({
          tone: draft.rows.length > 0 ? "ok" : "neutral",
          label: `${draft.rows.length} interfaces`,
        }),
      },
      facts: (draft): readonly InspectorFact[] => [
        { id: "total", label: "Total interfaces", value: String(draft.rows.length) },
        {
          id: "damped",
          label: "With viscous damping",
          value: String(
            draft.rows.filter(
              (r) =>
                r.iface.d_n_pa_s_per_m > 0 ||
                r.iface.d_t1_pa_s_per_m > 0 ||
                r.iface.d_t2_pa_s_per_m > 0,
            ).length,
          ),
        },
      ],
      sections: [
        {
          id: "mechanical-interfaces-create",
          title: "Add compliant interface",
          icon: Plus,
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <div className="flex flex-col gap-1.5" data-slot="mechanical-interface-starters">
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => openNewInterfaceDraft(ctx.selectNode)}
                  >
                    <Plus aria-hidden="true" size={12} />
                    <span>{MECHANICAL_INTERFACE_KIND_LABELS.schoenberg_linear_slip}</span>
                  </Button>
                </div>
              ),
            },
          ],
        },
        {
          id: "mechanical-interfaces-table",
          title: "Configured mechanical interfaces",
          icon: GitCompareArrows,
          defaultOpen: true,
          emptyState: (d) =>
            d.rows.length === 0
              ? {
                  icon: GitCompareArrows,
                  title: "No compliant interfaces configured",
                  description:
                    "Define a Schoenberg linear-slip interface (t = K_if [[u]] + D_if [[u̇]]) between two elastic domains.",
                }
              : null,
          rows: [
            {
              type: "table",
              wide: true,
              showWhen: (d) => d.rows.length > 0,
              rowKey: (rawRow) => (rawRow as MechanicalInterfaceSummaryRow).id,
              rows: (d) => d.rows,
              onSelectRow: (rawRow, ctx) => {
                const row = rawRow as MechanicalInterfaceSummaryRow;
                const nodeId = `model:physics:mechanical-interfaces:${row.id}`;
                ctx.selectNode({
                  kind: "physics.mechanical-interface",
                  label: row.id,
                  nodeId,
                  objectId: null,
                  ref: {
                    kind: "physics.mechanical-interface",
                    mechanicalInterfaceId: row.id,
                    nodeId,
                    type: "mechanical-interface",
                  },
                });
              },
              columns: [
                {
                  id: "label",
                  header: "Interface",
                  renderCell: (rawRow) => {
                    const row = rawRow as MechanicalInterfaceSummaryRow;
                    return (
                      <div className="flex flex-col">
                        <span className="font-medium text-[var(--fm-text)]">{row.id}</span>
                        <span className="text-xs text-[var(--fm-text-muted)]">{row.summary}</span>
                      </div>
                    );
                  },
                },
                {
                  id: "kind",
                  header: "Law",
                  renderCell: () => (
                    <Badge variant="secondary">
                      {MECHANICAL_INTERFACE_SHORT_LABELS.schoenberg_linear_slip}
                    </Badge>
                  ),
                },
                {
                  id: "actions",
                  header: "",
                  align: "right",
                  renderCell: (rawRow) => {
                    const row = rawRow as MechanicalInterfaceSummaryRow;
                    return (
                      <Button
                        aria-label={`Delete ${row.id}`}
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
          "Select an interface to edit object pair, SPD stiffness K_if, PSD damping D_if, or local triad",
      },
    }),
    [openNewInterfaceDraft],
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
              Delete mechanical interface &ldquo;{pendingDelete?.id ?? ""}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This removes the Schoenberg linear-slip interface from scene.mechanical_interfaces.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleConfirmDelete()}>
              Delete interface
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}

/* ── Single Item / Draft Editor Panel (`physics.mechanical-interface`) ── */

export function MechanicalInterfaceInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);

  const interfaces = useMemo(
    () => extractSceneMechanicalInterfaces(scene.data),
    [scene.data],
  );
  const ref = selection.ref?.type === "mechanical-interface" ? selection.ref : null;
  const isDraft = Boolean(ref?.draft) || Boolean(selection.nodeId?.includes(":draft"));
  const targetId = !isDraft ? ref?.mechanicalInterfaceId : undefined;
  const existingInterface = targetId
    ? interfaces.find((item) => item.id === targetId) ?? null
    : null;

  const objectOptions = useMemo(() => {
    const objs = (scene.data?.objects ?? []).filter((o) => Boolean(o?.id));
    if (objs.length === 0) return [{ value: "", label: "No objects in scene" }];
    return objs.map((obj) => ({
      value: obj.id,
      label: obj.name && obj.name !== obj.id ? `${obj.name} (${obj.id})` : obj.id,
    }));
  }, [scene.data?.objects]);

  const defaultPair = useMemo<[string, string]>(() => {
    const elasticIds = (scene.data?.elasticity_modules ?? [])
      .map((m) =>
        m && typeof m === "object" && typeof (m as Record<string, unknown>).object_id === "string"
          ? String((m as Record<string, unknown>).object_id).trim()
          : "",
      )
      .filter(Boolean);
    if (elasticIds.length >= 2) return [elasticIds[0]!, elasticIds[1]!];
    const objIds = (scene.data?.objects ?? []).map((o) => o.id).filter(Boolean);
    return [objIds[0] ?? "", objIds[1] ?? ""];
  }, [scene.data?.elasticity_modules, scene.data?.objects]);

  const baseline = useMemo<MechanicalInterfaceEditorDraft>(() => {
    if (existingInterface) {
      return hydrateMechanicalInterfaceDraft(existingInterface, false);
    }
    return hydrateMechanicalInterfaceDraft(
      defaultMechanicalInterface(interfaces, defaultPair[0], defaultPair[1]),
      true,
    );
  }, [defaultPair, existingInterface, interfaces]);

  const validateDraft = useCallback(
    (draft: MechanicalInterfaceEditorDraft): string | null => {
      const candidate = buildMechanicalInterfaceFromDraft(draft);
      const ctx = buildMechanicalInterfaceValidationContext(
        scene.data,
        draft.isNew ? null : draft.previousId,
      );
      return validateMechanicalInterface(candidate, ctx);
    },
    [scene.data],
  );

  const handleDelete = useCallback(async () => {
    if (!targetId) return;
    setConfirmDeleteOpen(false);
    const { mergePatch } = buildDeleteMechanicalInterfaceMergePatch(interfaces, targetId);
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
        "physics.mechanical-interfaces",
        "model:physics:mechanical-interfaces",
        "Mechanical Interfaces",
      ),
      "inspector",
    );
  }, [interfaces, kernel.api.model, kernel.resources, kernel.selection, scene.data?.revision, targetId]);

  const spec = useMemo<InspectorSpec<MechanicalInterfaceEditorDraft>>(
    () => ({
      id: "physics.mechanical-interface-item",
      header: {
        breadcrumbs: [
          {
            id: "session",
            label: "Session Model",
            selection: buildRootSelection("session.root", "model:session", "Session Model"),
          },
          {
            id: "mechanical-interfaces",
            label: "Mechanical Interfaces",
            selection: buildRootSelection(
              "physics.mechanical-interfaces",
              "model:physics:mechanical-interfaces",
              "Mechanical Interfaces",
            ),
          },
          { id: "item", label: existingInterface ? existingInterface.id : "New Interface" },
        ],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: GitCompareArrows,
        title: (d) =>
          d.isNew
            ? "New Schoenberg Linear-Slip Interface"
            : mechanicalInterfaceDisplayLabel(buildMechanicalInterfaceFromDraft(d)),
        kindLabel: "scene.mechanical_interfaces[] · MechanicalInterfaceIR (FP64)",
        entityId: targetId ?? "draft",
        statePill: (d) => ({
          tone: validateDraft(d) ? "err" : d.isNew ? "info" : "ok",
          label: validateDraft(d) ? "Invalid" : d.isNew ? "New draft" : "SPD verified",
        }),
        actions:
          !isDraft && targetId
            ? [
                {
                  id: "delete-mechanical-interface",
                  label: "Delete Interface",
                  icon: Trash2,
                  destructive: true,
                  onClick: () => setConfirmDeleteOpen(true),
                },
              ]
            : undefined,
      },
      facts: (d): readonly InspectorFact[] => [
        { id: "pair", label: "Domains", value: `${d.objectA || "?"} ↔ ${d.objectB || "?"}` },
        { id: "kn", label: "K_n", value: `${d.kNPaPerM.toExponential(2)} Pa/m` },
        {
          id: "kt",
          label: "K_t1 / K_t2",
          value: `${d.kT1PaPerM.toExponential(1)} / ${d.kT2PaPerM.toExponential(1)} Pa/m`,
        },
      ],
      notices: (d): readonly InspectorNotice<MechanicalInterfaceEditorDraft>[] => {
        const err = validateDraft(d);
        return err ? [{ id: "interface-validation", tone: "err", text: err }] : [];
      },
      sections: [
        {
          id: "interface-domains",
          title: "Interface identity & coupled elastic domains",
          icon: GitCompareArrows,
          defaultOpen: true,
          rows: [
            {
              key: "id",
              type: "text",
              mono: true,
              label: "Interface ID",
              placeholder: "yig_ggg_adhesive",
            },
            {
              key: "objectA",
              type: "select",
              label: "Domain A (object_a)",
              options: objectOptions,
            },
            {
              key: "objectB",
              type: "select",
              label: "Domain B (object_b)",
              options: objectOptions,
            },
          ],
        },
        {
          id: "interface-stiffness",
          title: "SPD interface stiffness K_if [Pa/m = N/m³]",
          icon: GitCompareArrows,
          defaultOpen: true,
          rows: [
            {
              key: "kNPaPerM",
              type: "number",
              label: "Normal stiffness K_n [Pa/m] (> 0)",
              min: 0,
              step: 1e16,
            },
            {
              key: "kT1PaPerM",
              type: "number",
              label: "Tangential stiffness K_t1 [Pa/m] (> 0)",
              min: 0,
              step: 1e16,
            },
            {
              key: "kT2PaPerM",
              type: "number",
              label: "Tangential stiffness K_t2 [Pa/m] (> 0)",
              min: 0,
              step: 1e16,
            },
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <div className="flex flex-wrap gap-1.5 text-xs">
                  <Button
                    size="sm"
                    type="button"
                    variant="ghost"
                    onClick={() =>
                      ctx.patchDraft({
                        kT1PaPerM: ctx.draft.kNPaPerM,
                        kT2PaPerM: ctx.draft.kNPaPerM,
                      })
                    }
                  >
                    Match isotropic K_t = K_n
                  </Button>
                </div>
              ),
            },
          ],
        },
        {
          id: "interface-damping",
          title: "Passive PSD viscous damping D_if [Pa·s/m]",
          icon: GitCompareArrows,
          defaultOpen: true,
          rows: [
            {
              key: "dNPaSPerM",
              type: "number",
              label: "Normal damping D_n [Pa·s/m] (≥ 0)",
              min: 0,
              step: 1e5,
            },
            {
              key: "dT1PaSPerM",
              type: "number",
              label: "Tangential damping D_t1 [Pa·s/m] (≥ 0)",
              min: 0,
              step: 1e5,
            },
            {
              key: "dT2PaSPerM",
              type: "number",
              label: "Tangential damping D_t2 [Pa·s/m] (≥ 0)",
              min: 0,
              step: 1e5,
            },
          ],
        },
        {
          id: "interface-frame",
          title: "Optional interface triad (n, t₁)",
          icon: GitCompareArrows,
          defaultOpen: false,
          rows: [
            {
              key: "hasExplicitNormal",
              type: "switch",
              label: "Specify explicit interface normal n (object_a → object_b)",
            },
            {
              key: "normal",
              type: "vector3",
              label: "Normal vector n",
              showWhen: (d) => d.hasExplicitNormal,
            },
            {
              key: "hasExplicitTangentAxis",
              type: "switch",
              label: "Specify explicit reference tangent axis t₁",
            },
            {
              key: "tangentAxis",
              type: "vector3",
              label: "Tangent axis t₁ (non-collinear with n)",
              showWhen: (d) => d.hasExplicitTangentAxis,
            },
          ],
        },
      ],
      commitBar: {
        mode: "staged",
        allowCleanApply: isDraft,
        applyLabel: isDraft ? "Create Interface" : "Apply Interface",
        cleanMessage: () => "Schoenberg interface matches scene.mechanical_interfaces",
        lockReason: (d) => validateDraft(d),
        onApply: async (draft) => {
          const err = validateDraft(draft);
          if (err) return false;
          const candidate = buildMechanicalInterfaceFromDraft(draft);
          const { mergePatch, interfaceId } = buildUpsertMechanicalInterfaceMergePatch(
            interfaces,
            candidate,
            draft.isNew ? null : draft.previousId,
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
          const nodeId = `model:physics:mechanical-interfaces:${interfaceId}`;
          kernel.selection.set(
            {
              kind: "physics.mechanical-interface",
              label: interfaceId,
              nodeId,
              objectId: null,
              ref: {
                kind: "physics.mechanical-interface",
                mechanicalInterfaceId: interfaceId,
                nodeId,
                type: "mechanical-interface",
              },
            },
            "inspector",
          );
          return true;
        },
      },
    }),
    [
      existingInterface,
      interfaces,
      isDraft,
      kernel.api.model,
      kernel.resources,
      kernel.selection,
      objectOptions,
      scene.data?.revision,
      targetId,
      validateDraft,
    ],
  );

  return (
    <SpecInspectorHost baseline={baseline} selection={selection} spec={spec}>
      <AlertDialog open={confirmDeleteOpen} onOpenChange={setConfirmDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              Delete interface &ldquo;{targetId ?? ""}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This removes the Schoenberg linear-slip interface from scene.mechanical_interfaces.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleDelete()}>
              Delete interface
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}
