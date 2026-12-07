"use client";

import { Magnet, Sliders } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import type {
  InterfacialAnisotropyMutationRequest,
  KnownSceneInterfacialAnisotropy,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useInterfacialAnisotropiesResource } from "@/kernel/resources/mtjAuthoringResources";
import {
  isKnownInterfacialAnisotropy,
  mtjRecordId,
} from "@/shared/domain/physics/mtjRecognition";

import type { InspectorPanelProps } from "../../inspectorTypes";
import type { InspectorBreadcrumbItem, InspectorSpec } from "../../template";
import {
  buildInterfacialAnisotropy,
  interfacialAnisotropyDraft,
  validateInterfacialAnisotropyDraft,
  withMultilayerPairSelector,
  type InterfacialAnisotropyDraft,
} from "./MtjAuthoringInspectorModel";
import {
  buildMtjValidationNotices,
  isConflict409,
  MTJ_RESOURCE_PATHS,
  MtjPanelHost,
  runMtjMutation,
  SurfaceSelectorEditor,
  useCloneOnlyMtjValidation,
  useMtjSessionContext,
} from "./mtjShared";

export function InterfacialAnisotropyInspectorPanel({
  selection,
}: InspectorPanelProps) {
  const kernel = useKernel();
  const res = useInterfacialAnisotropiesResource();
  const session = useMtjSessionContext("interfacial_anisotropy");
  const items = useMemo(() => res.data?.items ?? [], [res.data?.items]);

  const ref = selection.ref?.type === "interfacial-anisotropy" ? selection.ref : null;
  const pinnedByRef = Boolean(
    ref &&
      (ref.draft ||
        ref.interfacialAnisotropyId !== undefined ||
        ref.interfacialAnisotropyIndex !== undefined),
  );
  const [localId, setLocalId] = useState("");
  const [hasConflict, setHasConflict] = useState(false);

  const selectedId = useMemo(() => {
    if (ref?.draft) return "";
    if (ref?.interfacialAnisotropyId) return ref.interfacialAnisotropyId;
    if (ref?.interfacialAnisotropyIndex !== undefined) {
      const byIdx = items[ref.interfacialAnisotropyIndex];
      return byIdx ? mtjRecordId(byIdx, ref.interfacialAnisotropyIndex) : "";
    }
    if (localId && items.some((item, idx) => mtjRecordId(item, idx) === localId)) {
      return localId;
    }
    return items[0] ? mtjRecordId(items[0], 0) : "";
  }, [ref, items, localId]);

  const knownSelected = useMemo<KnownSceneInterfacialAnisotropy | null>(() => {
    const found = items.find((item, idx) => mtjRecordId(item, idx) === selectedId);
    return found && isKnownInterfacialAnisotropy(found) ? found : null;
  }, [items, selectedId]);

  const baseline = useMemo(
    () => interfacialAnisotropyDraft(knownSelected, Boolean(knownSelected)),
    [knownSelected],
  );
  const [liveDraft, setLiveDraft] = useState<InterfacialAnisotropyDraft>(baseline);

  const buildCandidate = useCallback(
    () => ({
      kind: "interfacial_anisotropy" as const,
      operation: knownSelected ? ("replace" as const) : ("create" as const),
      ...(knownSelected ? { path_id: knownSelected.id } : {}),
      resource: buildInterfacialAnisotropy(liveDraft),
    }),
    [knownSelected, liveDraft],
  );

  const validationState = useCloneOnlyMtjValidation({
    enabled: Boolean(session.sessionScopeKey && session.sceneRevision !== undefined),
    sceneRevision: session.sceneRevision,
    sessionScopeKey: session.sessionScopeKey,
    candidateKey: `${selectedId}:${JSON.stringify(liveDraft)}`,
    buildCandidate,
  });

  const handleApply = useCallback(
    async (draft: InterfacialAnisotropyDraft) => {
      if (session.sceneRevision === undefined) {
        throw new Error("Scene revision is unavailable; refresh before committing.");
      }
      if (!session.capability.authoring_allowed) {
        throw new Error(session.capability.reason);
      }
      const resource = buildInterfacialAnisotropy(draft);
      const commit = await runMtjMutation({
        kernel,
        sessionScopeKey: session.sessionScopeKey,
        label: knownSelected
          ? `Replace interfacial anisotropy ${knownSelected.id}`
          : `Create interfacial anisotropy ${resource.id}`,
        submittedRevision: session.sceneRevision,
        resourceKeys: MTJ_RESOURCE_PATHS.interfacial_anisotropy,
        onConflict409: () => setHasConflict(true),
        mutate: ({ committedRevision, requestOptions }) => {
          const payload: InterfacialAnisotropyMutationRequest = {
            base_revision: committedRevision,
            resource,
          };
          return knownSelected
            ? kernel.api.model.replaceInterfacialAnisotropy(
                knownSelected.id,
                payload,
                requestOptions,
              )
            : kernel.api.model.createInterfacialAnisotropy(payload, requestOptions);
        },
      });
      setHasConflict(false);
      const committedId = isKnownInterfacialAnisotropy(commit.resource)
        ? commit.resource.id
        : draft.id.trim();
      if (!knownSelected && committedId) {
        setLocalId(committedId);
      }
    },
    [kernel, knownSelected, session],
  );

  const handleDelete = useCallback(
    async (id: string) => {
      if (session.sceneRevision === undefined) return;
      try {
        await runMtjMutation({
          kernel,
          sessionScopeKey: session.sessionScopeKey,
          label: `Delete interfacial anisotropy ${id}`,
          submittedRevision: session.sceneRevision,
          resourceKeys: MTJ_RESOURCE_PATHS.interfacial_anisotropy,
          onConflict409: () => setHasConflict(true),
          mutate: ({ committedRevision, requestOptions }) =>
            kernel.api.model.deleteInterfacialAnisotropy(
              id,
              { base_revision: committedRevision },
              requestOptions,
            ),
        });
        setHasConflict(false);
        setLocalId("");
      } catch (err) {
        if (isConflict409(err)) setHasConflict(true);
        throw err;
      }
    },
    [kernel, session.sceneRevision, session.sessionScopeKey],
  );

  const breadcrumbs = useMemo<InspectorBreadcrumbItem[]>(
    () => [
      { id: "crumb-model", label: "Model" },
      { id: "crumb-mtj", label: "MTJ Physics" },
      { id: "crumb-ipma", label: "Interfacial Anisotropy" },
    ],
    [],
  );

  const spec = useMemo<InspectorSpec<InterfacialAnisotropyDraft>>(
    () => ({
      id: "physics.interfacial-anisotropy",
      header: { breadcrumbs, searchable: true },
      identity: {
        domain: "physics",
        icon: Magnet,
        title: (d) => d.id || "Interfacial Anisotropy",
        kindLabel: "Interfacial PMA & VCMA",
        entityId: knownSelected?.id,
        statePill: (d) => ({
          tone: !session.capability.authoring_allowed ? "warn" : d.exists ? "ok" : "info",
          label: !session.capability.authoring_allowed
            ? session.capability.status
            : d.exists
              ? "semantic_only"
              : "New draft",
        }),
      },
      facts: (d) => [
        { id: "ks", label: "K_s", value: `${d.kS} J/m^2`, mono: true },
        { id: "vcma", label: "VCMA xi", value: `${d.vcmaXi} J/(V m)`, mono: true },
      ],
      notices: () =>
        buildMtjValidationNotices({
          capability: session.capability,
          validation: validationState.validation,
          validationError: validationState.validationError,
          buildError: validationState.buildError,
          hasConflict,
          onRebase: () => {
            setHasConflict(false);
            res.refetch();
          },
        }),
      sections: [
        {
          id: "ipma-identity",
          title: "Identity & surface selector",
          icon: Magnet,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "id",
              label: "Interfacial anisotropy ID",
              mono: true,
              disabledReason: (d) => (d.exists ? "Committed IDs are immutable." : null),
              validate: (_v, d) => validateInterfacialAnisotropyDraft(d).id ?? null,
            },
            { type: "switch", key: "enabled", label: "Enabled" },
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <SurfaceSelectorEditor
                  axis={ctx.draft.selectorAxis}
                  error={validateInterfacialAnisotropyDraft(ctx.draft).surfaceSelector}
                  lowerObjectId={ctx.draft.selectorLowerObjectId}
                  objectIds={session.objectIds}
                  submitted={false}
                  surfaceSelectorJson={ctx.draft.surfaceSelector}
                  upperObjectId={ctx.draft.selectorUpperObjectId}
                  onJsonChange={(json) => ctx.setField("surfaceSelector", json)}
                  onPairChange={(axis, lower, upper) =>
                    ctx.patchDraft({
                      selectorAxis: axis,
                      selectorLowerObjectId: lower,
                      selectorUpperObjectId: upper,
                      surfaceSelector: withMultilayerPairSelector(axis, lower, upper),
                    })
                  }
                />
              ),
            },
          ],
        },
        {
          id: "ipma-params",
          title: "iPMA & VCMA parameters (SI)",
          icon: Sliders,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "kS",
              label: "Surface anisotropy K_s (J/m^2)",
              mono: true,
              validate: (_v, d) => validateInterfacialAnisotropyDraft(d).kS ?? null,
            },
            {
              type: "text",
              key: "vcmaXi",
              label: "VCMA coefficient xi (J/(V m))",
              mono: true,
              validate: (_v, d) => validateInterfacialAnisotropyDraft(d).vcmaXi ?? null,
            },
            {
              type: "text",
              key: "barrierThickness",
              label: "Barrier thickness (m)",
              mono: true,
            },
            {
              type: "text",
              key: "tunnelBarrierId",
              label: "Coupled tunnel barrier ID",
              mono: true,
            },
            {
              type: "vector3",
              key: "normal",
              label: "Interface normal",
              normalizeAction: true,
              validate: (_v, d) => validateInterfacialAnisotropyDraft(d).normal ?? null,
            },
          ],
        },
      ],
      commitBar: {
        mode: "staged",
        allowCleanApply: (d) => !d.exists,
        applyLabel: (d) => (d.exists ? "Apply" : "Create"),
        lockReason: () => {
          if (hasConflict) return "Scene revision conflict (HTTP 409); refresh and rebase first.";
          if (!session.capability.authoring_allowed) return session.capability.reason;
          if (validationState.buildError) return validationState.buildError;
          return null;
        },
        onApply: handleApply,
      },
    }),
    [
      breadcrumbs,
      handleApply,
      hasConflict,
      knownSelected,
      res,
      session.capability,
      session.objectIds,
      validationState,
    ],
  );

  return (
    <MtjPanelHost
      baseline={baseline}
      breadcrumbs={breadcrumbs}
      buildJsonPreview={buildInterfacialAnisotropy}
      capabilityAllowed={session.capability.authoring_allowed}
      family="interfacial_anisotropy"
      hasConflict={hasConflict}
      heading={liveDraft.id || "Interfacial Anisotropy"}
      icon={Magnet}
      items={items}
      kindLabel="Interfacial Anisotropy"
      newOptionLabel="New interfacial anisotropy"
      pinnedByRef={pinnedByRef}
      selectedId={selectedId}
      selection={selection}
      spec={spec}
      specId="physics.interfacial-anisotropy"
      onDelete={handleDelete}
      onDraftChange={setLiveDraft}
      onRefresh={() => res.refetch()}
      onResetConflict={() => setHasConflict(false)}
      onSelectId={setLocalId}
    />
  );
}
