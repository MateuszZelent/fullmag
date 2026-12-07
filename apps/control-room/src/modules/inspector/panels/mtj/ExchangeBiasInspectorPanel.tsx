"use client";

import { Magnet, Sliders } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import type {
  ExchangeBiasMutationRequest,
  KnownSceneExchangeBiasInterface,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useExchangeBiasInterfacesResource } from "@/kernel/resources/mtjAuthoringResources";
import {
  isKnownExchangeBiasInterface,
  mtjRecordId,
} from "@/shared/domain/physics/mtjRecognition";

import type { InspectorPanelProps } from "../../inspectorTypes";
import type { InspectorBreadcrumbItem, InspectorSpec } from "../../template";
import {
  buildExchangeBias,
  exchangeBiasDraft,
  validateExchangeBiasDraft,
  withMultilayerPairSelector,
  type ExchangeBiasDraft,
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

export function ExchangeBiasInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const res = useExchangeBiasInterfacesResource();
  const session = useMtjSessionContext("exchange_bias");
  const items = useMemo(() => res.data?.items ?? [], [res.data?.items]);

  const ref = selection.ref?.type === "exchange-bias" ? selection.ref : null;
  const pinnedByRef = Boolean(
    ref && (ref.draft || ref.exchangeBiasId !== undefined || ref.exchangeBiasIndex !== undefined),
  );
  const [localId, setLocalId] = useState("");
  const [hasConflict, setHasConflict] = useState(false);

  const selectedId = useMemo(() => {
    if (ref?.draft) return "";
    if (ref?.exchangeBiasId) return ref.exchangeBiasId;
    if (ref?.exchangeBiasIndex !== undefined) {
      const byIdx = items[ref.exchangeBiasIndex];
      return byIdx ? mtjRecordId(byIdx, ref.exchangeBiasIndex) : "";
    }
    if (localId && items.some((item, idx) => mtjRecordId(item, idx) === localId)) {
      return localId;
    }
    return items[0] ? mtjRecordId(items[0], 0) : "";
  }, [ref, items, localId]);

  const knownSelected = useMemo<KnownSceneExchangeBiasInterface | null>(() => {
    const found = items.find((item, idx) => mtjRecordId(item, idx) === selectedId);
    return found && isKnownExchangeBiasInterface(found) ? found : null;
  }, [items, selectedId]);

  const baseline = useMemo(
    () => exchangeBiasDraft(knownSelected, Boolean(knownSelected)),
    [knownSelected],
  );
  const [liveDraft, setLiveDraft] = useState<ExchangeBiasDraft>(baseline);

  const buildCandidate = useCallback(
    () => ({
      kind: "exchange_bias" as const,
      operation: knownSelected ? ("replace" as const) : ("create" as const),
      ...(knownSelected ? { path_id: knownSelected.id } : {}),
      resource: buildExchangeBias(liveDraft),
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
    async (draft: ExchangeBiasDraft) => {
      if (session.sceneRevision === undefined) {
        throw new Error("Scene revision is unavailable; refresh before committing.");
      }
      if (!session.capability.authoring_allowed) {
        throw new Error(session.capability.reason);
      }
      const resource = buildExchangeBias(draft);
      const commit = await runMtjMutation({
        kernel,
        sessionScopeKey: session.sessionScopeKey,
        label: knownSelected
          ? `Replace exchange bias ${knownSelected.id}`
          : `Create exchange bias ${resource.id}`,
        submittedRevision: session.sceneRevision,
        resourceKeys: MTJ_RESOURCE_PATHS.exchange_bias,
        onConflict409: () => setHasConflict(true),
        mutate: ({ committedRevision, requestOptions }) => {
          const payload: ExchangeBiasMutationRequest = {
            base_revision: committedRevision,
            resource,
          };
          return knownSelected
            ? kernel.api.model.replaceExchangeBiasInterface(
                knownSelected.id,
                payload,
                requestOptions,
              )
            : kernel.api.model.createExchangeBiasInterface(payload, requestOptions);
        },
      });
      setHasConflict(false);
      const committedId = isKnownExchangeBiasInterface(commit.resource)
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
          label: `Delete exchange bias ${id}`,
          submittedRevision: session.sceneRevision,
          resourceKeys: MTJ_RESOURCE_PATHS.exchange_bias,
          onConflict409: () => setHasConflict(true),
          mutate: ({ committedRevision, requestOptions }) =>
            kernel.api.model.deleteExchangeBiasInterface(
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
      { id: "crumb-eb", label: "Exchange Bias" },
    ],
    [],
  );

  const spec = useMemo<InspectorSpec<ExchangeBiasDraft>>(
    () => ({
      id: "physics.exchange-bias",
      header: { breadcrumbs, searchable: true },
      identity: {
        domain: "physics",
        icon: Magnet,
        title: (d) => d.id || "Exchange Bias",
        kindLabel: "AF/FM Exchange Bias Interface",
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
        { id: "jeb", label: "J_eb", value: `${d.jEb} J/m^2`, mono: true },
        { id: "krot", label: "K_rot", value: `${d.kRot} J/m^2`, mono: true },
        { id: "af", label: "AF model", value: d.afModel, mono: true },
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
          id: "eb-identity",
          title: "Identity & surface selector",
          icon: Magnet,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "id",
              label: "Exchange bias ID",
              mono: true,
              disabledReason: (d) => (d.exists ? "Committed IDs are immutable." : null),
              validate: (_v, d) => validateExchangeBiasDraft(d).id ?? null,
            },
            { type: "switch", key: "enabled", label: "Enabled" },
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <SurfaceSelectorEditor
                  axis={ctx.draft.selectorAxis}
                  error={validateExchangeBiasDraft(ctx.draft).surfaceSelector}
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
          id: "eb-params",
          title: "Pinning coupling & antiferromagnet model",
          icon: Sliders,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "jEb",
              label: "Unidirectional coupling J_eb (J/m^2)",
              mono: true,
              validate: (_v, d) => validateExchangeBiasDraft(d).jEb ?? null,
            },
            {
              type: "text",
              key: "kRot",
              label: "Rotatable anisotropy K_rot (J/m^2)",
              mono: true,
              validate: (_v, d) => validateExchangeBiasDraft(d).kRot ?? null,
            },
            {
              type: "vector3",
              key: "direction",
              label: "Pinning direction",
              normalizeAction: true,
              validate: (_v, d) => validateExchangeBiasDraft(d).direction ?? null,
            },
            {
              type: "select",
              key: "afModel",
              label: "AF model",
              options: [
                { value: "static_unidirectional", label: "Static unidirectional" },
                { value: "mauri_domain_wall", label: "Mauri domain wall" },
                { value: "granular_thermal_af", label: "Granular thermal AF" },
              ],
            },
            { type: "text", key: "afThicknessM", label: "AF thickness (m)", mono: true },
            { type: "text", key: "afAnisotropyJpm3", label: "AF anisotropy (J/m^3)", mono: true },
            { type: "text", key: "afGrainSizeM", label: "AF grain size (m)", mono: true },
            { type: "text", key: "afSeed", label: "AF seed", mono: true },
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
      buildJsonPreview={buildExchangeBias}
      capabilityAllowed={session.capability.authoring_allowed}
      family="exchange_bias"
      hasConflict={hasConflict}
      heading={liveDraft.id || "Exchange Bias"}
      icon={Magnet}
      items={items}
      kindLabel="Exchange Bias"
      newOptionLabel="New exchange bias"
      pinnedByRef={pinnedByRef}
      selectedId={selectedId}
      selection={selection}
      spec={spec}
      specId="physics.exchange-bias"
      onDelete={handleDelete}
      onDraftChange={setLiveDraft}
      onRefresh={() => res.refetch()}
      onResetConflict={() => setHasConflict(false)}
      onSelectId={setLocalId}
    />
  );
}
