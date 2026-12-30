"use client";

import {
  Activity,
  Box,
  Layers,
  Ruler,
  Settings2,
  ShieldCheck,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";

import {
  MODEL_GEOMETRY_DIAGNOSTICS_PATH,
  MODEL_GEOMETRY_VALIDATION_PATH,
  MODEL_READINESS_PATH,
} from "@/kernel/api/apiPaths";
import { takePendingSharedDomainHistoryDraft } from "@/kernel/authoring/meshBuildHistoryRestore";
import { createCommandContext } from "@/kernel/commands/commandContext";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { useKernel } from "@/kernel/KernelContext";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import * as meshPolicyResourceCache from "@/kernel/resources/meshPolicyResourceCache";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import * as sessionStatusHooks from "@/kernel/resources/useSessionStatus";
import {
  SpecInspectorHost,
  type InspectorPanelProps,
  type InspectorSpec,
} from "@/modules/inspector/shared";
import { resolveMeshBuildFreshness } from "@/shared/domain/mesh/meshBuildFreshness";
import { resolveMeshEditorCapabilities } from "@/shared/domain/mesh/meshEditorCapabilityModel";
import { extractSceneAutomaticMesh, hasExplicitDomainMesh } from "@/shared/domain/mesh/meshPreflightChecks";
import { normalizeMeshGeometryDiagnostics, normalizeMeshQualityStatistics } from "@/shared/domain/mesh/qualityStatistics";
import { currentQualityGeneration } from "@/shared/domain/mesh/meshQualityRefinement";
import { Button } from "@/shared/ui/Button";

import {
  formatCountClean,
  MeshEditorCapabilitiesSpecView,
  MeshGeometryDiagnosticsView,
  MixedTopologyProvenanceSpecView,
  sanitizeMeshDisplayText,
} from "../../panels/mesh-details/MeshQualityAndHistorySpecViews";
import { resolveMeshTopologyCounts } from "../../panels/mesh-details/meshTopologyCounts";
import { resolveMixedTopologyPresentation } from "../../panels/mesh-details/MixedTopologyProvenanceSection.model";
import {
  buildSharedDomainPolicyConfig,
  draftFromEffectiveSharedDomainResource,
  draftFromSharedDomainResource,
  formatPolicyJson,
  type SharedDomainPolicyDraft,
} from "../../panels/mesh-details/sharedDomainMeshPolicyDraft";
import { recordField } from "../../panels/MeshResourceView";
import {
  asNumber,
  asRecord,
  formatLengthSmart,
  SESSION_STATUS_KEY,
  useSafeMeshCapabilitiesResource,
} from "./meshShared";

export interface SharedDomainSpecDraft {
  hMax: string;
  hMin: string;
  growthRate: string;
  curvatureFactor: string;
  enableNarrowRegionRefinement: boolean;
  elementsAcrossThickness: string;
  narrowRegionResolution: string;
  optimize: boolean;
  optimizeMethod: string;
  order: string;
  configText: string;
}

export function MeshSharedDomainInspectorSpecPanel({
  selection,
}: InspectorPanelProps): ReactNode {
  const kernel = useKernel();
  const sessionScopeKey =
    sessionRequestScopeKey(sessionStatusHooks.useSessionResourceIdentity()) ?? undefined;
  const sessionStatusData = sessionStatusHooks.useSessionStatusSelector((s) => s.data);

  const scene = geometryLifecycleResources.useSceneResource();
  const policy = geometryLifecycleResources.useMeshSharedDomainPolicyResource();
  const manifest = geometryLifecycleResources.useMeshSharedDomainManifestResource();
  const summary = geometryLifecycleResources.useMeshSummaryResource();
  const semantics = geometryLifecycleResources.useMeshSemanticsResource();
  const activeBuild = geometryLifecycleResources.useMeshBuildCurrent();
  const sharedReport = geometryLifecycleResources.useMeshSharedDomainReportResource();
  const capabilities = useSafeMeshCapabilitiesResource();
  const [restoredOverrides, setRestoredOverrides] = useState<
    Partial<SharedDomainSpecDraft> | undefined
  >(undefined);
  const [restoredBanner, setRestoredBanner] = useState<string | null>(null);

  const executeBuildSharedDomain = useCallback(() => {
    void kernel.commands.execute(
      "mesh.build-shared-domain",
      createCommandContext("inspector", kernel, {
        resourceData: {
          ...(sessionStatusData ? { [SESSION_STATUS_KEY]: sessionStatusData } : {}),
          ...(scene.data
            ? { [geometryLifecycleResources.SCENE_RESOURCE_KEY]: scene.data }
            : {}),
          ...(capabilities.data
            ? {
                [geometryLifecycleResources.MESH_CAPABILITIES_RESOURCE_KEY]:
                  capabilities.data,
              }
            : {}),
        },
        sessionScopeKey: sessionScopeKey ?? null,
        sourceDetail: "mesh.shared-domain.footer",
      }),
    );
  }, [capabilities.data, kernel, scene.data, sessionScopeKey, sessionStatusData]);

  const baseline = useMemo<SharedDomainSpecDraft>(() => {
    const parsed = draftFromSharedDomainResource(policy.data ?? null);
    return {
      configText: parsed.configText,
      curvatureFactor: parsed.curvatureFactor,
      elementsAcrossThickness: parsed.elementsAcrossThickness || "2",
      enableNarrowRegionRefinement: Boolean(parsed.enableNarrowRegionRefinement),
      growthRate: parsed.growthRate,
      hMax: parsed.hMax,
      hMin: parsed.hMin,
      narrowRegionResolution: parsed.narrowRegionResolution,
      optimize: parsed.optimize,
      optimizeMethod: parsed.optimizeMethod || "Netgen",
      order: parsed.order || "1",
    };
  }, [policy.data]);

  useEffect(() => {
    if (!kernel?.bus?.on) return undefined;
    const restoreDraft = (
      event: KernelEventMap["mesh:build-history-restore-requested"],
      pending = false,
    ) => {
      const target = String(event.meshTarget ?? "");
      if (
        (!pending && !/^(study_domain|shared_domain)$/.test(target)) ||
        !event.snapshot ||
        !Object.prototype.hasOwnProperty.call(event.snapshot, "shared_domain")
      ) {
        return;
      }
      const restoredCfg = asRecord(event.snapshot.shared_domain);
      const parsed = draftFromSharedDomainResource({
        config: restoredCfg,
        effective_config: asRecord(asRecord(policy.data)?.effective_config),
        revision: policy.data?.revision,
      });
      setRestoredOverrides({
        configText: parsed.configText,
        curvatureFactor: parsed.curvatureFactor,
        elementsAcrossThickness: parsed.elementsAcrossThickness || "2",
        enableNarrowRegionRefinement: Boolean(parsed.enableNarrowRegionRefinement),
        growthRate: parsed.growthRate,
        hMax: parsed.hMax,
        hMin: parsed.hMin,
        narrowRegionResolution: parsed.narrowRegionResolution,
        optimize: parsed.optimize,
        optimizeMethod: parsed.optimizeMethod || "Netgen",
        order: parsed.order || "1",
      });
      setRestoredBanner(
        `Build ${event.buildId ?? event.entryId} restored into Shared-Domain mesh draft. Click Apply to commit before rebuilding.`,
      );
    };
    const offRestore = kernel.bus.on("mesh:build-history-restore-requested", restoreDraft);
    if (policy.status === "ready") {
      const pending = takePendingSharedDomainHistoryDraft(kernel);
      if (pending) restoreDraft(pending, true);
      kernel.bus.emit?.("mesh:build-history-editor-ready", {
        target: "shared_domain",
      });
    }
    return () => {
      offRestore();
    };
  }, [kernel, policy.data, policy.status]);

  const counts = useMemo(
    () => resolveMeshTopologyCounts(manifest.data?.topology_counts),
    [manifest.data?.topology_counts],
  );

  const meshStatistics =
    asRecord(asRecord(semantics.data)?.mesh_build_diagnostics)?.mesh_statistics ??
    asRecord(asRecord(sharedReport.data)?.report)?.mesh_statistics ??
    null;
  const currentGeneration = currentQualityGeneration(
    sessionStatusData, manifest.status === "ready" && !manifest.refreshError ? manifest.data : null,
  );
  const geometry = useMemo(
    () => normalizeMeshGeometryDiagnostics(meshStatistics, currentGeneration),
    [meshStatistics, currentGeneration],
  );
  const qualityStats = useMemo(
    () => normalizeMeshQualityStatistics(meshStatistics),
    [meshStatistics],
  );

  const mixedTopology = useMemo(
    () =>
      resolveMixedTopologyPresentation({
        buildReport:
          activeBuild.data?.shared_domain_build_report ??
          asRecord(asRecord(semantics.data)?.solver_mesh)?.build_report ??
          asRecord(sharedReport.data)?.report,
        manifest: manifest.data,
        rejectionEvidence: activeBuild.data?.mixed_layer_topology_rejection,
      }),
    [activeBuild.data, manifest.data, semantics.data, sharedReport.data],
  );

  const editorCapabilities = useMemo(
    () => resolveMeshEditorCapabilities(capabilities.data),
    [capabilities.data],
  );

  const handleAfterFieldChange = useCallback(
    <K extends keyof SharedDomainSpecDraft & string>(
      key: K,
      value: SharedDomainSpecDraft[K],
      helpers: {
        draft: SharedDomainSpecDraft;
        patchDraft: (partial: Partial<SharedDomainSpecDraft>) => void;
      },
    ) => {
      if (key === "configText") return;
      const merged: SharedDomainPolicyDraft = {
        authoredPresent: true,
        configText: helpers.draft.configText,
        curvatureFactor: helpers.draft.curvatureFactor,
        elementsAcrossThickness: helpers.draft.elementsAcrossThickness,
        enableNarrowRegionRefinement: helpers.draft.enableNarrowRegionRefinement,
        growthRate: helpers.draft.growthRate,
        hMax: helpers.draft.hMax,
        hMin: helpers.draft.hMin,
        narrowRegionResolution: helpers.draft.narrowRegionResolution,
        optimize: helpers.draft.optimize,
        optimizeMethod: helpers.draft.optimizeMethod,
        order: helpers.draft.order,
        [key]: value,
      };
      const built = buildSharedDomainPolicyConfig(merged);
      if (built.ok) {
        helpers.patchDraft({ configText: formatPolicyJson(built.config) });
      }
    },
    [],
  );

  const spec = useMemo<InspectorSpec<SharedDomainSpecDraft>>(() => {
    const manifestRec = manifest.data;
    const automaticMesh = extractSceneAutomaticMesh(scene.data);
    const imported = hasExplicitDomainMesh(scene.data);
    const summaryHmax = asNumber(
      asRecord(asRecord(summary.data)?.mesh_summary)?.hmax,
    );
    const freshness = resolveMeshBuildFreshness({
      activeBuild: asRecord(activeBuild.data?.active_build),
      manifest: asRecord(manifestRec),
      sceneRevision: scene.data?.revision ?? null,
      statusMeshRevision: sessionStatusData?.resources?.mesh_revision ?? null,
    });
    const isStale = freshness.state === "stale";
    return {
      id: "mesh.shared-domain",
      header: {
        breadcrumbs: [
          {
            id: "mesh",
            label: "Mesh",
            selection: {
              kind: "mesh.root",
              label: "Mesh",
              nodeId: "model:mesh",
              objectId: null,
              ref: null,
            },
          },
          { id: "shared", label: "Shared Domain" },
        ],
        canFitView: true,
      },
      identity: {
        domain: "mesh",
        entityId: "model:mesh:shared-domain",
        icon: Layers,
        kindLabel: "Shared-domain FEM assembly",
        statePill: () =>
          isStale
            ? { label: "Stale — rebuild required", tone: "warn" }
            : freshness.state === "building"
              ? { label: "Building…", tone: "info" }
              : manifestRec
                ? { label: "Realized", tone: "ok" }
                : { label: "Not built", tone: "neutral" },
        title: () => "Shared-Domain Mesh",
      },
      notices: () => {
        const list = [];
        if (restoredBanner) {
          list.push({
            id: "restored-shared-domain",
            text: restoredBanner,
            title: "Staged policy draft updated",
            tone: "info" as const,
          });
        }
        if (isStale) {
          list.push({
            id: "shared-domain-stale",
            text: `Mesh is stale relative to scene revision ${scene.data?.revision ?? "current"}; rebuild required.`,
            title: "Rebuild required",
            tone: "warn" as const,
          });
        }
        return list;
      },
      facts: (d) => [
        {
          id: "hmax",
          label: imported ? "Source" : "Global h_max",
          value: imported ? "Mesh file" :
            d.hMax === "auto" || (automaticMesh.active && !formatLengthSmart(asNumber(d.hMax)))
              ? summaryHmax !== null
                ? `Auto (${formatLengthSmart(summaryHmax)})`
                : d.hMax === "auto"
                  ? "Auto"
                  : "Automatic"
              : formatLengthSmart(asNumber(d.hMax)),
        },
        {
          id: "nodes",
          label: "Nodes",
          value:
            counts?.node_count != null
              ? counts.node_count.toLocaleString("en-US")
              : null,
        },
        {
          id: "elements",
          label: "Elements",
          value:
            counts?.element_count != null
              ? counts.element_count.toLocaleString("en-US")
              : null,
        },
        {
          id: "parts",
          label: "Mesh parts",
          value:
            manifestRec?.mesh_parts != null
              ? String(manifestRec.mesh_parts.length)
              : null,
        },
      ],
      sections: [
        {
          defaultOpen: true,
          footer: (ctx) => (
            <div className="flex flex-wrap gap-2">
              {!imported && (
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => {
                  const policyEffective = asRecord(
                    asRecord(policy.data)?.effective_config,
                  );
                  const eff = draftFromEffectiveSharedDomainResource(
                    policy.data
                      ? {
                          config: policyEffective ?? policy.data.config ?? null,
                          effective_config: policyEffective ?? null,
                          revision: policy.data.revision,
                        }
                      : null,
                  );
                  ctx.patchDraft({
                    configText: eff.configText,
                    curvatureFactor: eff.curvatureFactor,
                    elementsAcrossThickness: eff.elementsAcrossThickness || "2",
                    enableNarrowRegionRefinement: Boolean(eff.enableNarrowRegionRefinement),
                    growthRate: eff.growthRate,
                    hMax: eff.hMax,
                    hMin: eff.hMin,
                    narrowRegionResolution: eff.narrowRegionResolution,
                    optimize: eff.optimize,
                    optimizeMethod: eff.optimizeMethod || "Netgen",
                    order: eff.order || "1",
                  });
                }}
              >
                Load Effective Defaults
              </Button>
              )}
              <Button
                size="sm"
                type="button"
                variant="primary"
                onClick={() => {
                  executeBuildSharedDomain();
                }}
              >
                {manifestRec ? "Rebuild Shared-Domain Mesh" : "Build Shared-Domain Mesh"}
              </Button>
            </div>
          ),
          icon: Ruler,
          id: "shared-domain-policy",
          rows: imported ? [
            {
              type: "custom",
              wide: true,
              render: () => <p>The file defines the mesh. CAD sizing does not change imported cells.</p>,
            },
          ] : [
            {
              hint: "Positive length in meters or 'auto'",
              key: "hMax",
              label: "Global max element size (m)",
              mono: true,
              placeholder: "e.g. 5e-9 or auto",
              symbol: (
                <>
                  h<sub>max</sub>
                </>
              ),
              type: "text",
              validate: (val, d) => {
                const trimmed = val.trim();
                if (!trimmed || trimmed.toLowerCase() === "auto") return null;
                const parsedMax = Number(trimmed);
                if (!Number.isFinite(parsedMax) || parsedMax <= 0) {
                  return "h_max must be greater than 0 or 'auto'.";
                }
                const parsedMin = Number(d.hMin.trim());
                if (d.hMin.trim() && Number.isFinite(parsedMin) && parsedMax < parsedMin) {
                  return "h_max must be greater than or equal to h_min.";
                }
                return null;
              },
            },
            {
              key: "hMin",
              label: "Global min element size (m)",
              mono: true,
              placeholder: "e.g. 1e-9",
              symbol: (
                <>
                  h<sub>min</sub>
                </>
              ),
              type: "text",
              validate: (val, d) => {
                const trimmed = val.trim();
                if (!trimmed) return null;
                const parsedMin = Number(trimmed);
                if (!Number.isFinite(parsedMin) || parsedMin <= 0) {
                  return "h_min must be greater than 0.";
                }
                const maxTrimmed = d.hMax.trim();
                if (maxTrimmed && maxTrimmed.toLowerCase() !== "auto") {
                  const parsedMax = Number(maxTrimmed);
                  if (Number.isFinite(parsedMax) && parsedMax < parsedMin) {
                    return "h_min cannot exceed h_max.";
                  }
                }
                return null;
              },
            },
            {
              key: "growthRate",
              label: "Element growth rate",
              mono: true,
              placeholder: "e.g. 1.3",
              symbol: <>g</>,
              type: "text",
            },
            {
              key: "curvatureFactor",
              label: "Curvature factor",
              mono: true,
              placeholder: "e.g. 0.2",
              symbol: <>&kappa;</>,
              type: "text",
            },
            {
              key: "enableNarrowRegionRefinement",
              label: "Enable narrow-region refinement",
              structural: true,
              type: "switch",
            },
            {
              key: "elementsAcrossThickness",
              label: "Elements across thickness",
              mono: true,
              placeholder: "2",
              showWhen: (d) => d.enableNarrowRegionRefinement,
              type: "text",
              validate: (val, d) => {
                if (!d.enableNarrowRegionRefinement) return null;
                const n = Number(val.trim());
                return !val.trim() || !Number.isInteger(n) || n < 1
                  ? "Elements across thickness must be an integer >= 1."
                  : null;
              },
            },
            {
              key: "narrowRegionResolution",
              label: "Narrow region resolution",
              mono: true,
              placeholder: "e.g. 2",
              showWhen: (d) => d.enableNarrowRegionRefinement || Boolean(d.narrowRegionResolution.trim()),
              type: "text",
            },
            {
              hint: "Set geometry and magnetization orders separately in Study → Execution.",
              key: "order",
              label: "Connectivity order",
              options: [
                { label: "P1 Linear (1)", value: "1" },
                { disabledReason: "Quadratic connectivity is unavailable.", label: "Legacy order (2)", value: "2" },
              ],
              type: "select",
            },
            {
              key: "optimize",
              label: "Optimize tetrahedral quality",
              structural: true,
              type: "switch",
            },
            {
              key: "optimizeMethod",
              label: "Gmsh optimizer",
              options: [
                { label: "Netgen", value: "Netgen" },
                { disabledReason: "HighOrder requires quadratic connectivity.", label: "HighOrder", value: "HighOrder" },
                { label: "Relocate3D", value: "Relocate3D" },
              ],
              showWhen: (d) => d.optimize,
              type: "select",
              validate: (val, _d) =>
                val === "HighOrder"
                  ? "HighOrder requires quadratic connectivity. Select Netgen or Relocate3D."
                  : null,
            },
          ],
          title: imported ? "Imported mesh" : "Shared-domain mesh policy",
        },
        {
          defaultOpen: true,
          icon: ShieldCheck,
          id: "solver-mesh-identity",
          rows: [
            {
              format: () => manifestRec?.mesh_name ?? "Not built",
              label: "Mesh name",
              type: "readonly",
            },
            {
              format: () => manifestRec?.mesh_id ?? "None",
              label: "Mesh ID",
              mono: true,
              type: "readonly",
            },
            {
              format: () => manifestRec?.generation_id ?? "No generation",
              label: "Generation",
              mono: true,
              type: "readonly",
            },
            {
              format: () =>
                sanitizeMeshDisplayText(manifestRec?.domain_mesh_mode, "shared-domain"),
              label: "Domain mode",
              type: "readonly",
            },
            {
              format: () =>
                manifestRec?.source_scene_revision != null
                  ? String(manifestRec.source_scene_revision)
                  : "Not published",
              label: "Source scene revision",
              mono: true,
              type: "readonly",
            },
            {
              format: () =>
                manifestRec?.geometry_realization_revision != null
                  ? String(manifestRec.geometry_realization_revision)
                  : "Not published",
              label: "Geometry realization revision",
              mono: true,
              type: "readonly",
            },
            {
              format: () => String(manifestRec?.mesh_parts?.length ?? 0),
              label: "Mesh parts",
              mono: true,
              type: "readonly",
            },
            {
              format: () => String(manifestRec?.object_segments?.length ?? 0),
              label: "Object segments",
              mono: true,
              type: "readonly",
            },
            {
              format: () => String(manifestRec?.regions?.length ?? 0),
              label: "Regions",
              mono: true,
              type: "readonly",
            },
          ],
          title: "Solver mesh identity",
        },
        {
          defaultOpen: true,
          icon: Layers,
          id: "mesh-counts-extents",
          rows: [
            {
              format: () => formatCountClean(counts?.node_count),
              label: "Nodes",
              mono: true,
              type: "readonly",
            },
            {
              format: () => formatCountClean(counts?.element_count),
              label: "Elements",
              mono: true,
              type: "readonly",
            },
            {
              format: () => formatCountClean(counts?.boundary_face_count),
              label: "Boundary faces",
              mono: true,
              type: "readonly",
            },
            {
              format: () => (counts ? "Shared-domain manifest" : "Not published"),
              label: "Count source",
              type: "readonly",
            },
            {
              format: () =>
                formatLengthSmart(
                  qualityStats?.edgeLength?.min ??
                    asNumber(recordField(asRecord(meshStatistics), "min_edge_length")),
                ) ?? "Not published",
              label: "Min edge",
              mono: true,
              type: "readonly",
            },
            {
              format: () =>
                formatLengthSmart(
                  qualityStats?.edgeLength?.max ??
                    asNumber(recordField(asRecord(meshStatistics), "max_edge_length")),
                ) ?? "Not published",
              label: "Max edge",
              mono: true,
              type: "readonly",
            },
            {
              format: () =>
                formatLengthSmart(
                  qualityStats?.edgeLength?.mean ??
                    asNumber(recordField(asRecord(meshStatistics), "mean_edge_length")),
                ) ?? "Not published",
              label: "Mean edge",
              mono: true,
              type: "readonly",
            },
          ],
          title: "Counts & extents",
        },
        {
          defaultOpen: true,
          icon: Box,
          id: "mesh-geometry",
          rows: [{
            render: () => geometry && <MeshGeometryDiagnosticsView geometry={geometry} />,
            type: "custom",
            wide: true,
          }],
          showWhen: () => geometry !== null,
          title: "Geometry mapping",
        },
        {
          defaultOpen: true,
          icon: Activity,
          id: "mixed-topology-provenance",
          rows: [
            {
              render: () => <MixedTopologyProvenanceSpecView model={mixedTopology} />,
              type: "custom",
              wide: true,
            },
          ],
          showWhen: () => mixedTopology.visible,
          title: "Mixed-topology provenance",
        },
        {
          defaultOpen: false,
          icon: Box,
          id: "viewport-delivery",
          rows: [
            {
              format: () =>
                summary.data?.revision != null
                  ? String(summary.data.revision)
                  : "Not published",
              label: "Backend mesh revision",
              mono: true,
              type: "readonly",
            },
            {
              format: () => manifestRec?.generation_id ?? "Not published",
              label: "Generation",
              mono: true,
              type: "readonly",
            },
            {
              format: () => sanitizeMeshDisplayText(manifest.status, "ready"),
              label: "Manifest state",
              type: "readonly",
            },
            {
              format: () => "Tracked in Mesh Jobs",
              label: "Viewport acknowledgement",
              type: "readonly",
            },
          ],
          title: "Viewport delivery",
        },
        {
          defaultOpen: false,
          icon: Settings2,
          id: "editor-capabilities",
          rows: [
            {
              render: () => <MeshEditorCapabilitiesSpecView model={editorCapabilities} />,
              type: "custom",
              wide: true,
            },
          ],
          title: "Mesh editor capabilities",
        },
      ],
      commitBar: {
        cleanMessage: () => imported ? "Build reads the attached mesh file" :
          isStale
            ? `Mesh is stale relative to scene revision ${scene.data?.revision ?? "current"}; rebuild required.`
            : "Shared-domain mesh policy is synchronized",
        mode: "staged",
        onApply: async (draft) => {
          const built = buildSharedDomainPolicyConfig({
            authoredPresent: true,
            configText: draft.configText,
            curvatureFactor: draft.curvatureFactor,
            elementsAcrossThickness: draft.elementsAcrossThickness,
            enableNarrowRegionRefinement: draft.enableNarrowRegionRefinement,
            growthRate: draft.growthRate,
            hMax: draft.hMax,
            hMin: draft.hMin,
            narrowRegionResolution: draft.enableNarrowRegionRefinement
              ? draft.narrowRegionResolution
              : "",
            optimize: draft.optimize,
            optimizeMethod: draft.optimizeMethod || "Netgen",
            order: draft.order,
          });
          if (!built.ok) {
            throw new Error(built.error);
          }
          const next = await kernel.api.meshing.sharedDomain.replacePolicy(
            { config: built.config },
            sessionScopeKey ? { sessionScopeKey } : undefined,
          );
          const nextRev =
            typeof next?.revision === "number" ? next.revision : `w5:${Date.now()}`;
          if (sessionScopeKey && next && typeof next.revision === "number") {
            meshPolicyResourceCache.publishCommittedMeshPolicyResource?.(
              kernel.resources,
              geometryLifecycleResources.MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY,
              sessionScopeKey,
              next,
              kernel.api.resourceCacheScope,
            );
          }
          kernel.resources.invalidate(
            geometryLifecycleResources.MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY,
            nextRev,
          );
          const sharedPolicyMutationToken = `mesh-policy:shared-domain:${String(nextRev)}:${Date.now()}`;
          kernel.resources.invalidate(
            geometryLifecycleResources.MESH_UNIVERSE_POLICY_RESOURCE_KEY,
            nextRev,
          );
          kernel.resources.invalidate(
            geometryLifecycleResources.MESH_SEMANTICS_RESOURCE_KEY,
            sharedPolicyMutationToken,
          );
          kernel.resources.invalidate(
            MODEL_GEOMETRY_VALIDATION_PATH,
            `mesh-policy:shared-domain:${String(nextRev)}`,
          );
          kernel.resources.invalidate(
            MODEL_GEOMETRY_DIAGNOSTICS_PATH,
            `mesh-policy:shared-domain:${String(nextRev)}`,
          );
          kernel.resources.invalidate(
            MODEL_READINESS_PATH,
            `mesh-policy:shared-domain:${String(nextRev)}`,
          );
          kernel.resources.invalidate(
            geometryLifecycleResources.SCENE_RESOURCE_KEY,
            sharedPolicyMutationToken,
          );
          kernel.resources.invalidate(
            SESSION_STATUS_KEY,
            sharedPolicyMutationToken,
          );
          setRestoredBanner(null);
          setRestoredOverrides(undefined);
          return true;
        },
      },
    };
  }, [
    activeBuild.data?.active_build,
    counts,
    editorCapabilities,
    executeBuildSharedDomain,
    geometry,
    kernel,
    manifest.data,
    manifest.status,
    meshStatistics,
    mixedTopology,
    policy.data,
    qualityStats,
    scene.data,
    restoredBanner,
    sessionScopeKey,
    sessionStatusData?.resources?.mesh_revision,
    summary.data,
  ]);

  return (
    <SpecInspectorHost
      baseline={baseline}
      seedStagedOverrides={restoredOverrides}
      selection={selection}
      spec={spec}
      onAfterFieldChange={handleAfterFieldChange}
    />
  );
}
