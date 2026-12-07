"use client";

import { Activity, Sliders, Zap } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import type {
  ExternalCircuitMutationRequest,
  KnownSceneExternalCircuit,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import {
  useExternalCircuitsResource,
  useTunnelBarriersResource,
} from "@/kernel/resources/mtjAuthoringResources";
import {
  isKnownExternalCircuit,
  isKnownTunnelBarrier,
  mtjRecordId,
} from "@/shared/domain/physics/mtjRecognition";

import type { InspectorPanelProps } from "../../inspectorTypes";
import type { InspectorBreadcrumbItem, InspectorSpec } from "../../template";
import {
  buildExternalCircuit,
  externalCircuitDraft,
  validateExternalCircuitDraft,
  type ExternalCircuitDraft,
} from "./MtjAuthoringInspectorModel";
import {
  buildMtjValidationNotices,
  isConflict409,
  MTJ_RESOURCE_PATHS,
  MtjPanelHost,
  runMtjMutation,
  useCloneOnlyMtjValidation,
  useMtjSessionContext,
} from "./mtjShared";

export function ExternalCircuitInspectorPanel({
  selection,
}: InspectorPanelProps) {
  const kernel = useKernel();
  const res = useExternalCircuitsResource();
  const barriersRes = useTunnelBarriersResource();
  const session = useMtjSessionContext("external_circuit");
  const items = useMemo(() => res.data?.items ?? [], [res.data?.items]);

  const barrierIds = useMemo(
    () =>
      (barriersRes.data?.items ?? [])
        .filter(isKnownTunnelBarrier)
        .map((barrier) => barrier.id),
    [barriersRes.data?.items],
  );

  const ref = selection.ref?.type === "external-circuit" ? selection.ref : null;
  const pinnedByRef = Boolean(
    ref && (ref.draft || ref.externalCircuitId !== undefined || ref.externalCircuitIndex !== undefined),
  );
  const [localId, setLocalId] = useState("");
  const [hasConflict, setHasConflict] = useState(false);

  const selectedId = useMemo(() => {
    if (ref?.draft) return "";
    if (ref?.externalCircuitId) return ref.externalCircuitId;
    if (ref?.externalCircuitIndex !== undefined) {
      const byIdx = items[ref.externalCircuitIndex];
      return byIdx ? mtjRecordId(byIdx, ref.externalCircuitIndex) : "";
    }
    if (localId && items.some((item, idx) => mtjRecordId(item, idx) === localId)) {
      return localId;
    }
    return items[0] ? mtjRecordId(items[0], 0) : "";
  }, [ref, items, localId]);

  const knownSelected = useMemo<KnownSceneExternalCircuit | null>(() => {
    const found = items.find((item, idx) => mtjRecordId(item, idx) === selectedId);
    return found && isKnownExternalCircuit(found) ? found : null;
  }, [items, selectedId]);

  const baseline = useMemo(
    () => externalCircuitDraft(knownSelected, Boolean(knownSelected)),
    [knownSelected],
  );
  const [liveDraft, setLiveDraft] = useState<ExternalCircuitDraft>(baseline);

  const buildCandidate = useCallback(
    () => ({
      kind: "external_circuit" as const,
      operation: knownSelected ? ("replace" as const) : ("create" as const),
      ...(knownSelected ? { path_id: knownSelected.id } : {}),
      resource: buildExternalCircuit(liveDraft),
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
    async (draft: ExternalCircuitDraft) => {
      if (session.sceneRevision === undefined) {
        throw new Error("Scene revision is unavailable; refresh before committing.");
      }
      if (!session.capability.authoring_allowed) {
        throw new Error(session.capability.reason);
      }
      const resource = buildExternalCircuit(draft);
      const commit = await runMtjMutation({
        kernel,
        sessionScopeKey: session.sessionScopeKey,
        label: knownSelected
          ? `Replace external circuit ${knownSelected.id}`
          : `Create external circuit ${resource.id}`,
        submittedRevision: session.sceneRevision,
        resourceKeys: MTJ_RESOURCE_PATHS.external_circuit,
        onConflict409: () => setHasConflict(true),
        mutate: ({ committedRevision, requestOptions }) => {
          const payload: ExternalCircuitMutationRequest = {
            base_revision: committedRevision,
            resource,
          };
          return knownSelected
            ? kernel.api.model.replaceExternalCircuit(
                knownSelected.id,
                payload,
                requestOptions,
              )
            : kernel.api.model.createExternalCircuit(payload, requestOptions);
        },
      });
      setHasConflict(false);
      const committedId = isKnownExternalCircuit(commit.resource)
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
          label: `Delete external circuit ${id}`,
          submittedRevision: session.sceneRevision,
          resourceKeys: MTJ_RESOURCE_PATHS.external_circuit,
          onConflict409: () => setHasConflict(true),
          mutate: ({ committedRevision, requestOptions }) =>
            kernel.api.model.deleteExternalCircuit(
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
      { id: "crumb-circuit", label: "External Circuit" },
    ],
    [],
  );

  const spec = useMemo<InspectorSpec<ExternalCircuitDraft>>(
    () => ({
      id: "physics.external-circuit",
      header: { breadcrumbs, searchable: true },
      identity: {
        domain: "physics",
        icon: Activity,
        title: (d) => d.id || "External Circuit",
        kindLabel: "Lumped External Circuit & Bias-Tee",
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
        { id: "topo", label: "Topology", value: d.topology, mono: true },
        { id: "z0", label: "Z_0", value: `${d.z0} Ohm`, mono: true },
        { id: "barrier", label: "Tunnel barrier", value: d.tunnelBarrierId, mono: true },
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
          id: "ec-identity",
          title: "Topology & barrier coupling",
          icon: Activity,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "id",
              label: "External circuit ID",
              mono: true,
              disabledReason: (d) => (d.exists ? "Committed IDs are immutable." : null),
              validate: (_v, d) => validateExternalCircuitDraft(d).id ?? null,
            },
            { type: "switch", key: "enabled", label: "Enabled" },
            {
              type: "select",
              key: "topology",
              label: "Circuit topology",
              options: [
                { value: "four_terminal", label: "Four terminal" },
                { value: "two_terminal_with_field_line", label: "Two terminal with field line" },
                { value: "series_rectenna", label: "Series rectenna" },
              ],
            },
            {
              type: "text",
              key: "tunnelBarrierId",
              label: "Tunnel barrier ID",
              mono: true,
              placeholder: barrierIds[0] ?? "tunnel_barrier_1",
              validate: (_v, d) => validateExternalCircuitDraft(d).tunnelBarrierId ?? null,
            },
            { type: "text", key: "topTerminalId", label: "Top terminal ID", mono: true },
            { type: "text", key: "bottomTerminalId", label: "Bottom terminal ID", mono: true },
          ],
        },
        {
          id: "ec-lumped",
          title: "Impedance & lumped elements (SI)",
          icon: Sliders,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "z0",
              label: "Characteristic impedance Z_0 (Ohm)",
              mono: true,
              validate: (_v, d) => validateExternalCircuitDraft(d).z0 ?? null,
            },
            {
              type: "text",
              key: "rSeries",
              label: "Series resistance R_series (Ohm)",
              mono: true,
              validate: (_v, d) => validateExternalCircuitDraft(d).rSeries ?? null,
            },
            { type: "text", key: "rShunt", label: "Shunt resistance R_shunt (Ohm)", mono: true },
            { type: "text", key: "cPad", label: "Pad capacitance C_pad (F)", mono: true },
            { type: "text", key: "lFieldLine", label: "Field-line inductance L (H)", mono: true },
            { type: "text", key: "biasTeeC", label: "Bias-tee C (F)", mono: true },
            { type: "text", key: "biasTeeL", label: "Bias-tee L (H)", mono: true },
            { type: "text", key: "rLoad", label: "Rectenna load R_load (Ohm)", mono: true },
          ],
        },
        {
          id: "ec-drive",
          title: "DC bias & RF excitation",
          icon: Zap,
          defaultOpen: true,
          rows: [
            { type: "text", key: "dcBiasCurrent", label: "DC bias current (A)", mono: true },
            { type: "text", key: "dcBiasVoltage", label: "DC bias voltage (V)", mono: true },
            {
              type: "text",
              key: "rfPowerDbm",
              label: "RF power (dBm)",
              mono: true,
              validate: (_v, d) => validateExternalCircuitDraft(d).rfPowerDbm ?? null,
            },
            { type: "text", key: "rfFrequencyHz", label: "RF frequency (Hz)", mono: true },
            { type: "text", key: "rfPhaseRad", label: "RF phase (rad)", mono: true },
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
      barrierIds,
      breadcrumbs,
      handleApply,
      hasConflict,
      knownSelected,
      res,
      session.capability,
      validationState,
    ],
  );

  return (
    <MtjPanelHost
      baseline={baseline}
      breadcrumbs={breadcrumbs}
      buildJsonPreview={buildExternalCircuit}
      capabilityAllowed={session.capability.authoring_allowed}
      family="external_circuit"
      hasConflict={hasConflict}
      heading={liveDraft.id || "External Circuit"}
      icon={Activity}
      items={items}
      kindLabel="External Circuit"
      newOptionLabel="New external circuit"
      pinnedByRef={pinnedByRef}
      selectedId={selectedId}
      selection={selection}
      spec={spec}
      specId="physics.external-circuit"
      onDelete={handleDelete}
      onDraftChange={setLiveDraft}
      onRefresh={() => res.refetch()}
      onResetConflict={() => setHasConflict(false)}
      onSelectId={setLocalId}
    />
  );
}
