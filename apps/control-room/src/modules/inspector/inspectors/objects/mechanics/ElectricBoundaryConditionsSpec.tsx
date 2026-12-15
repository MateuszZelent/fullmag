"use client";

import { SampleEnvelopeFields } from "./SampleEnvelopeFields";
import { Plus, Radio, Trash2, Zap } from "lucide-react";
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
  buildDeleteElectricBcMergePatch,
  buildElectricBcValidationContext,
  buildUpsertElectricBcMergePatch,
  defaultElectricBc,
  ELECTRIC_BC_KIND_LABELS,
  ELECTRIC_BC_KINDS,
  ELECTRIC_BC_SHORT_LABELS,
  electricBcDisplayLabel,
  extractSceneElectricBcs,
  formatElectricBcSummary,
  validateElectricBc,
  type ElectricBoundaryConditionIR,
  type ElectricBoundaryConditionKind,
} from "@/shared/domain/physics/electricBcAuthoring";
import { MECHANICAL_FACE_OPTIONS } from "@/shared/domain/physics/mechanicsAuthoring";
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
  ANGLE_UNITS,
  buildRootSelection,
  FREQUENCY_UNITS,
  LENGTH_UNITS,
  SpecInspectorHost,
  TIME_UNITS,
  VOLTAGE_UNITS,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorFact, InspectorNotice, InspectorSpec } from "../../../template";
import {
  buildElectricBcFromDraft,
  hydrateElectricBcDraft,
  normalizeElectricBcKind,
  type ElectricBcEditorDraft,
  type ElectricEnvelopeOption,
} from "./electricBcDraft";

export {
  buildElectricBcFromDraft,
  hydrateElectricBcDraft,
  type ElectricBcEditorDraft,
  type ElectricEnvelopeOption,
};

interface ElectricBcSummaryRow {
  readonly bc: ElectricBoundaryConditionIR;
  readonly index: number;
  readonly label: string;
  readonly summary: string;
  readonly kindLabel: string;
}

interface ElectricBcsRootDraft {
  readonly rows: readonly ElectricBcSummaryRow[];
}

/* ── Root Overview Panel (`physics.electric-bcs`) ── */

export function ElectricBoundaryConditionsInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [pendingDelete, setPendingDelete] = useState<ElectricBcSummaryRow | null>(null);

  const bcs = useMemo(() => extractSceneElectricBcs(scene.data), [scene.data]);
  const rows = useMemo<readonly ElectricBcSummaryRow[]>(
    () =>
      bcs.map((bc, index) => ({
        bc,
        index,
        label: electricBcDisplayLabel(bc, index),
        summary: formatElectricBcSummary(bc),
        kindLabel: ELECTRIC_BC_SHORT_LABELS[bc.kind],
      })),
    [bcs],
  );
  const baseline = useMemo<ElectricBcsRootDraft>(() => ({ rows }), [rows]);

  const openNewElectricBcDraft = useCallback(
    (
      kind: ElectricBoundaryConditionKind,
      selectNode: (next: Omit<Selection, "moduleSource">) => void,
    ) => {
      const nodeId = `model:physics:electric-bcs:draft:${kind}`;
      selectNode({
        kind: "physics.electric-bc",
        label: `New ${ELECTRIC_BC_SHORT_LABELS[kind]} BC`,
        nodeId,
        objectId: null,
        ref: {
          defaultKind: kind,
          draft: true,
          kind: "physics.electric-bc",
          nodeId,
          type: "electric-bc",
        },
      });
    },
    [],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    const { mergePatch } = buildDeleteElectricBcMergePatch(bcs, target.index);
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

  const spec = useMemo<InspectorSpec<ElectricBcsRootDraft>>(
    () => ({
      id: "physics.electric-bcs-root",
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
          { id: "electric-bcs", label: "Electric BCs" },
        ],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: Zap,
        title: () => "Electric Boundary Conditions",
        kindLabel: "Quasi-electrostatic / piezoelectric boundaries (scene.electric_bcs)",
        entityId: "model:physics:electric-bcs",
        statePill: (draft) => ({
          tone: draft.rows.length > 0 ? "ok" : "neutral",
          label: `${draft.rows.length} BCs`,
        }),
      },
      facts: (draft): readonly InspectorFact[] => [
        { id: "total", label: "Total BCs", value: String(draft.rows.length) },
        {
          id: "electrodes",
          label: "Grounded / Dirichlet / Floating",
          value: String(
            draft.rows.filter(
              (r) =>
                r.bc.kind === "grounded" ||
                r.bc.kind === "dirichlet_potential" ||
                r.bc.kind === "floating_electrode",
            ).length,
          ),
        },
        {
          id: "idt",
          label: "IDT voltage drives",
          value: String(draft.rows.filter((r) => r.bc.kind === "idt_voltage_drive").length),
        },
      ],
      sections: [
        {
          id: "electric-bcs-create",
          title: "Add electric boundary condition",
          icon: Plus,
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <div className="grid grid-cols-1 gap-1.5" data-slot="electric-bc-starters">
                  {ELECTRIC_BC_KINDS.map((kind) => (
                    <Button
                      key={kind}
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => openNewElectricBcDraft(kind, ctx.selectNode)}
                    >
                      <Plus aria-hidden="true" size={12} />
                      <span>{ELECTRIC_BC_KIND_LABELS[kind]}</span>
                    </Button>
                  ))}
                </div>
              ),
            },
          ],
        },
        {
          id: "electric-bcs-table",
          title: "Configured electric boundaries",
          icon: Zap,
          defaultOpen: true,
          emptyState: (d) =>
            d.rows.length === 0
              ? {
                  icon: Zap,
                  title: "No electric boundary conditions",
                  description:
                    "Attach grounded, open-circuit, Dirichlet potential, floating electrode, or IDT voltage boundaries to piezoelectric bodies.",
                }
              : null,
          rows: [
            {
              type: "table",
              wide: true,
              showWhen: (d) => d.rows.length > 0,
              rowKey: (rawRow) => String((rawRow as ElectricBcSummaryRow).index),
              rows: (d) => d.rows,
              onSelectRow: (rawRow, ctx) => {
                const row = rawRow as ElectricBcSummaryRow;
                const nodeId = `model:physics:electric-bcs:${row.index}`;
                ctx.selectNode({
                  kind: "physics.electric-bc",
                  label: row.label,
                  nodeId,
                  objectId:
                    row.bc.kind === "idt_voltage_drive" ? row.bc.object_id || null : null,
                  ref: {
                    electricBcIndex: row.index,
                    kind: "physics.electric-bc",
                    nodeId,
                    type: "electric-bc",
                  },
                });
              },
              columns: [
                {
                  id: "label",
                  header: "Boundary",
                  renderCell: (rawRow) => {
                    const row = rawRow as ElectricBcSummaryRow;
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
                  header: "Kind",
                  renderCell: (rawRow) => (
                    <Badge variant="secondary">
                      {(rawRow as ElectricBcSummaryRow).kindLabel}
                    </Badge>
                  ),
                },
                {
                  id: "actions",
                  header: "",
                  align: "right",
                  renderCell: (rawRow) => {
                    const row = rawRow as ElectricBcSummaryRow;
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
          "Select an electric boundary to edit surface electrodes, floating charge Q₀, or IDT voltage drive parameters",
      },
    }),
    [openNewElectricBcDraft],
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
              Delete electric BC &ldquo;{pendingDelete?.label ?? ""}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This removes the boundary entry from scene.electric_bcs.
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

/* ── Single Item / Draft Editor Panel (`physics.electric-bc`) ── */

export function ElectricBoundaryConditionInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);

  const bcs = useMemo(() => extractSceneElectricBcs(scene.data), [scene.data]);
  const ref = selection.ref?.type === "electric-bc" ? selection.ref : null;
  const isDraft = Boolean(ref?.draft) || Boolean(selection.nodeId?.includes(":draft"));
  const targetIndex =
    !isDraft && typeof ref?.electricBcIndex === "number" && ref.electricBcIndex >= 0
      ? ref.electricBcIndex
      : null;
  const existingBc = targetIndex !== null ? bcs[targetIndex] ?? null : null;

  const defaultPiezoObjectId = useMemo(() => {
    const piezoFirst = scene.data?.piezoelectric_modules?.[0];
    if (
      piezoFirst &&
      typeof piezoFirst === "object" &&
      typeof (piezoFirst as Record<string, unknown>).object_id === "string"
    ) {
      return String((piezoFirst as Record<string, unknown>).object_id).trim();
    }
    if (selection.objectId && (scene.data?.objects ?? []).some((o) => o.id === selection.objectId)) {
      return selection.objectId;
    }
    return scene.data?.objects?.[0]?.id ?? "";
  }, [scene.data?.objects, scene.data?.piezoelectric_modules, selection.objectId]);

  const defaultKind = normalizeElectricBcKind(ref?.defaultKind);

  const baseline = useMemo<ElectricBcEditorDraft>(() => {
    if (existingBc && targetIndex !== null) {
      return hydrateElectricBcDraft(existingBc, targetIndex, false);
    }
    return hydrateElectricBcDraft(
      defaultElectricBc(defaultKind, bcs, defaultPiezoObjectId),
      null,
      true,
    );
  }, [bcs, defaultKind, defaultPiezoObjectId, existingBc, targetIndex]);

  const objectChoices = useMemo(
    () =>
      (scene.data?.objects ?? [])
        .filter((o) => Boolean(o?.id))
        .map((obj) => ({
          id: obj.id,
          label: obj.name && obj.name !== obj.id ? `${obj.name} (${obj.id})` : obj.id,
        })),
    [scene.data?.objects],
  );

  const objectOptions = useMemo(() => {
    if (objectChoices.length === 0) {
      return [{ value: "", label: "No objects in scene" }];
    }
    return objectChoices.map((obj) => ({ value: obj.id, label: obj.label }));
  }, [objectChoices]);

  const validateDraft = useCallback(
    (draft: ElectricBcEditorDraft): string | null => {
      const candidate = buildElectricBcFromDraft(draft);
      const ctx = buildElectricBcValidationContext(
        scene.data,
        draft.isNew ? null : draft.index,
      );
      return validateElectricBc(candidate, ctx);
    },
    [scene.data],
  );

  const handleDelete = useCallback(async () => {
    if (targetIndex === null) return;
    setConfirmDeleteOpen(false);
    const { mergePatch } = buildDeleteElectricBcMergePatch(bcs, targetIndex);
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
      buildRootSelection("physics.electric-bcs", "model:physics:electric-bcs", "Electric BCs"),
      "inspector",
    );
  }, [bcs, kernel.api.model, kernel.resources, kernel.selection, scene.data?.revision, targetIndex]);

  const spec = useMemo<InspectorSpec<ElectricBcEditorDraft>>(
    () => ({
      id: "physics.electric-bc-item",
      header: {
        breadcrumbs: [
          {
            id: "session",
            label: "Session Model",
            selection: buildRootSelection("session.root", "model:session", "Session Model"),
          },
          {
            id: "electric-bcs",
            label: "Electric BCs",
            selection: buildRootSelection(
              "physics.electric-bcs",
              "model:physics:electric-bcs",
              "Electric BCs",
            ),
          },
          { id: "item", label: existingBc ? ELECTRIC_BC_SHORT_LABELS[existingBc.kind] : "New BC" },
        ],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: Zap,
        title: (d) =>
          d.isNew
            ? `New ${ELECTRIC_BC_SHORT_LABELS[d.kind]} BC`
            : electricBcDisplayLabel(buildElectricBcFromDraft(d), d.index ?? 0),
        kindLabel: "scene.electric_bcs[] · ElectricBoundaryConditionIR",
        entityId: targetIndex !== null ? `electric_bcs[${targetIndex}]` : "draft",
        statePill: (d) => ({
          tone: validateDraft(d) ? "err" : d.isNew ? "info" : "ok",
          label: validateDraft(d) ? "Invalid" : d.isNew ? "New draft" : "Configured",
        }),
        actions:
          !isDraft && targetIndex !== null
            ? [
                {
                  id: "delete-electric-bc",
                  label: "Delete BC",
                  icon: Trash2,
                  destructive: true,
                  onClick: () => setConfirmDeleteOpen(true),
                },
              ]
            : undefined,
      },
      facts: (d): readonly InspectorFact[] => [
        { id: "kind", label: "Kind", value: ELECTRIC_BC_SHORT_LABELS[d.kind] },
        { id: "surface", label: "Surface", value: d.surface || "—" },
        {
          id: "drive",
          label:
            d.kind === "floating_electrode"
              ? "Charge Q₀"
              : d.kind === "idt_voltage_drive"
                ? "Drive"
                : "Potential",
          value:
            d.kind === "open_circuit"
              ? "D · n = 0"
              : d.kind === "grounded"
                ? "0 V"
                : d.kind === "floating_electrode"
                  ? `${d.totalChargeC.toExponential(2)} C`
                  : d.kind === "dirichlet_potential"
                    ? `${d.voltageV} V`
                    : `${d.voltageAmplitudeV} V · ${(d.frequencyHz / 1e9).toFixed(2)} GHz`,
        },
      ],
      notices: (d): readonly InspectorNotice<ElectricBcEditorDraft>[] => {
        const err = validateDraft(d);
        return err ? [{ id: "electric-bc-validation", tone: "err", text: err }] : [];
      },
      sections: [
        {
          id: "electric-bc-identity",
          title: "Boundary type & surface",
          icon: Zap,
          defaultOpen: true,
          rows: [
            {
              key: "kind",
              type: "select",
              label: "Boundary kind",
              options: ELECTRIC_BC_KINDS.map((k) => ({
                value: k,
                label: ELECTRIC_BC_KIND_LABELS[k],
              })),
            },
            {
              key: "electrodeId",
              type: "text",
              mono: true,
              label: "Electrode ID",
              placeholder: "electrode_top",
              showWhen: (d) => d.kind === "floating_electrode",
            },
            {
              key: "driveId",
              type: "text",
              mono: true,
              label: "IDT drive ID",
              placeholder: "idt_tx",
              showWhen: (d) => d.kind === "idt_voltage_drive",
            },
            {
              key: "objectId",
              type: "select",
              label: "Target piezoelectric object",
              showWhen: (d) => d.kind === "idt_voltage_drive",
              options: objectOptions,
            },
            {
              key: "surface",
              type: "text",
              mono: true,
              label: "Surface selector",
              placeholder: "z+, z-, piezo:z+, all",
            },
            {
              type: "custom",
              wide: true,
              label: "Quick face selector",
              render: (ctx) => {
                const ownerPrefix =
                  ctx.draft.kind !== "idt_voltage_drive" && ctx.draft.surface.includes(":")
                    ? `${ctx.draft.surface.split(":")[0]?.trim()}:`
                    : ctx.draft.kind !== "idt_voltage_drive" && defaultPiezoObjectId
                      ? `${defaultPiezoObjectId}:`
                      : "";
                return (
                  <div className="flex flex-wrap gap-1 text-xs">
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
                );
              },
            },
          ],
        },
        {
          id: "electric-bc-dirichlet",
          title: "Dirichlet potential parameters",
          icon: Zap,
          defaultOpen: true,
          showWhen: (d) => d.kind === "dirichlet_potential",
          rows: [
            {
              key: "voltageV",
              type: "quantity",
              label: "Prescribed potential",
              symbol: <>V</>,
              units: VOLTAGE_UNITS,
              defaultDisplayUnit: "V",
            },
            {
              key: "usePhasor",
              type: "switch",
              label: "Complex harmonic phasor (FrequencyResponse)",
            },
            {
              key: "phasorReV",
              type: "quantity",
              label: "Phasor Re(Ṽ)",
              units: VOLTAGE_UNITS,
              defaultDisplayUnit: "V",
              showWhen: (d) => d.usePhasor,
            },
            {
              key: "phasorImV",
              type: "quantity",
              label: "Phasor Im(Ṽ)",
              units: VOLTAGE_UNITS,
              defaultDisplayUnit: "V",
              showWhen: (d) => d.usePhasor,
            },
          ],
        },
        {
          id: "electric-bc-floating",
          title: "Floating electrode charge constraint",
          icon: Zap,
          defaultOpen: true,
          showWhen: (d) => d.kind === "floating_electrode",
          rows: [
            {
              key: "totalChargeC",
              type: "number",
              label: "Total free electrode charge Q₀ [C]",
              step: 1e-15,
            },
          ],
        },
        {
          id: "electric-bc-idt-geometry",
          title: "IDT electrode geometry & voltage drive",
          icon: Radio,
          defaultOpen: true,
          showWhen: (d) => d.kind === "idt_voltage_drive",
          rows: [
            {
              key: "centerM",
              type: "vector3",
              label: "Transducer center",
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
            },
            {
              key: "direction",
              type: "vector3",
              label: "SAW propagation axis",
            },
            {
              key: "pitchM",
              type: "quantity",
              label: "Spatial wavelength / pitch Λ",
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
            },
            {
              key: "fingerPairs",
              type: "number",
              integer: true,
              min: 1,
              label: "Finger pairs N_p",
            },
            {
              key: "metallizationRatio",
              type: "number",
              min: 0.01,
              max: 0.99,
              step: 0.05,
              label: "Metallization ratio η ∈ (0, 1)",
            },
            {
              key: "apertureM",
              type: "quantity",
              label: "Transverse aperture W",
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
            },
            {
              key: "voltageAmplitudeV",
              type: "quantity",
              label: "Peak voltage amplitude",
              symbol: <>V</>,
              units: VOLTAGE_UNITS,
              defaultDisplayUnit: "V",
            },
            {
              key: "bipolar",
              type: "switch",
              label: "Bipolar alternating fingers (+V/2, −V/2)",
            },
            {
              key: "frequencyHz",
              type: "quantity",
              label: "Carrier frequency f",
              units: FREQUENCY_UNITS,
              defaultDisplayUnit: "GHz",
              min: 0,
            },
            {
              key: "phaseRad",
              type: "quantity",
              label: "Carrier phase φ₀",
              units: ANGLE_UNITS,
              defaultDisplayUnit: "rad",
            },
            {
              key: "usePhasor",
              type: "switch",
              label: "Complex harmonic voltage phasor (FrequencyResponse)",
            },
            {
              key: "phasorReV",
              type: "quantity",
              label: "Phasor Re(Ṽ)",
              units: VOLTAGE_UNITS,
              defaultDisplayUnit: "V",
              showWhen: (d) => d.usePhasor,
            },
            {
              key: "phasorImV",
              type: "quantity",
              label: "Phasor Im(Ṽ)",
              units: VOLTAGE_UNITS,
              defaultDisplayUnit: "V",
              showWhen: (d) => d.usePhasor,
            },
          ],
        },
        {
          id: "electric-bc-envelope",
          title: "Optional time envelope",
          icon: Radio,
          defaultOpen: false,
          showWhen: (d) => d.kind === "dirichlet_potential" || d.kind === "idt_voltage_drive",
          rows: [
            {
              key: "envelopeKind",
              type: "select",
              label: "Envelope modulation",
              options: [
                { value: "none", label: "None (CW / static)" },
                { value: "constant", label: "Constant scale" },
                { value: "sinusoidal", label: "Sinusoidal carrier" },
                { value: "pulse", label: "Rectangular pulse window" },
                { value: "sinc", label: "Broadband sinc pulse" },
                { value: "piecewise_linear", label: "Piecewise linear samples" },
                { value: "tabulated", label: "Tabulated waveform" },
                { value: "preserved", label: "Preserved custom envelope", disabled: true },
              ],
            },
            {
              type: "custom",
              label: "Envelope samples",
              wide: true,
              showWhen: (d) => d.envelopeKind === "piecewise_linear" || d.envelopeKind === "tabulated",
              render: (ctx) => <SampleEnvelopeFields draft={ctx.draft}
                onEdit={(key, next) => ctx.setField(key, next)} />,
            },
            {
              key: "envelopeValue",
              type: "number",
              label: "Constant value",
              showWhen: (d) => d.envelopeKind === "constant",
            },
            {
              key: "envelopeAmplitude",
              type: "number",
              label: "Envelope amplitude",
              showWhen: (d) =>
                d.envelopeKind === "sinusoidal" ||
                d.envelopeKind === "pulse" ||
                d.envelopeKind === "sinc",
            },
            {
              key: "envelopeFrequencyHz",
              type: "quantity",
              label: "Modulation frequency",
              units: FREQUENCY_UNITS,
              defaultDisplayUnit: "GHz",
              min: 0,
              showWhen: (d) => d.envelopeKind === "sinusoidal",
            },
            {
              key: "envelopePhaseRad",
              type: "quantity",
              label: "Modulation phase",
              units: ANGLE_UNITS,
              defaultDisplayUnit: "rad",
              showWhen: (d) => d.envelopeKind === "sinusoidal",
            },
            {
              key: "envelopeTOnS",
              type: "quantity",
              label: "Pulse turn-on t_on",
              units: TIME_UNITS,
              defaultDisplayUnit: "ns",
              showWhen: (d) => d.envelopeKind === "pulse",
            },
            {
              key: "envelopeTOffS",
              type: "quantity",
              label: "Pulse turn-off t_off",
              units: TIME_UNITS,
              defaultDisplayUnit: "ns",
              showWhen: (d) => d.envelopeKind === "pulse",
            },
            {
              key: "envelopeCenterS",
              type: "quantity",
              label: "Sinc center t₀",
              units: TIME_UNITS,
              defaultDisplayUnit: "ns",
              showWhen: (d) => d.envelopeKind === "sinc",
            },
            {
              key: "envelopeBandwidthHz",
              type: "quantity",
              label: "Sinc bandwidth Δf",
              units: FREQUENCY_UNITS,
              defaultDisplayUnit: "GHz",
              min: 0,
              minExclusive: true,
              showWhen: (d) => d.envelopeKind === "sinc",
            },
            {
              key: "envelopeOffset",
              type: "number",
              label: "DC offset",
              showWhen: (d) => d.envelopeKind === "sinusoidal" || d.envelopeKind === "sinc",
            },
          ],
        },
      ],
      commitBar: {
        mode: "staged",
        allowCleanApply: isDraft,
        applyLabel: isDraft ? "Create Electric BC" : "Apply Electric BC",
        cleanMessage: () => "Electric boundary condition matches scene.electric_bcs",
        lockReason: (d) => validateDraft(d),
        onApply: async (draft) => {
          const err = validateDraft(draft);
          if (err) return false;
          const candidate = buildElectricBcFromDraft(draft);
          const { mergePatch, nextIndex } = buildUpsertElectricBcMergePatch(
            bcs,
            candidate,
            draft.isNew ? null : draft.index,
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
          const nodeId = `model:physics:electric-bcs:${nextIndex}`;
          kernel.selection.set(
            {
              kind: "physics.electric-bc",
              label: electricBcDisplayLabel(candidate, nextIndex),
              nodeId,
              objectId:
                candidate.kind === "idt_voltage_drive" ? candidate.object_id || null : null,
              ref: {
                electricBcIndex: nextIndex,
                kind: "physics.electric-bc",
                nodeId,
                type: "electric-bc",
              },
            },
            "inspector",
          );
          return true;
        },
      },
    }),
    [
      bcs,
      defaultPiezoObjectId,
      existingBc,
      isDraft,
      kernel.api.model,
      kernel.resources,
      kernel.selection,
      objectOptions,
      scene.data?.revision,
      targetIndex,
      validateDraft,
    ],
  );

  return (
    <SpecInspectorHost baseline={baseline} selection={selection} spec={spec}>
      <AlertDialog open={confirmDeleteOpen} onOpenChange={setConfirmDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete electric boundary condition?</AlertDialogTitle>
            <AlertDialogDescription>
              This removes electric_bcs[{targetIndex ?? 0}] from the scene.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleDelete()}>Delete BC</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}
