"use client";

import { SampleEnvelopeFields } from "./SampleEnvelopeFields";
import { Plus, Radio, Trash2, Waves } from "lucide-react";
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
  ACOUSTIC_DRIVE_KIND_LABELS,
  ACOUSTIC_DRIVE_KINDS,
  ACOUSTIC_DRIVE_SHORT_LABELS,
  buildDeleteAcousticDriveMergePatch,
  buildMechanicsValidationContext,
  buildUpsertAcousticDriveMergePatch,
  defaultAcousticDrive,
  extractSceneAcousticDrives,
  formatAcousticDriveSummary,
  MECHANICAL_FACE_OPTIONS,
  validateAcousticDrive,
  type AcousticDriveIR,
  type AcousticDriveKind,
} from "@/shared/domain/physics/mechanicsAuthoring";
import {
  buildAcousticDriveFromDraft,
  hydrateAcousticDriveDraft,
  normalizeAcousticDriveKind,
  type AcousticDriveEditorDraft,
  type AcousticEnvelopeOption,
} from "./acousticDriveDraft";

export {
  buildAcousticDriveFromDraft,
  hydrateAcousticDriveDraft,
  type AcousticDriveEditorDraft,
  type AcousticEnvelopeOption,
};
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
  ELASTIC_MODULUS_UNITS,
  FREQUENCY_UNITS,
  LENGTH_UNITS,
  SpecInspectorHost,
  TIME_UNITS,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorFact, InspectorNotice, InspectorSpec } from "../../../template";

interface AcousticDriveSummaryRow {
  readonly drive: AcousticDriveIR;
  readonly driveId: string;
  readonly objectId: string;
  readonly summary: string;
  readonly kindLabel: string;
}

interface AcousticDrivesRootDraft {
  readonly rows: readonly AcousticDriveSummaryRow[];
}

/* ── Root Overview Panel (`physics.acoustic-drives`) ── */

export function AcousticDrivesInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [pendingDelete, setPendingDelete] = useState<AcousticDriveSummaryRow | null>(null);

  const drives = useMemo(() => extractSceneAcousticDrives(scene.data), [scene.data]);
  const rows = useMemo<readonly AcousticDriveSummaryRow[]>(
    () =>
      drives.map((drive) => ({
        drive,
        driveId: drive.drive_id,
        objectId: drive.object_id,
        summary: formatAcousticDriveSummary(drive),
        kindLabel: ACOUSTIC_DRIVE_SHORT_LABELS[drive.kind],
      })),
    [drives],
  );
  const baseline = useMemo<AcousticDrivesRootDraft>(() => ({ rows }), [rows]);

  const openNewDriveDraft = useCallback(
    (
      kind: AcousticDriveKind,
      selectNode: (next: Omit<Selection, "moduleSource">) => void,
    ) => {
      const nodeId = `model:physics:acoustic-drives:draft:${kind}`;
      selectNode({
        kind: "physics.acoustic-drive",
        label: `New ${ACOUSTIC_DRIVE_SHORT_LABELS[kind]} drive`,
        nodeId,
        objectId: null,
        ref: {
          defaultKind: kind,
          draft: true,
          kind: "physics.acoustic-drive",
          nodeId,
          type: "acoustic-drive",
        },
      });
    },
    [],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    setPendingDelete(null);
    const { mergePatch } = buildDeleteAcousticDriveMergePatch(drives, target.driveId);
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
  }, [drives, kernel.api.model, kernel.resources, pendingDelete, scene.data?.revision]);

  const spec = useMemo<InspectorSpec<AcousticDrivesRootDraft>>(
    () => ({
      id: "physics.acoustic-drives-root",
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
          { id: "acoustic-drives", label: "Acoustic Drives" },
        ],
        searchable: false,
      },
      identity: {
        domain: "physics",
        icon: Waves,
        title: () => "Acoustic & Optoacoustic Drives",
        kindLabel: "External surface acoustic excitations (scene.acoustic_drives)",
        entityId: "model:physics:acoustic-drives",
        statePill: (draft) => ({
          tone: draft.rows.length > 0 ? "ok" : "neutral",
          label: `${draft.rows.length} drives`,
        }),
      },
      facts: (draft): readonly InspectorFact[] => [
        { id: "total", label: "Total drives", value: String(draft.rows.length) },
        {
          id: "idt",
          label: "IDT SAW",
          value: String(
            draft.rows.filter((r) => r.drive.kind === "idt_surface_traction").length,
          ),
        },
        {
          id: "laser",
          label: "Picosecond laser",
          value: String(
            draft.rows.filter((r) => r.drive.kind === "picosecond_laser_strain").length,
          ),
        },
      ],
      sections: [
        {
          id: "acoustic-drives-create",
          title: "Add acoustic drive",
          icon: Plus,
          defaultOpen: true,
          rows: [
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <div className="grid grid-cols-1 gap-1.5" data-slot="acoustic-drive-starters">
                  {ACOUSTIC_DRIVE_KINDS.map((kind) => (
                    <Button
                      key={kind}
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => openNewDriveDraft(kind, ctx.selectNode)}
                    >
                      <Plus aria-hidden="true" size={12} />
                      <span>{ACOUSTIC_DRIVE_KIND_LABELS[kind]}</span>
                    </Button>
                  ))}
                </div>
              ),
            },
          ],
        },
        {
          id: "acoustic-drives-table",
          title: "Configured acoustic drives",
          icon: Waves,
          defaultOpen: true,
          emptyState: (d) =>
            d.rows.length === 0
              ? {
                  icon: Waves,
                  title: "No acoustic drives configured",
                  description:
                    "Create an IDT surface acoustic wave transducer, ultrafast picosecond laser strain pulse, or frequency-domain harmonic traction phasor.",
                }
              : null,
          rows: [
            {
              type: "table",
              wide: true,
              showWhen: (d) => d.rows.length > 0,
              rowKey: (rawRow) => (rawRow as AcousticDriveSummaryRow).driveId,
              rows: (d) => d.rows,
              onSelectRow: (rawRow, ctx) => {
                const row = rawRow as AcousticDriveSummaryRow;
                const nodeId = `model:physics:acoustic-drives:${row.driveId}`;
                ctx.selectNode({
                  kind: "physics.acoustic-drive",
                  label: row.driveId,
                  nodeId,
                  objectId: row.objectId || null,
                  ref: {
                    acousticDriveId: row.driveId,
                    kind: "physics.acoustic-drive",
                    nodeId,
                    type: "acoustic-drive",
                  },
                });
              },
              columns: [
                {
                  id: "label",
                  header: "Drive",
                  renderCell: (rawRow) => {
                    const row = rawRow as AcousticDriveSummaryRow;
                    return (
                      <div className="flex flex-col">
                        <span className="font-medium text-[var(--fm-text)]">{row.driveId}</span>
                        <span className="text-xs text-[var(--fm-text-muted)]">{row.summary}</span>
                      </div>
                    );
                  },
                },
                {
                  id: "kind",
                  header: "Family",
                  renderCell: (rawRow) => (
                    <Badge variant="secondary">
                      {(rawRow as AcousticDriveSummaryRow).kindLabel}
                    </Badge>
                  ),
                },
                {
                  id: "actions",
                  header: "",
                  align: "right",
                  renderCell: (rawRow) => {
                    const row = rawRow as AcousticDriveSummaryRow;
                    return (
                      <Button
                        aria-label={`Delete ${row.driveId}`}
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
          "Select an acoustic drive to edit its transducer geometry, waveform envelope, or harmonic phasor",
      },
    }),
    [openNewDriveDraft],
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
              Delete acoustic drive &ldquo;{pendingDelete?.driveId ?? ""}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This removes the acoustic drive from scene.acoustic_drives.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleConfirmDelete()}>
              Delete drive
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}

/* ── Single Item / Draft Editor Panel (`physics.acoustic-drive`) ── */

export function AcousticDriveInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const scene = useSceneResource();
  const [confirmDeleteOpen, setConfirmDeleteOpen] = useState(false);

  const drives = useMemo(() => extractSceneAcousticDrives(scene.data), [scene.data]);
  const ref = selection.ref?.type === "acoustic-drive" ? selection.ref : null;
  const isDraft =
    Boolean(ref?.draft) || Boolean(selection.nodeId?.includes(":draft"));
  const targetId = !isDraft ? ref?.acousticDriveId : undefined;
  const existingDrive = targetId
    ? drives.find((d) => d.drive_id === targetId) ?? null
    : null;

  const defaultObjectId = useMemo(() => {
    if (selection.objectId && (scene.data?.objects ?? []).some((o) => o.id === selection.objectId)) {
      return selection.objectId;
    }
    const elObj = scene.data?.elasticity_modules?.[0];
    if (elObj && typeof elObj.object_id === "string" && elObj.object_id.trim()) {
      return elObj.object_id.trim();
    }
    return scene.data?.objects?.[0]?.id ?? "";
  }, [scene.data?.elasticity_modules, scene.data?.objects, selection.objectId]);

  const defaultKind = normalizeAcousticDriveKind(ref?.defaultKind);

  const baseline = useMemo<AcousticDriveEditorDraft>(() => {
    if (existingDrive) {
      return hydrateAcousticDriveDraft(existingDrive, false);
    }
    return hydrateAcousticDriveDraft(
      defaultAcousticDrive(defaultKind, drives, defaultObjectId),
      true,
    );
  }, [defaultKind, defaultObjectId, drives, existingDrive]);

  const objectOptions = useMemo(() => {
    const objs = (scene.data?.objects ?? []).filter((o) => Boolean(o?.id));
    if (objs.length === 0) {
      return [{ value: "", label: "No objects in scene" }];
    }
    return objs.map((obj) => ({
      value: obj.id,
      label: obj.name && obj.name !== obj.id ? `${obj.name} (${obj.id})` : obj.id,
    }));
  }, [scene.data?.objects]);

  const validateDraft = useCallback(
    (draft: AcousticDriveEditorDraft): string | null => {
      const candidate = buildAcousticDriveFromDraft(draft);
      const ctx = buildMechanicsValidationContext(scene.data, {
        existingDrives: drives,
        editingDriveId: draft.isNew ? null : draft.previousDriveId,
      });
      return validateAcousticDrive(candidate, ctx);
    },
    [drives, scene.data],
  );

  const handleDelete = useCallback(async () => {
    if (!existingDrive) return;
    setConfirmDeleteOpen(false);
    const { mergePatch } = buildDeleteAcousticDriveMergePatch(drives, existingDrive.drive_id);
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
        "physics.acoustic-drives",
        "model:physics:acoustic-drives",
        "Acoustic Drives",
      ),
      "inspector",
    );
  }, [
    drives,
    existingDrive,
    kernel.api.model,
    kernel.resources,
    kernel.selection,
    scene.data?.revision,
  ]);

  const spec = useMemo<InspectorSpec<AcousticDriveEditorDraft>>(
    () => ({
      id: "physics.acoustic-drive",
      header: {
        breadcrumbs: [
          {
            id: "session",
            label: "Session Model",
            selection: buildRootSelection("session.root", "model:session", "Session Model"),
          },
          {
            id: "acoustic-drives",
            label: "Acoustic Drives",
            selection: buildRootSelection(
              "physics.acoustic-drives",
              "model:physics:acoustic-drives",
              "Acoustic Drives",
            ),
          },
          {
            id: "item",
            label: baseline.isNew ? "New Drive" : baseline.driveId,
          },
        ],
        actions: !baseline.isNew
          ? [
              {
                id: "delete-acoustic-drive",
                label: "Delete Drive",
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
        icon: Radio,
        title: (d) =>
          d.isNew ? `New ${ACOUSTIC_DRIVE_SHORT_LABELS[d.kind]} Drive` : d.driveId || "Acoustic Drive",
        kindLabel: "Acoustic / optoacoustic drive (scene.acoustic_drives)",
        entityId: selection.nodeId ?? "model:physics:acoustic-drives:draft",
        statePill: (d) => ({
          tone: validateDraft(d) ? "err" : d.isNew ? "info" : "ok",
          label: validateDraft(d) ? "Invalid" : d.isNew ? "Draft" : "Active",
        }),
      },
      facts: (d): readonly InspectorFact[] => [
        { id: "family", label: "Family", value: ACOUSTIC_DRIVE_SHORT_LABELS[d.kind] },
        {
          id: "target",
          label: "Target",
          value: d.objectId ? `${d.objectId}:${d.surface}` : "Unassigned",
        },
      ],
      notices: (d): readonly InspectorNotice<AcousticDriveEditorDraft>[] => {
        const err = validateDraft(d);
        return err
          ? [{ id: "drive-validation", tone: "err", title: "Validation error", text: err }]
          : [];
      },
      sections: [
        {
          id: "acoustic-drive-identity",
          title: "Target & excitation family",
          icon: Waves,
          defaultOpen: true,
          rows: [
            {
              key: "kind",
              type: "select",
              label: "Drive type",
              options: ACOUSTIC_DRIVE_KINDS.map((kind) => ({
                value: kind,
                label: ACOUSTIC_DRIVE_KIND_LABELS[kind],
              })),
            },
            {
              key: "driveId",
              type: "text",
              mono: true,
              label: "Drive ID (drive_id)",
              placeholder: "idt-drive-1",
            },
            {
              key: "objectId",
              type: "select",
              label: "Target object (object_id)",
              options: objectOptions,
            },
            {
              key: "surface",
              type: "select",
              label: "Driven surface face",
              options: MECHANICAL_FACE_OPTIONS,
            },
          ],
        },
        {
          id: "acoustic-drive-idt",
          title: "IDT surface traction parameters",
          icon: Radio,
          defaultOpen: true,
          showWhen: (d) => d.kind === "idt_surface_traction",
          rows: [
            {
              key: "frequencyHz",
              type: "quantity",
              label: "Drive frequency",
              symbol: <>f</>,
              units: FREQUENCY_UNITS,
              defaultDisplayUnit: "GHz",
              min: 0,
            },
            {
              key: "phaseRad",
              type: "quantity",
              label: "Carrier phase",
              symbol: <>φ</>,
              units: ANGLE_UNITS,
              defaultDisplayUnit: "deg",
            },
            {
              key: "pitchM",
              type: "quantity",
              label: "Finger pitch",
              symbol: <>p</>,
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
            },
            {
              key: "fingerPairs",
              type: "number",
              label: "Finger pairs (integer ≥ 1)",
              min: 1,
              step: 1,
            },
            {
              key: "metallizationRatio",
              type: "number",
              label: "Metallization ratio η ∈ (0, 1)",
              min: 0.01,
              max: 0.99,
              step: 0.05,
            },
            {
              key: "apertureM",
              type: "quantity",
              label: "Acoustic aperture",
              symbol: <>W</>,
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
            },
            {
              key: "centerM",
              type: "vector3",
              label: "Transducer center [m]",
            },
            {
              key: "direction",
              type: "vector3",
              label: "Propagation direction k̂",
            },
            {
              key: "tractionAmplitudePa",
              type: "vector3",
              label: "Traction amplitude [Pa]",
            },
            {
              key: "envelopeKind",
              type: "select",
              label: "Time envelope",
              options: [
                { value: "none", label: "Continuous wave (no envelope)" },
                { value: "constant", label: "Constant scale" },
                { value: "pulse", label: "Rectangular pulse (t_on .. t_off)" },
                { value: "sinusoidal", label: "Sinusoidal modulation" },
                { value: "sinc", label: "Broadband sinc pulse" },
                { value: "piecewise_linear", label: "Piecewise linear samples" },
                { value: "tabulated", label: "Tabulated waveform" },
                ...(baseline.preservedEnvelope
                  ? [
                      {
                        value: "preserved",
                        label: `Preserved (${baseline.preservedEnvelope.kind})`,
                      },
                    ]
                  : []),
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
              label: "Constant scale value",
              showWhen: (d) => d.envelopeKind === "constant",
            },
            {
              key: "envelopeAmplitude",
              type: "number",
              label: "Envelope amplitude",
              showWhen: (d) =>
                d.envelopeKind === "pulse" ||
                d.envelopeKind === "sinusoidal" ||
                d.envelopeKind === "sinc",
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
              defaultDisplayUnit: "deg",
              showWhen: (d) => d.envelopeKind === "sinusoidal",
            },
            {
              key: "envelopeCenterS",
              type: "quantity",
              label: "Sinc center time t_0",
              units: TIME_UNITS,
              defaultDisplayUnit: "ns",
              showWhen: (d) => d.envelopeKind === "sinc",
            },
            {
              key: "envelopeBandwidthHz",
              type: "quantity",
              label: "Sinc cutoff bandwidth",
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
        {
          id: "acoustic-drive-laser",
          title: "Picosecond laser thermoelastic strain",
          icon: Waves,
          defaultOpen: true,
          showWhen: (d) => d.kind === "picosecond_laser_strain",
          rows: [
            {
              key: "sigmaPeakPa",
              type: "quantity",
              label: "Peak thermoelastic stress",
              symbol: (
                <>
                  σ<sub>0</sub>
                </>
              ),
              units: ELASTIC_MODULUS_UNITS,
              defaultDisplayUnit: "MPa",
            },
            {
              key: "absorptionDepthM",
              type: "quantity",
              label: "Optical penetration depth",
              symbol: <>ζ</>,
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
            },
            {
              key: "t0S",
              type: "quantity",
              label: "Pulse arrival time",
              symbol: (
                <>
                  t<sub>0</sub>
                </>
              ),
              units: TIME_UNITS,
              defaultDisplayUnit: "ps",
            },
            {
              key: "tauRiseS",
              type: "quantity",
              label: "Rise time",
              symbol: (
                <>
                  τ<sub>rise</sub>
                </>
              ),
              units: TIME_UNITS,
              defaultDisplayUnit: "ps",
              min: 0,
              minExclusive: true,
            },
            {
              key: "tauCoolS",
              type: "quantity",
              label: "Thermal cooling time",
              symbol: (
                <>
                  τ<sub>cool</sub>
                </>
              ),
              units: TIME_UNITS,
              defaultDisplayUnit: "ps",
              min: 0,
              minExclusive: true,
            },
            {
              key: "hasSpotRadius",
              type: "switch",
              label: "Gaussian lateral beam spot profile",
            },
            {
              key: "spotRadiusM",
              type: "quantity",
              label: "Gaussian spot radius",
              symbol: (
                <>
                  r<sub>0</sub>
                </>
              ),
              units: LENGTH_UNITS,
              defaultDisplayUnit: "nm",
              min: 0,
              minExclusive: true,
              showWhen: (d) => d.hasSpotRadius,
            },
          ],
        },
        {
          id: "acoustic-drive-harmonic",
          title: "Harmonic surface traction phasor",
          icon: Waves,
          defaultOpen: true,
          showWhen: (d) => d.kind === "harmonic_surface_traction",
          rows: [
            {
              key: "phasorRePa",
              type: "vector3",
              label: "Real part Re(t) [Pa]",
            },
            {
              key: "phasorImPa",
              type: "vector3",
              label: "Imaginary part Im(t) [Pa]",
            },
          ],
        },
      ],
      commitBar: {
        mode: "staged",
        applyLabel: baseline.isNew ? "Add Acoustic Drive" : "Apply",
        allowCleanApply: baseline.isNew,
        lockReason: (d) => validateDraft(d),
        onApply: async (draft) => {
          const err = validateDraft(draft);
          if (err) throw new Error(err);
          const built = buildAcousticDriveFromDraft(draft);
          const { mergePatch } = buildUpsertAcousticDriveMergePatch(
            drives,
            built,
            draft.isNew ? null : draft.previousDriveId,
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
          const nodeId = `model:physics:acoustic-drives:${built.drive_id}`;
          kernel.selection.set(
            {
              kind: "physics.acoustic-drive",
              label: built.drive_id,
              nodeId,
              objectId: built.object_id || null,
              ref: {
                acousticDriveId: built.drive_id,
                kind: "physics.acoustic-drive",
                nodeId,
                type: "acoustic-drive",
              },
            },
            "inspector",
          );
        },
      },
    }),
    [
      baseline,
      drives,
      kernel.api.model,
      kernel.resources,
      kernel.selection,
      objectOptions,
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
            <AlertDialogTitle>
              Delete acoustic drive &ldquo;{existingDrive?.drive_id ?? ""}&rdquo;?
            </AlertDialogTitle>
            <AlertDialogDescription>
              This removes this acoustic drive from scene.acoustic_drives.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleDelete()}>
              Delete drive
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SpecInspectorHost>
  );
}
