"use client";

import {
  useCallback,
  useContext,
  useMemo,
  useState,
} from "react";
import { KernelContext } from "@/kernel/KernelContext";
import {
  useFrequencyDomainEigenBranchesResource,
  useFrequencyDomainEigenDispersionResource,
  useFrequencyDomainResponseSweepResource,
} from "@/kernel/resources/studyRuntimeResources";
import type { Selection } from "@/kernel/selection/selectionTypes";
import { minMaxFinite } from "@/shared/charts/ScientificEChart";
import {
  buildEigenBranchesModel,
  buildEigenDispersionChartModel,
  type EigenBranch,
} from "@/shared/domain/analysis/frequencyDomainChartModels";
import { formatFrequencyHz } from "@/shared/domain/analysis/frequencyUnits";
import type { InspectorPanelProps } from "../../../inspectorTypes";
import { EigenBranchInspectorPanel } from "../../../panels/frequency-domain/EigenBranchInspectorPanel";
import {
  EigenBranchesInspectorPanel,
  EigenModesInspectorPanel,
  FrequencyDomainResponseMapInspectorPanel,
} from "../frequency-domain";
import { FrequencyDomainBranchTable } from "../../../panels/FrequencyDomainTables";
import { ConnectedInspectorSpec } from "../../../panels/study/ConnectedInspectorSpec";
import {
  frequencyDomainRef,
  makeSimplePhysicsResultSpec,
  OpenInAnalyzeSummaryCard,
  DEFAULT_SPECTRAL_RESULT_DRAFT,
  buildRefProvenanceRows,
} from "./resonanceShared";
import { ModalModeResultInspectorShared } from "./ResonanceModalSpecs";
import { DrivenResponseFieldInspectorShared } from "./ResonanceKittelAndResponseSpecs";

export function DispersionBranchesResultInspector(props: InspectorPanelProps) {
  const kernel = useContext(KernelContext);
  return kernel ? (
    <ConnectedDispersionBranches {...props} />
  ) : (
    <DispersionBranchesView {...props} branchesData={null} dispersionData={null} />
  );
}

function ConnectedDispersionBranches(props: InspectorPanelProps) {
  const branchesRes = useFrequencyDomainEigenBranchesResource();
  const dispersionRes = useFrequencyDomainEigenDispersionResource();
  return (
    <DispersionBranchesView
      {...props}
      branchesData={branchesRes.data ?? null}
      dispersionData={dispersionRes.data ?? null}
    />
  );
}

function DispersionBranchesView({
  branchesData,
  dispersionData,
  selection,
}: InspectorPanelProps & {
  branchesData: Parameters<typeof buildEigenBranchesModel>[0];
  dispersionData: Parameters<typeof buildEigenBranchesModel>[1];
}) {
  const kernel = useContext(KernelContext);
  const ref = frequencyDomainRef(selection);
  const branchModel = useMemo(
    () => buildEigenBranchesModel(branchesData, dispersionData),
    [branchesData, dispersionData],
  );
  const dispersionPoints = useMemo(
    () => buildEigenDispersionChartModel(dispersionData ?? null).points,
    [dispersionData],
  );
  const [selectedBranchId, setSelectedBranchId] = useState<string | null>(
    ref?.branchId ?? null,
  );
  const activeBranchId =
    selectedBranchId ?? ref?.branchId ?? branchModel.branches[0]?.branchId ?? null;

  const branchSelection = useMemo<Selection>(() => {
    if (!activeBranchId) return selection;
    return {
      ...selection,
      ref: {
        ...(ref ?? {
          kind: selection.kind ?? "results.dispersion.modal.branches",
          nodeId: selection.nodeId ?? `results:eigen:branch:${activeBranchId}`,
          type: "frequency-domain" as const,
        }),
        branchId: activeBranchId,
      },
    };
  }, [activeBranchId, ref, selection]);

  const selectedBranchPoints = useMemo(
    () =>
      activeBranchId
        ? dispersionPoints.filter((pt) => pt.branchId === activeBranchId)
        : dispersionPoints,
    [activeBranchId, dispersionPoints],
  );

  const selectedBounds = useMemo(
    () => minMaxFinite(selectedBranchPoints.map((pt) => pt.frequencyHz)),
    [selectedBranchPoints],
  );

  const selectBranch = useCallback(
    (branch: EigenBranch) => {
      setSelectedBranchId(branch.branchId);
      kernel?.selection.set(
        {
          kind: "results.dispersion.modal.branches",
          label: branch.label ?? `Branch ${branch.branchId}`,
          nodeId: selection.nodeId ?? `results:eigen:branch:${branch.branchId}`,
          objectId: null,
          ref: {
            ...(ref ?? {
              kind: "results.dispersion.modal.branches",
              nodeId: selection.nodeId ?? `results:eigen:branch:${branch.branchId}`,
              type: "frequency-domain" as const,
            }),
            branchId: branch.branchId,
          },
        },
        "inspector",
      );
    },
    [kernel, ref, selection.nodeId],
  );

  const hasBranches = branchModel.branches.length > 0;
  const spec = useMemo(
    () =>
      makeSimplePhysicsResultSpec({
        id: `results.dispersion.modal.branches:${selection.nodeId ?? "branches"}`,
        breadcrumbs: ["Results", "Dispersion", "Mode Branches"],
        title: selection.label || "Tracked Spin-Wave Branches",
        kindLabel: "Eigenvector-overlap tracked dispersion branches",
        stateLabel: hasBranches
          ? `${branchModel.branches.length} branches`
          : "Ready",
        facts: [
          {
            id: "count",
            label: "Branches",
            value: String(branchModel.branches.length),
          },
          { id: "tracker", label: "Tracking", value: "Mode overlap continuity" },
        ],
        sectionTitle: "Branch Continuity & Dispersion Studio",
        rows: [
          {
            type: "custom",
            label: "Analyze Dispersion Studio",
            wide: true,
            render: () => (
              <OpenInAnalyzeSummaryCard
                description="Inspect full branch dispersion f_n(k), group velocity v_g(k), and 2D IFC overlays in Analyze Studio."
                facts={[
                  { label: "Branches", value: String(branchModel.branches.length) },
                  {
                    label: "Active branch",
                    value: activeBranchId ?? "All",
                  },
                  {
                    label: "Samples",
                    value: String(selectedBranchPoints.length),
                  },
                  {
                    label: "Band",
                    value: selectedBounds
                      ? `${formatFrequencyHz(selectedBounds.min)} – ${formatFrequencyHz(selectedBounds.max)}`
                      : "—",
                  },
                ]}
                focus={activeBranchId ? { branchId: activeBranchId } : undefined}
                moduleId="analysis.dispersion"
                moduleLabel="Dispersion"
                selection={selection}
              />
            ),
          },
          ...(hasBranches
            ? [
                {
                  type: "custom" as const,
                  wide: true,
                  render: () => (
                    <FrequencyDomainBranchTable
                      branches={branchModel.branches}
                      onSelectBranch={selectBranch}
                    />
                  ),
                },
              ]
            : []),
          ...(kernel
            ? [
                {
                  type: "custom" as const,
                  wide: true,
                  render: () => (
                    <div className="grid min-w-0 gap-3">
                      <EigenBranchesInspectorPanel selection={branchSelection} />
                      <EigenBranchInspectorPanel selection={branchSelection} />
                    </div>
                  ),
                },
              ]
            : []),
        ],
      }),
    [
      activeBranchId,
      branchModel.branches,
      branchSelection,
      hasBranches,
      kernel,
      selectBranch,
      selectedBounds,
      selectedBranchPoints.length,
      selection,
    ],
  );
  return (
    <ConnectedInspectorSpec
      baseline={DEFAULT_SPECTRAL_RESULT_DRAFT}
      selection={selection}
      spec={spec}
    />
  );
}

export function DispersionModesAtKResultInspector({ selection }: InspectorPanelProps) {
  const kernel = useContext(KernelContext);
  const spec = useMemo(
    () =>
      makeSimplePhysicsResultSpec({
        id: `results.dispersion.modal.modes_at_k:${selection.nodeId ?? "modes_k"}`,
        breadcrumbs: ["Results", "Dispersion", "Modes at k"],
        title: selection.label || "Spatial Modes at Wavevector k",
        kindLabel: "Bloch envelope & phase-modulated spatial modes",
        facts: [{ id: "form", label: "Envelope", value: "u_{n,k}(r) exp(i k·r)" }],
        sectionTitle: "Bloch Mode Shapes & Analyze 2D/3D Viewer",
        rows: [
          {
            type: "custom",
            label: "Spatial Mode Viewer",
            wide: true,
            render: () => (
              <OpenInAnalyzeSummaryCard
                description="Control harmonic phase playback, amplitude/phase/chirality representation, and 2D/3D slicing in Analyze Studio."
                facts={[
                  { label: "Envelope", value: "u_{n,k}(r) exp(i k·r)" },
                  { label: "Viewer", value: "Analyze 2D / Analyze 3D" },
                ]}
                moduleId="analysis.dispersion"
                moduleLabel="Dispersion"
                selection={selection}
                splitMode="split-3d"
              />
            ),
          },
          ...(kernel
            ? [
                {
                  type: "custom" as const,
                  wide: true,
                  render: () => <EigenModesInspectorPanel selection={selection} />,
                },
              ]
            : []),
        ],
      }),
    [kernel, selection],
  );
  return (
    <ConnectedInspectorSpec
      baseline={DEFAULT_SPECTRAL_RESULT_DRAFT}
      selection={selection}
      spec={spec}
    />
  );
}

export function DispersionModeAtKResultInspector({
  selection,
}: InspectorPanelProps) {
  return (
    <ModalModeResultInspectorShared
      breadcrumbsPrefix={["Results", "Dispersion"]}
      defaultTitle="Bloch Eigenmode Profile"
      idPrefix="results.dispersion.modal.mode_at_k"
      kindLabel="Wavevector-resolved spatial mode profile"
      selection={selection}
    />
  );
}

export function DispersionResponseMapResultInspector(props: InspectorPanelProps) {
  const kernel = useContext(KernelContext);
  return kernel ? (
    <ConnectedDispersionResponseMap {...props} />
  ) : (
    <DispersionResponseMapView {...props} payload={null} />
  );
}

function ConnectedDispersionResponseMap(props: InspectorPanelProps) {
  const mapRes = useFrequencyDomainResponseSweepResource();
  const payload = (mapRes.data?.payload ?? null) as Record<string, unknown> | null;
  return <DispersionResponseMapView {...props} payload={payload} />;
}

function DispersionResponseMapView({
  payload,
  selection,
}: InspectorPanelProps & { payload: Record<string, unknown> | null }) {
  const kernel = useContext(KernelContext);

  const mapPoints = useMemo(
    () =>
      Array.isArray(payload?.points)
        ? (payload.points as Array<Record<string, unknown>>)
        : [],
    [payload],
  );
  const kSampleCount = useMemo(() => {
    if (Array.isArray(payload?.k_samples)) return payload.k_samples.length;
    const ks = new Set(
      mapPoints.flatMap((p) => (typeof p.k_rad_per_m === "number" ? [p.k_rad_per_m] : [])),
    );
    return ks.size;
  }, [mapPoints, payload]);

  const fRange = useMemo(
    () =>
      minMaxFinite(
        mapPoints.flatMap((p) =>
          typeof p.frequency_hz === "number" ? [p.frequency_hz] : [],
        ),
      ),
    [mapPoints],
  );

  const spec = useMemo(
    () =>
      makeSimplePhysicsResultSpec({
        id: `results.dispersion.driven.response_map:${selection.nodeId ?? "rmap"}`,
        breadcrumbs: ["Results", "Dispersion", "Driven Response Map"],
        title: selection.label || "Driven Spin-Wave Response Map A(k, f)",
        kindLabel: "2D wavevector-frequency susceptibility & power map",
        stateLabel: payload ? "Published" : "Ready",
        facts: [
          { id: "axes", label: "Axes", value: "(k [rad/m], f [GHz])" },
          {
            id: "ksamples",
            label: "k-samples",
            value: kSampleCount > 0 ? String(kSampleCount) : "Published",
          },
        ],
        sectionTitle: "Response Map Summary",
        rows: [
          {
            type: "custom",
            label: "Analyze Dispersion Studio",
            wide: true,
            render: () => (
              <OpenInAnalyzeSummaryCard
                description="Inspect full-resolution 2D heatmaps, fixed-k/fixed-f slices, and analytic Kalinikos–Slavin overlays in Analyze Studio."
                facts={[
                  { label: "Axes", value: "(k, f)" },
                  {
                    label: "k-samples",
                    value: kSampleCount > 0 ? String(kSampleCount) : "—",
                  },
                  { label: "Grid points", value: String(mapPoints.length) },
                  {
                    label: "Frequency band",
                    value: fRange
                      ? `${formatFrequencyHz(fRange.min)} – ${formatFrequencyHz(fRange.max)}`
                      : "—",
                  },
                ]}
                moduleId="analysis.dispersion"
                moduleLabel="Dispersion"
                selection={selection}
              />
            ),
          },
          ...buildRefProvenanceRows(selection),
          ...(kernel
            ? [
                {
                  type: "custom" as const,
                  wide: true,
                  render: () => (
                    <FrequencyDomainResponseMapInspectorPanel selection={selection} />
                  ),
                },
              ]
            : []),
        ],
      }),
    [fRange, kSampleCount, kernel, mapPoints.length, payload, selection],
  );
  return (
    <ConnectedInspectorSpec
      baseline={DEFAULT_SPECTRAL_RESULT_DRAFT}
      selection={selection}
      spec={spec}
    />
  );
}

export function DispersionResponseFieldAtKResultInspector({
  selection,
}: InspectorPanelProps) {
  return (
    <DrivenResponseFieldInspectorShared
      breadcrumbsPrefix={["Results", "Dispersion"]}
      defaultTitle="Driven Response Field at (k, f)"
      idPrefix="results.dispersion.driven.field_at_k"
      kindLabel="Steady-state Floquet spatial field delta_m(r; k, f)"
      selection={selection}
    />
  );
}
