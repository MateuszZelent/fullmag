"use client";

import { Layers, ShieldCheck, Sliders } from "lucide-react";
import { useCallback, useMemo, useState } from "react";

import type { KnownSceneTunnelBarrier, TunnelBarrierMutationRequest } from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useTunnelBarriersResource } from "@/kernel/resources/mtjAuthoringResources";
import { isKnownTunnelBarrier, mtjRecordId } from "@/shared/domain/physics/mtjRecognition";

import type { InspectorPanelProps } from "../../inspectorTypes";
import type { InspectorBreadcrumbItem, InspectorSpec } from "../../template";
import {
  buildTunnelBarrier,
  tunnelBarrierDraft,
  validateTunnelBarrierDraft,
  withMultilayerPairSelector,
  type TunnelBarrierDraft,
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

export function TunnelBarrierInspectorPanel({ selection }: InspectorPanelProps) {
  const kernel = useKernel();
  const res = useTunnelBarriersResource();
  const session = useMtjSessionContext("tunnel_barrier");
  const items = useMemo(() => res.data?.items ?? [], [res.data?.items]);

  const ref = selection.ref?.type === "tunnel-barrier" ? selection.ref : null;
  const pinnedByRef = Boolean(
    ref && (ref.draft || ref.tunnelBarrierId !== undefined || ref.tunnelBarrierIndex !== undefined),
  );
  const [localId, setLocalId] = useState("");
  const [hasConflict, setHasConflict] = useState(false);

  const selectedId = useMemo(() => {
    if (ref?.draft) return "";
    if (ref?.tunnelBarrierId) return ref.tunnelBarrierId;
    if (ref?.tunnelBarrierIndex !== undefined) {
      const byIdx = items[ref.tunnelBarrierIndex];
      return byIdx ? mtjRecordId(byIdx, ref.tunnelBarrierIndex) : "";
    }
    if (localId && items.some((item, idx) => mtjRecordId(item, idx) === localId)) {
      return localId;
    }
    return items[0] ? mtjRecordId(items[0], 0) : "";
  }, [ref, items, localId]);

  const knownSelected = useMemo<KnownSceneTunnelBarrier | null>(() => {
    const found = items.find((item, idx) => mtjRecordId(item, idx) === selectedId);
    return found && isKnownTunnelBarrier(found) ? found : null;
  }, [items, selectedId]);

  const baseline = useMemo(
    () => tunnelBarrierDraft(knownSelected, Boolean(knownSelected)),
    [knownSelected],
  );
  const [liveDraft, setLiveDraft] = useState<TunnelBarrierDraft>(baseline);

  const buildCandidate = useCallback(
    () => ({
      kind: "tunnel_barrier" as const,
      operation: knownSelected ? ("replace" as const) : ("create" as const),
      ...(knownSelected ? { path_id: knownSelected.id } : {}),
      resource: buildTunnelBarrier(liveDraft),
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
    async (draft: TunnelBarrierDraft) => {
      if (session.sceneRevision === undefined) {
        throw new Error("Scene revision is unavailable; refresh before committing.");
      }
      if (!session.capability.authoring_allowed) {
        throw new Error(session.capability.reason);
      }
      const resource = buildTunnelBarrier(draft);
      const commit = await runMtjMutation({
        kernel,
        sessionScopeKey: session.sessionScopeKey,
        label: knownSelected
          ? `Replace tunnel barrier ${knownSelected.id}`
          : `Create tunnel barrier ${resource.id}`,
        submittedRevision: session.sceneRevision,
        resourceKeys: MTJ_RESOURCE_PATHS.tunnel_barrier,
        onConflict409: () => setHasConflict(true),
        mutate: ({ committedRevision, requestOptions }) => {
          const payload: TunnelBarrierMutationRequest = {
            base_revision: committedRevision,
            resource,
          };
          return knownSelected
            ? kernel.api.model.replaceTunnelBarrier(knownSelected.id, payload, requestOptions)
            : kernel.api.model.createTunnelBarrier(payload, requestOptions);
        },
      });
      setHasConflict(false);
      const committedId = isKnownTunnelBarrier(commit.resource)
        ? commit.resource.id
        : draft.id.trim();
      if (!knownSelected && committedId) {
        setLocalId(committedId);
        kernel.selection.set(
          {
            kind: "physics.tunnel-barrier",
            label: committedId,
            nodeId: `model:physics:tunnel-barriers:${committedId}`,
            objectId: null,
            ref: {
              kind: "physics.tunnel-barrier",
              nodeId: `model:physics:tunnel-barriers:${committedId}`,
              tunnelBarrierId: committedId,
              type: "tunnel-barrier",
            },
          },
          "inspector",
        );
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
          label: `Delete tunnel barrier ${id}`,
          submittedRevision: session.sceneRevision,
          resourceKeys: MTJ_RESOURCE_PATHS.tunnel_barrier,
          onConflict409: () => setHasConflict(true),
          mutate: ({ committedRevision, requestOptions }) =>
            kernel.api.model.deleteTunnelBarrier(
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
      { id: "crumb-tb", label: "Tunnel Barrier" },
    ],
    [],
  );

  const spec = useMemo<InspectorSpec<TunnelBarrierDraft>>(
    () => ({
      id: "physics.tunnel-barrier",
      header: { breadcrumbs, searchable: true },
      identity: {
        domain: "physics",
        icon: Layers,
        title: (d) => d.id || "Tunnel Barrier",
        kindLabel: "MTJ Tunnel Barrier",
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
        { id: "formulation", label: "Formulation", value: d.barrierFormulation, mono: true },
        { id: "refresh", label: "Refresh mode", value: d.refreshMode, mono: true },
        { id: "tmr", label: "TMR_0", value: d.tmr0 || "auto", mono: true },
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
          id: "tb-identity",
          title: "Identity & interface selector",
          icon: Layers,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "id",
              label: "Tunnel barrier ID",
              mono: true,
              disabledReason: (d) => (d.exists ? "Committed IDs are immutable." : null),
              validate: (_v, d) => validateTunnelBarrierDraft(d).id ?? null,
            },
            {
              type: "switch",
              key: "enabled",
              label: "Enabled",
            },
            {
              type: "custom",
              wide: true,
              render: (ctx) => (
                <SurfaceSelectorEditor
                  axis={ctx.draft.selectorAxis}
                  error={validateTunnelBarrierDraft(ctx.draft).surfaceSelector}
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
          id: "tb-conductance",
          title: "Barrier conductance, TMR & breakdown (SI)",
          icon: Sliders,
          defaultOpen: true,
          rows: [
            {
              type: "text",
              key: "raP",
              label: "RA_P (Ohm m^2)",
              mono: true,
              validate: (_v, d) => validateTunnelBarrierDraft(d).raP ?? null,
            },
            {
              type: "text",
              key: "tmr0",
              label: "Zero-bias TMR_0",
              mono: true,
              validate: (_v, d) => validateTunnelBarrierDraft(d).tmr0 ?? null,
            },
            {
              type: "text",
              key: "vHalf",
              label: "V_half (V)",
              mono: true,
              validate: (_v, d) => validateTunnelBarrierDraft(d).vHalf ?? null,
            },
            {
              type: "text",
              key: "vBreakdown",
              label: "V_breakdown (V)",
              mono: true,
              validate: (_v, d) => validateTunnelBarrierDraft(d).vBreakdown ?? null,
            },
            {
              type: "text",
              key: "barrierThicknessM",
              label: "Barrier thickness (m)",
              mono: true,
            },
            {
              type: "select",
              key: "barrierFormulation",
              label: "Barrier formulation",
              options: [
                { value: "broken_h1_robin", label: "Broken H1 Robin" },
                { value: "volumetric_effective_sigma", label: "Volumetric effective sigma" },
              ],
            },
            {
              type: "select",
              key: "refreshMode",
              label: "Conductance refresh mode",
              options: [
                { value: "per_rk_stage", label: "Per RK stage" },
                { value: "unit_bias_linear_scaling", label: "Unit bias linear scaling" },
                { value: "magnetization_threshold", label: "Magnetization threshold" },
              ],
            },
            {
              type: "select",
              key: "breakdownPolicy",
              label: "Breakdown policy",
              options: [
                { value: "abort_stage", label: "Abort stage" },
                { value: "warn_and_record", label: "Warn and record" },
              ],
            },
            {
              type: "switch",
              key: "reactionOnReference",
              label: "Reaction torque on reference layer",
            },
          ],
        },
        {
          id: "tb-torkance",
          title: "BDR polynomial & Slonczewski torkance coefficients",
          icon: ShieldCheck,
          defaultOpen: false,
          rows: [
            { type: "text", key: "bdrC1P", label: "BDR c1_P", mono: true },
            { type: "text", key: "bdrC1Ap", label: "BDR c1_AP", mono: true },
            { type: "text", key: "bdrC2P", label: "BDR c2_P", mono: true },
            { type: "text", key: "bdrC2Ap", label: "BDR c2_AP", mono: true },
            { type: "text", key: "torkanceDlA1", label: "DL a1", mono: true },
            { type: "text", key: "torkanceDlA2", label: "DL a2", mono: true },
            { type: "text", key: "torkanceFlB0", label: "FL b0", mono: true },
            { type: "text", key: "torkanceFlB1", label: "FL b1", mono: true },
            { type: "text", key: "torkanceFlB2", label: "FL b2", mono: true },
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
      buildJsonPreview={buildTunnelBarrier}
      capabilityAllowed={session.capability.authoring_allowed}
      family="tunnel_barrier"
      hasConflict={hasConflict}
      heading={liveDraft.id || "Tunnel Barrier"}
      icon={Layers}
      items={items}
      kindLabel="Tunnel Barrier"
      newOptionLabel="New tunnel barrier"
      pinnedByRef={pinnedByRef}
      selectedId={selectedId}
      selection={selection}
      spec={spec}
      specId="physics.tunnel-barrier"
      onDelete={handleDelete}
      onDraftChange={setLiveDraft}
      onRefresh={() => res.refetch()}
      onResetConflict={() => setHasConflict(false)}
      onSelectId={setLocalId}
    />
  );
}
