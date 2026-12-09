"use client";

import { FileCode2, RefreshCw, type LucideIcon } from "lucide-react";
import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import {
  MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
  MODEL_EXTERNAL_CIRCUITS_PATH,
  MODEL_INTERFACIAL_ANISOTROPIES_PATH,
  MODEL_PHYSICS_GRAPH_PATH,
  MODEL_TUNNEL_BARRIERS_PATH,
} from "@/kernel/api/apiPaths";
import type {
  MtjAuthoringCapabilityMap,
  MtjValidationCandidate,
  MtjValidationResponse,
  SceneResource,
} from "@/kernel/api/apiTypes";
import { ControlRoomApiError } from "@/kernel/api/ControlRoomApi";
import type { ResourceKey } from "@/kernel/resources/resourceTypes";
import { useValidateMtjCandidate } from "@/kernel/resources/mtjAuthoringResources";
import { usePhysicsGraphResource } from "@/kernel/resources/physicsGraphResources";
import {
  sessionRequestScopeKey,
  type SessionResourceIdentity,
} from "@/kernel/resources/sessionResourceIdentity";
import {
  useSessionResourceIdentity,
  useSessionStatusSelector,
} from "@/kernel/resources/useSessionStatus";
import { useKernel } from "@/kernel/KernelContext";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { selectionForPhysicsGraphModule } from "@/modules/explorer/public";
import {
  getMtjAuthoringCapability,
  type EvaluatedMtjCapability,
  type MtjCapabilityKey,
} from "@/shared/domain/physics/mtjAuthoringCapabilities";
import {
  isUnsupportedMtjRecord,
  type MtjAuthoringFamily,
} from "@/shared/domain/physics/mtjRecognition";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

import {
  useInspectorSpecController,
  type InspectorBreadcrumbItem,
  type InspectorNotice,
  type InspectorSpec,
} from "../../template";
import {
  executeAuthoringHistoryCommit,
  ReadOnlyOpaqueInspector,
  ResourceSwitcherBar,
  TransportTemplateRenderer,
  useAuthoringSceneData,
  type ResourceSwitcherOption,
} from "../transport/transportShared";
import { resolveMtjAccessibleFieldError } from "./MtjAuthoringInspectorModel";

export const MTJ_VALIDATION_VERSION = "mtj-authoring-validation.v1";

export const MTJ_RESOURCE_PATHS = {
  tunnel_barrier: [MODEL_TUNNEL_BARRIERS_PATH, MODEL_PHYSICS_GRAPH_PATH] as readonly ResourceKey[],
  exchange_bias: [MODEL_EXCHANGE_BIAS_INTERFACES_PATH, MODEL_PHYSICS_GRAPH_PATH] as readonly ResourceKey[],
  interfacial_anisotropy: [MODEL_INTERFACIAL_ANISOTROPIES_PATH, MODEL_PHYSICS_GRAPH_PATH] as readonly ResourceKey[],
  external_circuit: [MODEL_EXTERNAL_CIRCUITS_PATH, MODEL_PHYSICS_GRAPH_PATH] as readonly ResourceKey[],
};

export function useMtjSessionContext(familyKey: MtjCapabilityKey): {
  sessionId: string | null;
  sessionScopeKey: string | null;
  capability: EvaluatedMtjCapability;
  scene: SceneResource | null;
  sceneRevision: number | undefined;
  objectIds: readonly string[];
} {
  const identity: SessionResourceIdentity | null = useSessionResourceIdentity();
  const capabilities = useSessionStatusSelector(
    (status) => status.data?.capabilities?.mtj_authoring ?? null,
    { enabled: true },
  );
  const hasLiveStatus = useSessionStatusSelector(
    (status) => Boolean(status.data),
    { enabled: true },
  );
  const scene = useAuthoringSceneData();
  const sessionScopeKey = useMemo(
    () => (identity ? sessionRequestScopeKey(identity) : null),
    [identity],
  );
  const capability = useMemo(
    () =>
      getMtjAuthoringCapability(
        familyKey,
        capabilities as MtjAuthoringCapabilityMap | null,
        hasLiveStatus,
      ),
    [familyKey, capabilities, hasLiveStatus],
  );
  const objectIds = useMemo(
    () =>
      (scene?.objects ?? [])
        .map((obj) => (typeof obj.id === "string" ? obj.id : ""))
        .filter((id) => id.length > 0),
    [scene?.objects],
  );
  return {
    sessionId: identity?.sessionId ?? null,
    sessionScopeKey,
    capability,
    scene,
    sceneRevision: typeof scene?.revision === "number" ? scene.revision : undefined,
    objectIds,
  };
}

export function useCloneOnlyMtjValidation({
  enabled,
  sceneRevision,
  sessionScopeKey,
  candidateKey,
  buildCandidate,
}: {
  enabled: boolean;
  sceneRevision: number | undefined;
  sessionScopeKey: string | null;
  candidateKey: string;
  buildCandidate: () => MtjValidationCandidate;
}) {
  const validateMtj = useValidateMtjCandidate();
  const [validation, setValidation] = useState<MtjValidationResponse | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);

  const candidateState = useMemo<{
    candidate: MtjValidationCandidate | null;
    buildError: string | null;
  }>(() => {
    if (!enabled || !sessionScopeKey || sceneRevision === undefined) {
      return { candidate: null, buildError: null };
    }
    try {
      return { candidate: buildCandidate(), buildError: null };
    } catch (error) {
      return {
        candidate: null,
        buildError: error instanceof Error ? error.message : String(error),
      };
    }
  }, [enabled, sceneRevision, sessionScopeKey, buildCandidate]);

  useEffect(() => {
    if (!enabled || !sessionScopeKey || sceneRevision === undefined || !candidateKey || !candidateState.candidate) {
      return;
    }
    const candidate = candidateState.candidate;

    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void validateMtj(
        {
          validation_version: MTJ_VALIDATION_VERSION,
          base_revision: sceneRevision,
          candidate,
        },
        controller.signal,
      )
        .then((response) => {
          if (!controller.signal.aborted) {
            setValidation(response);
            setValidationError(null);
          }
        })
        .catch((error) => {
          if (!controller.signal.aborted) {
            setValidationError(error instanceof Error ? error.message : String(error));
          }
        });
    }, 180);

    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [enabled, sceneRevision, sessionScopeKey, candidateKey, candidateState.candidate, validateMtj]);

  return {
    validation: candidateState.candidate ? validation : null,
    validationError: candidateState.candidate ? validationError : null,
    buildError: candidateState.buildError,
  };
}

export function buildMtjValidationNotices<TDraft = unknown>({
  capability,
  validation,
  validationError,
  buildError,
  hasConflict,
  onRebase,
}: {
  capability: EvaluatedMtjCapability;
  validation: MtjValidationResponse | null;
  validationError: string | null;
  buildError: string | null;
  hasConflict: boolean;
  onRebase?: () => void;
}): InspectorNotice<TDraft>[] {
  const notices: InspectorNotice<TDraft>[] = [];

  if (hasConflict) {
    notices.push({
      id: "mtj-revision-conflict",
      tone: "warn",
      title: "Revision conflict detected (HTTP 409)",
      text: "The active scene revision changed before saving. Review server state or rebase your draft.",
      ...(onRebase
        ? {
            quickFix: {
              label: "Refresh & Rebase",
              onApply: onRebase,
            },
          }
        : {}),
    });
  }

  notices.push({
    id: "mtj-capability-boundary",
    tone: capability.authoring_allowed ? "info" : "warn",
    title: `Capability: ${capability.status} (${capability.validation_state})`,
    text: capability.reason,
  });

  if (buildError) {
    notices.push({
      id: "mtj-draft-error",
      tone: "err",
      title: "Draft validation issue",
      text: buildError,
    });
  } else if (validationError) {
    notices.push({
      id: "mtj-clone-validation-error",
      tone: "err",
      title: "Clone-only validation failed",
      text: validationError,
    });
  }

  if (validation) {
    for (const issue of validation.issues) {
      notices.push({
        id: `mtj-issue-${issue.code}-${issue.path}`,
        tone: issue.severity === "error" ? "err" : "warn",
        title: `${issue.code} · ${issue.path || "candidate"}`,
        text: `${issue.message}`,
      });
    }
  }

  return notices;
}

export function MtjAccessibleField({
  label,
  error,
  submitted,
  hint,
  children,
}: {
  label: string;
  error?: string | null;
  submitted: boolean;
  hint?: string;
  children: (props: {
    id: string;
    ariaInvalid: "true" | undefined;
    ariaDescribedBy: string | undefined;
    onBlur: () => void;
  }) => ReactNode;
}) {
  const fieldId = useId();
  const errorId = `${fieldId}-error`;
  const [touched, setTouched] = useState(false);
  const errorState = resolveMtjAccessibleFieldError({
    error,
    errorId,
    submitted,
    touched,
  });

  return (
    <div className="flex flex-col gap-1">
      <label
        className="text-xs font-medium text-[var(--fm-text-muted)]"
        htmlFor={fieldId}
      >
        {label}
      </label>
      {children({
        id: fieldId,
        ariaInvalid: errorState.ariaInvalid,
        ariaDescribedBy: errorState.ariaDescribedBy,
        onBlur: () => setTouched(true),
      })}
      {errorState.errorMessage ? (
        <span
          className="text-xs text-[var(--fm-red)]"
          id={errorId}
          role="alert"
        >
          {errorState.errorMessage}
        </span>
      ) : hint ? (
        <span className="text-[11px] text-[var(--fm-text-muted)]">{hint}</span>
      ) : null}
    </div>
  );
}

export function SurfaceSelectorEditor({
  axis,
  lowerObjectId,
  upperObjectId,
  surfaceSelectorJson,
  objectIds,
  error,
  submitted,
  onPairChange,
  onJsonChange,
}: {
  axis: "x" | "y" | "z";
  lowerObjectId: string;
  upperObjectId: string;
  surfaceSelectorJson: string;
  objectIds: readonly string[];
  error?: string | null;
  submitted: boolean;
  onPairChange: (axis: "x" | "y" | "z", lower: string, upper: string) => void;
  onJsonChange: (jsonText: string) => void;
}) {
  const emptySentinel = "__fm_mtj_none__";
  const choices = objectIds.length > 0 ? objectIds : ["pinned_layer", "free_layer"];

  return (
    <div className="flex flex-col gap-2" data-slot="mtj-surface-selector-editor">
      <div className="grid grid-cols-3 gap-2">
        <div className="flex flex-col gap-1">
          <span className="text-xs text-[var(--fm-text-muted)]">Stack axis</span>
          <Select
            value={axis}
            onValueChange={(next) =>
              onPairChange(next as "x" | "y" | "z", lowerObjectId, upperObjectId)
            }
          >
            <SelectTrigger aria-label="Surface selector stack axis">
              <SelectValue />
            </SelectTrigger>
            <SelectContent align="start" position="popper">
              <SelectGroup>
                <SelectItem value="z">z</SelectItem>
                <SelectItem value="y">y</SelectItem>
                <SelectItem value="x">x</SelectItem>
              </SelectGroup>
            </SelectContent>
          </Select>
        </div>

        <div className="flex flex-col gap-1">
          <span className="text-xs text-[var(--fm-text-muted)]">Lower object</span>
          <Select
            value={lowerObjectId || emptySentinel}
            onValueChange={(next) =>
              onPairChange(axis, next === emptySentinel ? "" : next, upperObjectId)
            }
          >
            <SelectTrigger aria-label="Surface selector lower object">
              <SelectValue />
            </SelectTrigger>
            <SelectContent align="start" position="popper">
              <SelectGroup>
                <SelectItem value={emptySentinel}>Select object</SelectItem>
                {choices.map((id) => (
                  <SelectItem key={id} value={id}>
                    {id}
                  </SelectItem>
                ))}
              </SelectGroup>
            </SelectContent>
          </Select>
        </div>

        <div className="flex flex-col gap-1">
          <span className="text-xs text-[var(--fm-text-muted)]">Upper object</span>
          <Select
            value={upperObjectId || emptySentinel}
            onValueChange={(next) =>
              onPairChange(axis, lowerObjectId, next === emptySentinel ? "" : next)
            }
          >
            <SelectTrigger aria-label="Surface selector upper object">
              <SelectValue />
            </SelectTrigger>
            <SelectContent align="start" position="popper">
              <SelectGroup>
                <SelectItem value={emptySentinel}>Select object</SelectItem>
                {choices.map((id) => (
                  <SelectItem key={id} value={id}>
                    {id}
                  </SelectItem>
                ))}
              </SelectGroup>
            </SelectContent>
          </Select>
        </div>
      </div>

      <MtjAccessibleField label="Surface selector JSON" error={error} submitted={submitted}>
        {({ id, ariaInvalid, ariaDescribedBy, onBlur }) => (
          <textarea
            aria-describedby={ariaDescribedBy}
            aria-invalid={ariaInvalid}
            className="min-h-20 w-full rounded-md border border-[var(--fm-border)] bg-[var(--fm-surface-2)] p-2 font-mono text-xs text-[var(--fm-text)]"
            id={id}
            spellCheck={false}
            value={surfaceSelectorJson}
            onBlur={onBlur}
            onChange={(e) => onJsonChange(e.target.value)}
          />
        )}
      </MtjAccessibleField>
    </div>
  );
}

export function MtjPanelHost<TDraft extends { id: string; exists: boolean }, TRecord>({
  family,
  specId,
  selection,
  breadcrumbs,
  icon,
  heading,
  kindLabel,
  newOptionLabel,
  items,
  selectedId,
  pinnedByRef,
  baseline,
  capabilityAllowed,
  spec,
  onSelectId,
  onRefresh,
  onDelete,
  hasConflict,
  onResetConflict,
  onDraftChange,
  buildJsonPreview,
}: {
  family: MtjAuthoringFamily;
  specId: string;
  selection: Selection;
  breadcrumbs: readonly InspectorBreadcrumbItem[];
  icon: LucideIcon;
  heading: string;
  kindLabel: string;
  newOptionLabel: string;
  items: readonly TRecord[];
  selectedId: string;
  pinnedByRef: boolean;
  baseline: TDraft;
  capabilityAllowed: boolean;
  spec: InspectorSpec<TDraft>;
  onSelectId: (id: string) => void;
  onRefresh: () => void;
  onDelete?: (id: string) => Promise<void>;
  hasConflict: boolean;
  onResetConflict: () => void;
  onDraftChange?: (draft: TDraft) => void;
  buildJsonPreview: (draft: TDraft) => unknown;
}) {
  const [submitted, setSubmitted] = useState(false);

  const selectedRecord = useMemo(
    () =>
      items.find((item) => {
        if (!item || typeof item !== "object") return false;
        return (item as { id?: unknown }).id === selectedId;
      }) ?? null,
    [items, selectedId],
  );

  const isOpaqueSelected = Boolean(selectedRecord && isUnsupportedMtjRecord(selectedRecord));

  const switcherOptions = useMemo<ResourceSwitcherOption[]>(
    () =>
      items.map((item, idx) => {
        const rec = item && typeof item === "object" ? (item as { id?: unknown }) : null;
        const id = typeof rec?.id === "string" ? rec.id : `${family}_${idx}`;
        return {
          value: id,
          label: isUnsupportedMtjRecord(item) ? `${id} (Unsupported read-only)` : id,
        };
      }),
    [items, family],
  );

  const switcherNode = useMemo(
    () =>
      !pinnedByRef ? (
        <ResourceSwitcherBar
          label="Resource"
          newOptionLabel={newOptionLabel}
          options={switcherOptions}
          value={selectedId}
          onChange={(next) => {
            onResetConflict();
            onSelectId(next);
          }}
        />
      ) : null,
    [pinnedByRef, newOptionLabel, switcherOptions, selectedId, onResetConflict, onSelectId],
  );

  const enhancedSpec = useMemo<InspectorSpec<TDraft>>(
    () => ({
      ...spec,
      header: {
        breadcrumbs,
        searchable: true,
        extraMenuActions: [
          {
            id: `${specId}:refresh`,
            label: `Refresh ${family.replace(/_/g, " ")}`,
            icon: RefreshCw,
            onSelect: () => {
              onResetConflict();
              onRefresh();
            },
          },
          {
            id: `${specId}:view-json`,
            label: "View JSON payload",
            icon: FileCode2,
            onSelect: (ctx) => {
              try {
                const payload = buildJsonPreview(ctx.draft);
                ctx.openCodePreview(`${heading} JSON`, "json", JSON.stringify(payload, null, 2));
              } catch {
                ctx.openCodePreview(`${heading} Draft`, "json", JSON.stringify(ctx.draft, null, 2));
              }
            },
          },
        ],
        ...(selectedRecord && !isOpaqueSelected && capabilityAllowed && onDelete
          ? {
              deleteAction: {
                label: `Delete ${kindLabel}`,
                confirmTitle: () => `Delete "${selectedId}"?`,
                confirmDescription: `Deleting this ${kindLabel.toLowerCase()} removes it from the current SceneDocument.`,
                onDelete: async () => {
                  await onDelete(selectedId);
                },
              },
            }
          : {}),
      },
      sections: [
        ...(switcherNode
          ? [
              {
                id: `${specId}:switcher`,
                title: "Resource selection",
                icon,
                defaultOpen: true,
                rows: [
                  {
                    type: "custom" as const,
                    wide: true,
                    render: () => switcherNode,
                  },
                ],
              },
            ]
          : []),
        ...spec.sections,
      ],
      ...(spec.commitBar
        ? {
            commitBar:
              spec.commitBar.mode === "staged"
                ? {
                    ...spec.commitBar,
                    onApply: async (draft: TDraft, baselineArg: TDraft) => {
                      setSubmitted(true);
                      if (hasConflict) return false;
                      if (spec.commitBar?.mode !== "staged") return false;
                      return spec.commitBar.onApply(draft, baselineArg);
                    },
                  }
                : spec.commitBar,
          }
        : {}),
    }),
    [
      spec,
      breadcrumbs,
      specId,
      family,
      heading,
      buildJsonPreview,
      onResetConflict,
      onRefresh,
      selectedRecord,
      isOpaqueSelected,
      capabilityAllowed,
      onDelete,
      kindLabel,
      selectedId,
      switcherNode,
      icon,
      hasConflict,
    ],
  );

  const effectiveSelection = useMemo<Selection>(
    () => ({
      ...selection,
      nodeId: `${specId}:${selectedId || "draft"}`,
    }),
    [selection, specId, selectedId],
  );

  const kernel = useKernel();
  const sessionScopeKey = sessionRequestScopeKey(useSessionResourceIdentity());
  const draftNodeId = selection.ref && "draft" in selection.ref && selection.ref.draft
    ? selection.nodeId : null;
  const pendingCreate = useRef<{ id: string; origin: string; scope: string } | null>(null);
  const controllerOptions = useMemo(() => ({
    onApplied: (draft: TDraft) => {
      if (!draft.exists && draftNodeId && sessionScopeKey) {
        pendingCreate.current = { id: draft.id.trim(), origin: draftNodeId, scope: sessionScopeKey };
      }
    },
  }), [draftNodeId, sessionScopeKey]);
  const controller = useInspectorSpecController(
    enhancedSpec,
    effectiveSelection,
    baseline,
    undefined,
    controllerOptions,
  );
  const graph = usePhysicsGraphResource({ enabled: draftNodeId !== null });
  // The dirty guard must observe the acknowledged draft before the new row is selected.
  useEffect(() => {
    const created = pendingCreate.current;
    if (!created) return;
    if (created.origin !== draftNodeId || created.scope !== sessionScopeKey) {
      pendingCreate.current = null;
      return;
    }
    if (controller.dirty || controller.applying || !graph.data) return;
    const next = selectionForPhysicsGraphModule(graph.data, family, created.id);
    if (next) {
      pendingCreate.current = null;
      kernel.selection.set(next, "inspector");
    }
  }, [controller.applying, controller.dirty, draftNodeId, family, graph.data, kernel.selection, sessionScopeKey]);

  useEffect(() => {
    onDraftChange?.(controller.draft);
  }, [controller.draft, onDraftChange]);

  void submitted;

  if (isOpaqueSelected) {
    return (
      <ReadOnlyOpaqueInspector
        breadcrumbs={breadcrumbs}
        entityId={selectedId}
        heading={heading}
        icon={icon}
        kindLabel="UnsupportedAuthoringRecord (read-only)"
        payload={selectedRecord}
        selection={effectiveSelection}
        specId={specId}
        switcherNode={switcherNode ?? undefined}
        warningText="This MTJ record uses an UnsupportedAuthoringRecord variant and is locked read-only."
        onRefresh={onRefresh}
      />
    );
  }

  return (
    <TransportTemplateRenderer
      controller={controller}
      selection={effectiveSelection}
      spec={enhancedSpec}
    />
  );
}

export async function runMtjMutation<
  TCommit extends { scene_revision: number; committed_scene?: SceneResource | null },
>({
  kernel,
  sessionScopeKey,
  label,
  submittedRevision,
  resourceKeys,
  onConflict409,
  mutate,
}: {
  kernel: ReturnType<typeof useKernel>;
  sessionScopeKey: string | null;
  label: string;
  submittedRevision: number;
  resourceKeys: readonly ResourceKey[];
  onConflict409?: (revision: number) => void;
  mutate: (args: {
    committedRevision: number;
    requestOptions: { baseRevision?: number; sessionScopeKey?: string } | undefined;
  }) => Promise<TCommit>;
}): Promise<TCommit> {
  let rawCommit!: TCommit;
  const normalizedCommit = await executeAuthoringHistoryCommit<{
    scene_revision: number;
    committed_scene?: SceneResource;
  }>({
    kernel,
    sessionScopeKey,
    label,
    submittedRevision,
    resourceKeys,
    onConflict409,
    mutate: async (args) => {
      rawCommit = await mutate(args);
      return {
        scene_revision: rawCommit.scene_revision,
        ...(rawCommit.committed_scene ? { committed_scene: rawCommit.committed_scene } : {}),
      };
    },
  });
  for (const key of resourceKeys) {
    kernel.resources.invalidate(key, normalizedCommit.scene_revision);
  }
  return rawCommit;
}

export function isConflict409(error: unknown): boolean {
  return error instanceof ControlRoomApiError && error.status === 409;
}

export { Input, Button };
