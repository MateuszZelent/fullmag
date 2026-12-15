"use client";

import { Gauge, ShieldCheck } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, type ReactNode } from "react";

import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import * as geometryLifecycleResources from "@/kernel/resources/geometryLifecycleResources";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import * as sessionStatusHooks from "@/kernel/resources/useSessionStatus";
import {
  SpecInspectorHost,
  type InspectorPanelProps,
  type InspectorSpec,
} from "@/modules/inspector/shared";
import { resolveMeshQualityRefinementState } from "@/shared/domain/mesh/meshQualityRefinement";
import {
  normalizeMeshQualityStatistics,
  type MeshQualityHeatmapMetricId,
  type MeshQualityMetric,
  type MeshQualityStatistics,
  type MeshWorstElement,
} from "@/shared/domain/mesh/qualityStatistics";

import {
  MeshQualityStatisticsSpecView,
  QualityGatesSpecView,
  sanitizeMeshDisplayText,
} from "../../panels/mesh-details/MeshQualityAndHistorySpecViews";
import { resolveMixedCertificateQualityPresentation } from "../../panels/mesh-details/MeshQualityGatesSection.model";
import { resolveCurrentMixedCertificateQualityPresentation } from "../../panels/mesh-details/useMeshDetailsModel";
import type { MeshSizeDistributionHoverBin } from "../../panels/MeshQualityChart";
import { emitMeshSizeHistogramHover } from "../../panels/meshSizeHistogramHover";
import {
  asNumber,
  asRecord,
  asString,
  formatLengthSmart,
  useSafeMeshSharedDomainQualityResource,
  type JsonRecord,
} from "./meshShared";

export interface MeshQualityDraft {
  metric: "all" | "sicn" | "gamma" | "skewness" | "aspect_ratio";
}

function adaptQualityGatesStatisticsFallback(
  statsRec: JsonRecord | null,
): MeshQualityStatistics | null {
  if (!statsRec) return null;
  const normalized = normalizeMeshQualityStatistics(statsRec);
  if (normalized && normalized.metrics.length > 0) {
    return normalized;
  }
  const histograms = asRecord(statsRec.histograms);
  if (!histograms) return normalized;

  const metrics: MeshQualityMetric[] = [];
  for (const [id, label] of [
    ["sicn", "SICN"],
    ["gamma", "Gamma (γ)"],
    ["skewness", "Skewness"],
    ["aspect_ratio", "Aspect ratio"],
  ] as const) {
    const histRec = asRecord(histograms[id]);
    const rawBins = Array.isArray(histRec?.bins) ? histRec.bins : null;
    if (!rawBins || rawBins.length === 0) continue;
    const total = rawBins.reduce(
      (acc, b) => acc + (asNumber(asRecord(b)?.count) ?? 0),
      0,
    );
    const threshold = asNumber(histRec?.threshold);
    metrics.push({
      belowThresholdCount: null,
      belowThresholdFraction: null,
      histogram: rawBins.map((b) => {
        const br = asRecord(b) ?? {};
        const lo = asNumber(br.min) ?? asNumber(br.lo);
        const hi = asNumber(br.max) ?? asNumber(br.hi);
        const count = asNumber(br.count) ?? 0;
        return {
          count,
          fraction: total > 0 ? count / total : 0,
          hi,
          label:
            lo !== null && hi !== null
              ? `${lo.toFixed(2)}–${hi.toFixed(2)}`
              : asString(br.label) ?? "bin",
          lo,
        };
      }),
      id: id as MeshQualityMetric["id"],
      label,
      max: asNumber(histRec?.max) ?? null,
      mean: asNumber(histRec?.mean) ?? null,
      min: asNumber(histRec?.min) ?? asNumber(statsRec.min_quality),
      p05: asNumber(histRec?.p05) ?? asNumber(statsRec.p05_quality),
      threshold,
    });
  }

  if (metrics.length === 0) return normalized;
  const meanEdge = asNumber(statsRec.mean_edge_length_m);
  return {
    edgeLength:
      meanEdge !== null
        ? { max: null, mean: meanEdge, min: null, std: null }
        : null,
    elementCount: asNumber(statsRec.element_count),
    meshName: null,
    metrics,
    qualitySource: "quality-gates",
    sizeDistributions: normalized?.sizeDistributions ?? [],
    volumeRatio: null,
    warnings: normalized?.warnings ?? [],
    worstElements: normalized?.worstElements ?? [],
    worstElementsByMetric: normalized?.worstElementsByMetric ?? {
      gamma: [],
      sicn: [],
    },
  };
}

export function MeshQualityInspectorSpecPanel({
  selection,
}: InspectorPanelProps): ReactNode {
  const kernel = useKernel();
  const sessionScopeKey =
    sessionRequestScopeKey(sessionStatusHooks.useSessionResourceIdentity()) ?? undefined;
  const currentMeshRevision = sessionStatusHooks.useSessionStatusSelector(
    (s) => s.data?.resources?.mesh_revision ?? null,
  );

  const qualityGatesRes =
    geometryLifecycleResources.useMeshSharedDomainQualityGatesResource();
  const semanticsRes = geometryLifecycleResources.useMeshSemanticsResource();
  const sharedReportRes = geometryLifecycleResources.useMeshSharedDomainReportResource();
  const sharedQualityRes = useSafeMeshSharedDomainQualityResource();
  const manifestRes = geometryLifecycleResources.useMeshSharedDomainManifestResource();
  const summaryRes = geometryLifecycleResources.useMeshSummaryResource();

  const baseline = useMemo<MeshQualityDraft>(() => ({ metric: "all" }), []);

  const rawData = asRecord(qualityGatesRes.data);
  const gatesDataRevision = asNumber(rawData?.revision);
  const lastRefetchedGatesPairRef = useRef<string | null>(null);
  const refetchQualityGates = qualityGatesRes.refetch;
  useEffect(() => {
    if (
      currentMeshRevision === null ||
      qualityGatesRes.status !== "ready" ||
      gatesDataRevision === null ||
      gatesDataRevision === currentMeshRevision ||
      typeof refetchQualityGates !== "function"
    ) {
      return;
    }
    const pairKey = `${currentMeshRevision}:${gatesDataRevision}`;
    if (lastRefetchedGatesPairRef.current === pairKey) {
      return;
    }
    lastRefetchedGatesPairRef.current = pairKey;
    void refetchQualityGates();
  }, [
    currentMeshRevision,
    gatesDataRevision,
    qualityGatesRes.status,
    refetchQualityGates,
  ]);

  const mixedCertificate = useMemo(() => {
    if (rawData && Object.hasOwn(rawData, "revision")) {
      return resolveCurrentMixedCertificateQualityPresentation({
        currentMeshRevision,
        data: qualityGatesRes.data,
        resourceStatus: qualityGatesRes.status,
      });
    }
    return resolveMixedCertificateQualityPresentation(
      rawData?.mixed_certificate ?? rawData,
    );
  }, [currentMeshRevision, qualityGatesRes.data, qualityGatesRes.status, rawData]);

  const checks = useMemo(() => {
    const gatesObj = asRecord(rawData?.gates);
    const rawChecks = Array.isArray(gatesObj?.checks) ? gatesObj.checks : [];
    return rawChecks.map((entry, index) => {
      const c = asRecord(entry) ?? {};
      const rawStatus = (asString(c.status) ?? "pending").toLowerCase();
      const status: "pass" | "warn" | "failed" | "pending" =
        rawStatus.includes("fail") || rawStatus.includes("reject") || rawStatus.includes("err")
          ? "failed"
          : rawStatus.includes("warn")
            ? "warn"
            : rawStatus.includes("pass") || rawStatus === "ok" || rawStatus === "qualified"
              ? "pass"
              : "pending";
      return {
        id: asString(c.id) ?? `check_${index}`,
        status,
        value: sanitizeMeshDisplayText(c.value, "—"),
      };
    });
  }, [rawData?.gates]);

  const qualityStatistics = useMemo<MeshQualityStatistics | null>(() => {
    const extractRevision = (resource: unknown): number | null => {
      const rec = asRecord(resource);
      return asNumber(rec?.revision) ?? asNumber(rec?.mesh_revision);
    };
    const candidates: Array<{
      revision: number | null;
      stats: MeshQualityStatistics | null;
    }> = [
      {
        revision: extractRevision(semanticsRes.data),
        stats: normalizeMeshQualityStatistics(
          asRecord(asRecord(semanticsRes.data)?.mesh_build_diagnostics)?.mesh_statistics ?? null,
        ),
      },
      {
        revision: extractRevision(sharedReportRes.data),
        stats: normalizeMeshQualityStatistics(
          asRecord(asRecord(sharedReportRes.data)?.report)?.mesh_statistics ?? null,
        ),
      },
      {
        revision: extractRevision(sharedQualityRes.data),
        stats: normalizeMeshQualityStatistics(
          asRecord(sharedQualityRes.data)?.quality ?? null,
        ),
      },
      {
        revision: extractRevision(rawData),
        stats: adaptQualityGatesStatisticsFallback(asRecord(rawData?.statistics)),
      },
    ];
    // Prefer candidates explicitly stamped with currentMeshRevision so a stale
    // semantics or quality projection never overrides the current build (MO-6).
    if (currentMeshRevision !== null) {
      const exactWithMetrics = candidates.find(
        (candidate) =>
          candidate.revision === currentMeshRevision &&
          candidate.stats !== null &&
          candidate.stats.metrics.length > 0,
      );
      if (exactWithMetrics?.stats) return exactWithMetrics.stats;
    }
    const eligible = candidates.filter(
      (candidate) =>
        currentMeshRevision === null ||
        candidate.revision === null ||
        candidate.revision === currentMeshRevision,
    );
    const firstWithMetrics = eligible.find(
      (candidate) => candidate.stats !== null && candidate.stats.metrics.length > 0,
    );
    if (firstWithMetrics?.stats) return firstWithMetrics.stats;
    const firstNonNull = eligible.find((candidate) => candidate.stats !== null);
    return firstNonNull?.stats ?? null;
  }, [
    currentMeshRevision,
    rawData,
    semanticsRes.data,
    sharedQualityRes.data,
    sharedReportRes.data,
  ]);

  const refinementState = useMemo(
    () => resolveMeshQualityRefinementState(qualityStatistics),
    [qualityStatistics],
  );

  useEffect(() => {
    const currentGenerationId = manifestRes.data?.generation_id;
    const currentSelection = kernel.selection?.get?.();
    if (
      currentSelection?.ref?.type === "mesh-quality-element" &&
      currentSelection.ref.generationId &&
      currentGenerationId &&
      currentSelection.ref.generationId !== currentGenerationId
    ) {
      kernel.selection.clear?.("mesh");
    }
  }, [kernel.selection, manifestRes.data?.generation_id]);

  const handleSelectMetric = useCallback(
    (metric: MeshQualityHeatmapMetricId) => {
      const nodeId = `model:mesh:quality:${metric}`;
      kernel.selection?.set?.(
        {
          kind: "mesh.quality",
          label: `Mesh quality ${metric.toUpperCase()}`,
          nodeId,
          objectId: null,
          ref: {
            kind: "mesh.quality.metric",
            metric,
            nodeId,
            type: "mesh-quality-metric",
            visualizationTargetId: `mesh:quality:metric:${metric}`,
          },
        },
        "mesh",
      );
      kernel.layout?.setActiveTab?.("mesh");
    },
    [kernel.layout, kernel.selection],
  );

  const handleSelectWorstElement = useCallback(
    (element: MeshWorstElement) => {
      const nodeId = `model:mesh:quality:element:${element.elementIndex}`;
      kernel.selection?.set?.(
        {
          kind: "mesh.quality",
          label: `Worst mesh element ${element.elementIndex}`,
          nodeId,
          objectId: null,
          ref: {
            artifactId: manifestRes.data?.mesh_id ?? null,
            centroid: element.centroid,
            elementIndex: element.elementIndex,
            generationId: manifestRes.data?.generation_id ?? null,
            kind: "mesh.quality.element",
            meshRevision: asNumber(summaryRes.data?.revision),
            metric: "gamma",
            nodeId,
            type: "mesh-quality-element",
            visualizationTargetId: `mesh:quality:element:${element.elementIndex}`,
          },
        },
        "mesh",
      );
      kernel.layout?.setActiveTab?.("mesh");
    },
    [
      kernel.layout,
      kernel.selection,
      manifestRes.data?.generation_id,
      manifestRes.data?.mesh_id,
      summaryRes.data?.revision,
    ],
  );

  const handleRefineWorstElement = useCallback(() => {
    if (!refinementState.plan) return;
    void kernel.commands.execute(
      "mesh.refine-worst-quality-element",
      createCommandContext("inspector", kernel, {
        sessionScopeKey: sessionScopeKey ?? null,
        sourceDetail: "mesh.quality",
      }),
      {
        elementIndex: refinementState.plan.elementIndex,
        meshOptions: refinementState.plan.meshOptions,
      },
    );
  }, [kernel, refinementState.plan, sessionScopeKey]);

  const handleHoverSizeBin = useCallback(
    (bin: MeshSizeDistributionHoverBin | null) => {
      emitMeshSizeHistogramHover({
        bin,
        kernel,
        scope: { kind: "all" },
      });
    },
    [kernel],
  );

  const statsRec = asRecord(rawData?.statistics);
  const manifestTopology = asRecord(asRecord(manifestRes.data)?.topology_counts);
  const manifestElementCount =
    asNumber(manifestTopology?.element_count) ??
    asNumber(asRecord(manifestRes.data)?.element_count);
  const minQuality =
    qualityStatistics?.metrics[0]?.min ?? asNumber(statsRec?.min_quality);
  const p05Quality =
    qualityStatistics?.metrics[0]?.p05 ?? asNumber(statsRec?.p05_quality);
  const meanEdgeM =
    qualityStatistics?.edgeLength?.mean ?? asNumber(statsRec?.mean_edge_length_m);
  const elementCount =
    qualityStatistics?.elementCount ??
    asNumber(statsRec?.element_count) ??
    manifestElementCount;

  const hasFailure =
    mixedCertificate.status === "rejected" ||
    mixedCertificate.familyGates.some((g) => g.status === "failed") ||
    checks.some((c) => c.status === "failed");
  const hasWarning = checks.some((c) => c.status === "warn");
  const hasPassedCheck = checks.some((c) => c.status === "pass");

  const cellFamilyCounts = useMemo(() => {
    const manifestRecord = asRecord(manifestRes.data);
    const reportRecord =
      asRecord(asRecord(sharedReportRes.data)?.report) ??
      asRecord(sharedReportRes.data);
    const topology = asRecord(manifestRecord?.topology_counts);
    const reportCounts = asRecord(reportRecord?.element_counts_by_type);
    const manifestCounts = asRecord(manifestRecord?.element_counts_by_type);
    const totals = { hex8: 0, prism6: 0, pyramid5: 0, tet4: 0, tet10: 0 };
    const meshParts = Array.isArray(manifestRecord?.mesh_parts)
      ? manifestRecord.mesh_parts
      : [];
    for (const part of meshParts) {
      const partRec = asRecord(part);
      const counts = asRecord(partRec?.element_counts_by_type);
      if (!counts) continue;
      totals.hex8 += asNumber(counts.hex8) ?? asNumber(counts.hex) ?? 0;
      totals.prism6 += asNumber(counts.prism6) ?? asNumber(counts.prism) ?? 0;
      totals.pyramid5 += asNumber(counts.pyramid5) ?? asNumber(counts.pyramid) ?? 0;
      totals.tet4 += asNumber(counts.tet4) ?? asNumber(counts.tet) ?? 0;
      totals.tet10 += asNumber(counts.tet10) ?? 0;
    }
    const resolveCount = (keys: readonly string[], partTotal: number): number => {
      for (const source of [reportCounts, manifestCounts, topology]) {
        if (!source) continue;
        for (const key of keys) {
          const value = asNumber(source[key]);
          if (value !== null) return value;
        }
      }
      return partTotal;
    };
    return {
      hex8: resolveCount(["hex8", "hex8_count", "hex_count", "hex"], totals.hex8),
      prism6: resolveCount(["prism6", "prism6_count", "prism_count", "prism"], totals.prism6),
      pyramid5: resolveCount(
        ["pyramid5", "pyramid5_count", "pyramid_count", "pyramid"],
        totals.pyramid5,
      ),
      tet10: resolveCount(["tet10", "tet10_count"], totals.tet10),
      tet4: resolveCount(["tet4", "tet4_count", "tet_count", "tet"], totals.tet4),
    };
  }, [manifestRes.data, sharedReportRes.data]);
  const nonTetCount =
    cellFamilyCounts.prism6 + cellFamilyCounts.pyramid5 + cellFamilyCounts.hex8;
  const reportRec =
    asRecord(asRecord(sharedReportRes.data)?.report) ??
    asRecord(sharedReportRes.data);
  const reportBuildMode =
    typeof reportRec?.build_mode === "string"
      ? reportRec.build_mode
      : typeof reportRec?.actual_method === "string"
        ? reportRec.actual_method
        : "";
  const mixedBuildMode = /swept_hex|swept_prism|pure_prism|mixed/i.test(
    reportBuildMode,
  );
  const hasMixedTopology =
    nonTetCount > 0 ||
    mixedBuildMode ||
    mixedCertificate.status === "valid" ||
    mixedCertificate.status === "rejected" ||
    mixedCertificate.familyGates.length > 0;
  const isMixedFailure =
    mixedCertificate.status === "rejected" ||
    mixedCertificate.familyGates.some((g) => g.status === "failed");

  const spec = useMemo<InspectorSpec<MeshQualityDraft>>(
    () => ({
      id: "mesh.quality",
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
          { id: "quality", label: "Quality Gates" },
        ],
        canFitView: true,
        primaryHeaderAction: refinementState.plan
          ? {
              icon: Gauge,
              label: "Refine worst region",
              onRun: async () => {
                handleRefineWorstElement();
              },
            }
          : undefined,
      },
      identity: {
        domain: "mesh",
        entityId: "model:mesh:quality",
        icon: Gauge,
        kindLabel: "FEM quality certificate & distributions",
        statePill: () => {
          if (hasFailure) return { label: "Rejected", tone: "err" };
          if (hasMixedTopology && mixedCertificate.status === "valid") {
            return { label: "Qualified", tone: "ok" };
          }
          if (hasWarning) return { label: "Warning", tone: "warn" };
          if (
            hasPassedCheck ||
            (qualityStatistics !== null && qualityStatistics.metrics.length > 0)
          ) {
            return { label: "Passed", tone: "ok" };
          }
          return { label: "Pending", tone: "neutral" };
        },
        title: () => "Mesh Quality & Qualification",
      },
      facts: () => [
        {
          id: "min-q",
          label: "Min quality",
          tone: minQuality !== null && minQuality <= 0 ? "err" : undefined,
          value: minQuality !== null ? minQuality.toFixed(3) : null,
        },
        {
          id: "p05-q",
          label: "P05 quality",
          value: p05Quality !== null ? p05Quality.toFixed(3) : null,
        },
        {
          id: "elements",
          label: "Elements",
          value: elementCount !== null ? elementCount.toLocaleString("en-US") : null,
        },
        {
          id: "mean-edge",
          label: "Mean edge",
          value: formatLengthSmart(meanEdgeM),
        },
      ],
      notices: () =>
        hasFailure
          ? [
              {
                id: "mixed-cert-rejected",
                text: isMixedFailure
                  ? `Mixed-topology quality gate failed: ${sanitizeMeshDisplayText(mixedCertificate.reason)}`
                  : "One or more global mesh quality gates failed.",
                title: isMixedFailure ? "Certificate rejected" : "Quality gate failed",
                tone: "err",
              },
            ]
          : [],
      sections: [
        {
          defaultOpen: true,
          icon: ShieldCheck,
          id: "quality-gates",
          rows: [
            {
              render: () => (
                <QualityGatesSpecView
                  cellFamilyCounts={cellFamilyCounts}
                  checks={checks}
                  gates={mixedCertificate.familyGates}
                  isMixedTopology={hasMixedTopology}
                  mixedCertificate={mixedCertificate}
                />
              ),
              type: "custom",
              wide: true,
            },
          ],
          summary: () =>
            hasFailure
              ? `${
                  mixedCertificate.familyGates.filter((g) => g.status === "failed").length +
                  checks.filter((c) => c.status === "failed").length
                } failed`
              : "All gates passed",
          title: hasMixedTopology
            ? "Quality gates & Mixed-P1 certificate"
            : "Quality gates",
        },
        {
          defaultOpen: true,
          icon: Gauge,
          id: "quality-distribution",
          rows: [
            {
              key: "metric",
              label: "Quality metric filter",
              options: [
                { label: "All", value: "all" },
                { label: "SICN", value: "sicn" },
                { label: "Gamma (γ)", value: "gamma" },
                { label: "Skewness", value: "skewness" },
                { label: "Aspect", value: "aspect_ratio" },
              ],
              type: "segmented",
            },
            {
              render: (ctx) => (
                <MeshQualityStatisticsSpecView
                  activeMetricFilter={ctx.draft.metric}
                  refinementState={refinementState}
                  statistics={qualityStatistics}
                  onHoverSizeDistributionBin={handleHoverSizeBin}
                  onRefineWorstElement={handleRefineWorstElement}
                  onSelectMetric={handleSelectMetric}
                  onSelectWorstElement={handleSelectWorstElement}
                />
              ),
              type: "custom",
              wide: true,
            },
          ],
          title: "Quality distributions, size bins & worst elements",
        },
      ],
      details: () => [
        {
          label: "Certificate schema",
          mono: true,
          value:
            mixedCertificate.certificateSchemaVersion !== "not published"
              ? mixedCertificate.certificateSchemaVersion
              : null,
        },
        {
          label: "Topology fingerprint",
          mono: true,
          value:
            mixedCertificate.topologyFingerprint !== "not published"
              ? mixedCertificate.topologyFingerprint
              : null,
        },
      ],
      commitBar: {
        mode: "readOnly",
        statusMessage: () => "Interactive FEM quality qualification & heatmap inspection",
      },
    }),
    [
      cellFamilyCounts,
      checks,
      elementCount,
      handleHoverSizeBin,
      handleRefineWorstElement,
      handleSelectMetric,
      handleSelectWorstElement,
      hasFailure,
      hasMixedTopology,
      hasPassedCheck,
      hasWarning,
      isMixedFailure,
      meanEdgeM,
      minQuality,
      mixedCertificate,
      p05Quality,
      qualityStatistics,
      refinementState,
    ],
  );

  return <SpecInspectorHost baseline={baseline} selection={selection} spec={spec} />;
}
