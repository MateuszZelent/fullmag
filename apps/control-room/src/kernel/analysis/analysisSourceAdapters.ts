import type { AnalysisResultDatasetCatalogResource, AnalysisResultDatasetSummaryResource } from "@/kernel/api/apiTypes";
import {
  fetchRunScopedDatasets,
  inspectTrajectory,
  listTrajectories,
  scanTrajectoryFolder,
  type ControlRoomApiTargetLike,
  type RunScopedDatasetsQuery,
  type TrajectoryFolderScanRequest,
  type TrajectoryFolderScanResponse,
  type TrajectoryInspectRequest,
  type TrajectoryInspectResponse,
  type TrajectoryListResponse,
  type TrajectoryPostprocessingClient,
  type TrajectoryPostprocessingClientOptions,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import type {
  ActiveStudyAnalysisSource,
  AnalysisDatasetDescriptor,
  AnalysisDatasetKind,
  AnalysisSource,
  AnalysisSourceAdapter,
  AnalysisSourceCapabilities,
  AnalyzeModuleId,
  DerivedDataset,
  FolderBatchAnalysisSource,
  SavedRunAnalysisSource,
  StandaloneFileAnalysisSource,
} from "./analysisContextTypes";
import {
  buildDerivedDatasetOwnerKey,
  derivedDatasetRegistry,
  type DerivedDatasetRegistry,
} from "./derivedDatasetRegistry";

export interface AnalysisSourceAdapterDeps {
  readonly api?: ControlRoomApiTargetLike;
  readonly client?: TrajectoryPostprocessingClient;
  readonly clientOptions?: TrajectoryPostprocessingClientOptions;
  readonly derivedRegistry?: DerivedDatasetRegistry;
  readonly fetchRunDatasets?: (
    runId: string,
    query?: RunScopedDatasetsQuery,
    signal?: AbortSignal,
  ) => Promise<AnalysisResultDatasetCatalogResource>;
  readonly scanFolder?: (
    request: TrajectoryFolderScanRequest,
    signal?: AbortSignal,
  ) => Promise<TrajectoryFolderScanResponse>;
  readonly inspectTrajectory?: (
    request: TrajectoryInspectRequest,
    signal?: AbortSignal,
  ) => Promise<TrajectoryInspectResponse>;
  readonly listSessionTrajectories?: (
    signal?: AbortSignal,
  ) => Promise<TrajectoryListResponse>;
  /** Decision 2B hint: returns true when material & geometry params exist for ANALYTIC MODEL overlays. */
  readonly hasMaterialParams?: (source: AnalysisSource) => boolean;
}

export function mapProductKindToDatasetKind(
  productKind: string,
  titleOrStageHint = "",
): AnalysisDatasetKind {
  const hint = titleOrStageHint.toLowerCase();
  switch (productKind) {
    case "modal_eigen":
      if (hint.includes("dispersion") || hint.includes("ifc") || hint.includes("k-grid")) {
        return hint.includes("2d") || hint.includes("ifc") || hint.includes("k-grid")
          ? "dispersion_2d_ifc"
          : "dispersion_1d";
      }
      if (hint.includes("field") && hint.includes("sweep")) {
        return "fmr_field_map";
      }
      return "eigen_spectrum";
    case "driven_response":
      if (hint.includes("dispersion") || hint.includes("response_map") || hint.includes("k-path")) {
        return "dispersion_1d";
      }
      if (hint.includes("field") && hint.includes("map")) {
        return "fmr_field_map";
      }
      return "fmr_spectrum";
    case "dynamic_structure_factor":
      return hint.includes("3d") || hint.includes("2d") ? "dsf_3d" : "dsf_1d";
    case "time_domain_spectrum":
      return "fmr_spectrum";
    case "time_trajectory":
      return "time_trajectory";
    case "hysteresis_loop":
      return "hysteresis_loop";
    default:
      return "saved_scalar_trace";
  }
}

export function deriveSupportedModules(
  availableDatasets: readonly AnalysisDatasetKind[],
  sourceKind: AnalysisSource["kind"],
  hasMaterialParamsForAnalytic: boolean,
): readonly AnalyzeModuleId[] {
  const modules = new Set<AnalyzeModuleId>(["analysis.runs"]);
  const has = (kind: AnalysisDatasetKind) => availableDatasets.includes(kind);

  if (
    has("dispersion_1d") ||
    has("dispersion_2d_ifc") ||
    has("dsf_1d") ||
    has("dsf_3d") ||
    has("folder_sweep_map") ||
    has("parametric_cube") ||
    hasMaterialParamsForAnalytic
  ) {
    modules.add("analysis.dispersion");
  }

  if (
    has("fmr_spectrum") ||
    has("fmr_field_map") ||
    has("folder_sweep_map") ||
    has("folder_overlay_bundle") ||
    has("eigen_spectrum") ||
    hasMaterialParamsForAnalytic
  ) {
    modules.add("analysis.resonance");
  }

  if (has("eigen_spectrum") || has("parametric_cube")) {
    modules.add("analysis.eigensolve");
  }

  if (has("hysteresis_loop") || has("saved_scalar_trace")) {
    modules.add("analysis.hysteresis");
  }

  if (
    sourceKind === "active-study" ||
    sourceKind === "saved-run" ||
    sourceKind === "standalone-file" ||
    sourceKind === "folder-batch" ||
    has("saved_scalar_trace") ||
    has("time_trajectory") ||
    has("hysteresis_loop") ||
    has("folder_overlay_bundle")
  ) {
    modules.add("analysis.time-tables");
  }

  if (
    sourceKind === "standalone-file" ||
    sourceKind === "folder-batch" ||
    sourceKind === "active-study" ||
    has("time_trajectory") ||
    has("stft_spectrogram") ||
    has("core_trajectory") ||
    has("folder_sweep_map") ||
    has("folder_overlay_bundle")
  ) {
    modules.add("analysis.fft-spectrum");
    modules.add("analysis.time-traces");
    modules.add("analysis.space-time-fft");
    modules.add("analysis.stft");
    modules.add("analysis.sweep-map");
    modules.add("analysis.comparison");
  }

  if (
    sourceKind === "active-study" ||
    sourceKind === "saved-run" ||
    sourceKind === "standalone-file" ||
    sourceKind === "folder-batch" ||
    has("core_trajectory") ||
    has("time_trajectory") ||
    has("eigen_spectrum") ||
    has("fmr_spectrum") ||
    has("stft_spectrogram") ||
    has("folder_sweep_map")
  ) {
    modules.add("analysis.core-tracking");
    modules.add("analysis.topological-charge");
    modules.add("analysis.magnetic-textures");
  }

  return Array.from(modules);
}

function uniqueKinds(kinds: Iterable<AnalysisDatasetKind>): AnalysisDatasetKind[] {
  return Array.from(new Set(kinds));
}

function derivedToDescriptor(derived: DerivedDataset): AnalysisDatasetDescriptor {
  return {
    datasetId: derived.id,
    sourceId: derived.parentSourceId,
    kind: derived.datasetKind,
    label: derived.label,
    revision: derived.cacheKey,
    isDerived: true,
    derivedDatasetId: derived.id,
    provenance: {
      cacheKey: derived.cacheKey,
      recipeKind: derived.recipe.kind,
      operation: derived.recipe.spec.operation,
      hasSpatialModeSlice: derived.hasSpatialModeSlice,
      ...(derived.isSynthetic ? { isSynthetic: true } : {}),
    },
  };
}

function trajectoryBelongsToActiveStudy(
  trajectory: {
    readonly path: string;
    readonly run_id?: string;
    readonly session_id?: string;
  },
  source: ActiveStudyAnalysisSource,
): boolean {
  const runId = source.runId.trim();
  const sessionId = source.sessionId.trim();
  if (trajectory.session_id && sessionId && trajectory.session_id !== sessionId) {
    return false;
  }
  if (trajectory.run_id && runId) {
    return trajectory.run_id === runId;
  }
  if (source.artifactDirectory) {
    const normalize = (value: string) => value.replaceAll("\\", "/").replace(/\/+$/, "");
    const artifact = normalize(source.artifactDirectory);
    const file = normalize(trajectory.path);
    // A project Zarr may wrap run/step directories. Require path boundaries
    // and exact run ownership, never a project-name or timestamp prefix.
    if (!artifact || !file || artifact.split("/").includes("..") || file.split("/").includes("..")) return false;
    return file === artifact || file.startsWith(artifact + "/") ||
      (file.endsWith(".zarr") && artifact.startsWith(file + "/" + runId + "/"));
  }
  const segments = trajectory.path
    .replace(/\\/g, "/")
    .split("/")
    .filter((segment) => segment.length > 0);
  if (runId.length > 0) {
    const matchesRun = segments.some(
      (segment) =>
        segment === runId ||
        segment.startsWith(`${runId}_`) ||
        segment.startsWith(`${runId}.`) ||
        segment.startsWith(`${runId}-`),
    );
    if (matchesRun) return true;
  }
  if (sessionId.length > 0) {
    if (segments.some((segment) => segment === sessionId)) {
      return true;
    }
  }
  return false;
}

export function deriveCapabilitiesFromDatasets(
  source: AnalysisSource,
  datasets: readonly AnalysisDatasetDescriptor[],
  hasMaterialParamsForAnalytic = true,
): AnalysisSourceCapabilities {
  const realDatasets = datasets.filter((d) => d.provenance?.isSynthetic !== true);
  const availableDatasets = uniqueKinds(
    realDatasets.map((d) => d.kind),
  );
  const supportedModules = deriveSupportedModules(
    availableDatasets,
    source.kind,
    hasMaterialParamsForAnalytic,
  );
  if (source.kind === "active-study") {
    return {
      discretization: source.discretization ?? "fdm",
      availableDatasets,
      supportedModules,
      supportsSpatial2D: true,
      supportsSpatial3D: true,
      supportsComparison: true,
      isPartial: source.status === "running" || source.status === "partial",
      hasMaterialParamsForAnalytic,
    };
  }
  if (source.kind === "saved-run") {
    const isPartial = realDatasets.some(
      (d) =>
        d.provenance?.completeness === "partial" || d.provenance?.execution === "running",
    );
    return {
      discretization: source.discretization ?? "fdm",
      availableDatasets,
      supportedModules,
      supportsSpatial2D: true,
      supportsSpatial3D: true,
      supportsComparison: true,
      isPartial,
      hasMaterialParamsForAnalytic,
    };
  }
  if (source.kind === "folder-batch") {
    const hasRunDirs = realDatasets.some((d) => d.provenance?.memberKind === "run_dir");
    const hasTrajectories = realDatasets.some((d) => d.kind === "time_trajectory");
    return {
      discretization: hasRunDirs && hasTrajectories ? "mixed" : "trajectory",
      availableDatasets,
      supportedModules,
      supportsSpatial2D: true,
      supportsSpatial3D: true,
      supportsComparison: true,
      isPartial: false,
      hasMaterialParamsForAnalytic,
    };
  }
  return {
    discretization: "trajectory",
    availableDatasets,
    supportedModules,
    supportsSpatial2D: true,
    supportsSpatial3D: true,
    supportsComparison: true,
    isPartial: false,
    hasMaterialParamsForAnalytic,
  };
}

function summaryToDescriptor(
  sourceId: string,
  item: AnalysisResultDatasetSummaryResource,
): AnalysisDatasetDescriptor {
  const kind = mapProductKindToDatasetKind(item.product_kind, `${item.title} ${item.stage_id}`);
  const modalPath = item.product_kind === "modal_eigen" &&
    (kind === "dispersion_1d" || kind === "dispersion_2d_ifc");
  return {
    datasetId: item.dataset_id,
    sourceId,
    kind: modalPath ? "eigen_spectrum" : kind,
    label: item.title,
    stageId: item.stage_id,
    revision: item.dataset_revision,
    isDerived: false,
    provenance: {
      runId: item.run_id,
      productKind: item.product_kind,
      ...(modalPath ? { multiK: true } : {}),
      itemCount: item.item_count,
      sampleCount: item.sample_count,
      execution: item.status?.execution ?? "ready",
      completeness: item.status?.completeness ?? "complete",
    },
  };
}

function resolveCatalogFetcher(deps: AnalysisSourceAdapterDeps) {
  if (deps.fetchRunDatasets) return deps.fetchRunDatasets;
  const target =
    deps.client ?? {
      ...(deps.api ? { api: deps.api } : {}),
      sessionless: true,
      ...deps.clientOptions,
    };
  return (runId: string, query?: RunScopedDatasetsQuery, signal?: AbortSignal) =>
    fetchRunScopedDatasets(runId, query, target, { signal });
}

function resolveFolderScanner(deps: AnalysisSourceAdapterDeps) {
  if (deps.scanFolder) return deps.scanFolder;
  const target =
    deps.client ?? {
      ...(deps.api ? { api: deps.api } : {}),
      sessionless: true,
      ...deps.clientOptions,
    };
  return (request: TrajectoryFolderScanRequest, signal?: AbortSignal) =>
    scanTrajectoryFolder(request, target, { signal });
}

function resolveTrajectoryInspector(deps: AnalysisSourceAdapterDeps) {
  if (deps.inspectTrajectory) return deps.inspectTrajectory;
  const target =
    deps.client ?? {
      ...(deps.api ? { api: deps.api } : {}),
      sessionless: true,
      ...deps.clientOptions,
    };
  return (request: TrajectoryInspectRequest, signal?: AbortSignal) =>
    inspectTrajectory(request, target, { signal });
}

function resolveTrajectoryLister(
  deps: AnalysisSourceAdapterDeps,
  sessionId?: string,
) {
  if (deps.listSessionTrajectories) return deps.listSessionTrajectories;
  const effectiveSessionId =
    sessionId && sessionId.trim() && sessionId.trim() !== "current"
      ? sessionId.trim()
      : undefined;
  const target =
    deps.client ??
    (deps.api || effectiveSessionId || deps.clientOptions
      ? {
          ...(deps.api ? { api: deps.api } : {}),
          ...(effectiveSessionId ? { sessionId: effectiveSessionId } : {}),
          ...deps.clientOptions,
        }
      : undefined);
  return (signal?: AbortSignal) => listTrajectories(target, { signal });
}

export class ActiveStudySourceAdapter
  implements AnalysisSourceAdapter<ActiveStudyAnalysisSource>
{
  readonly kind = "active-study" as const;
  private readonly deps: AnalysisSourceAdapterDeps;

  constructor(deps: AnalysisSourceAdapterDeps = {}) {
    this.deps = deps;
  }

  async listDatasets(
    source: ActiveStudyAnalysisSource,
    signal?: AbortSignal,
  ): Promise<readonly AnalysisDatasetDescriptor[]> {
    const registry = this.deps.derivedRegistry ?? derivedDatasetRegistry;
    const descriptors: AnalysisDatasetDescriptor[] = [];

    try {
      const catalog = await resolveCatalogFetcher(this.deps)(source.runId, undefined, signal);
      for (const item of catalog.items ?? []) {
        if (item.run_id && source.runId && item.run_id !== source.runId) continue;
        descriptors.push(summaryToDescriptor(source.id, item));
      }
    } catch {
      // Partial / in-flight or offline active studies still surface trajectories & derived datasets.
    }

    try {
      const trajs = await resolveTrajectoryLister(this.deps, source.sessionId)(signal);
      for (const t of trajs.trajectories ?? []) {
        if (!trajectoryBelongsToActiveStudy(t, source)) continue;
        descriptors.push({
          datasetId: `trajectory:${t.path}`,
          sourceId: source.id,
          kind: "time_trajectory",
          label: t.name,
          revision: String(t.modified_unix_ms ?? t.size_bytes),
          isDerived: false,
          provenance: {
            path: t.path,
            format: t.format,
            sizeBytes: t.size_bytes,
            runId: source.runId,
          },
        });
      }
    } catch {
      // Optional trajectory listing failure must never block stage datasets.
    }

    for (const derived of registry.listForSource(
      source.id,
      buildDerivedDatasetOwnerKey({
        api: this.deps.api,
        apiBaseUrl: this.deps.clientOptions?.baseUrl,
        sessionId: this.deps.clientOptions?.sessionId,
        sessionScopeKey: this.deps.clientOptions?.sessionScopeKey,
      }),
    )) {
      descriptors.push(derivedToDescriptor(derived));
    }

    return descriptors;
  }

  async inspectCapabilities(
    source: ActiveStudyAnalysisSource,
    signal?: AbortSignal,
  ): Promise<AnalysisSourceCapabilities> {
    const datasets = await this.listDatasets(source, signal);
    const hasMaterialParamsForAnalytic = this.deps.hasMaterialParams
      ? this.deps.hasMaterialParams(source)
      : true;
    return deriveCapabilitiesFromDatasets(source, datasets, hasMaterialParamsForAnalytic);
  }
}

export class SavedRunSourceAdapter implements AnalysisSourceAdapter<SavedRunAnalysisSource> {
  readonly kind = "saved-run" as const;
  private readonly deps: AnalysisSourceAdapterDeps;

  constructor(deps: AnalysisSourceAdapterDeps = {}) {
    this.deps = deps;
  }

  async listDatasets(
    source: SavedRunAnalysisSource,
    signal?: AbortSignal,
  ): Promise<readonly AnalysisDatasetDescriptor[]> {
    const registry = this.deps.derivedRegistry ?? derivedDatasetRegistry;
    const descriptors: AnalysisDatasetDescriptor[] = [];

    try {
      const catalog = await resolveCatalogFetcher(this.deps)(
        source.runId,
        {
          ...(source.folderPath ? { folder_path: source.folderPath } : {}),
          ...(source.projectId ? { project_id: source.projectId } : {}),
        },
        signal,
      );
      for (const item of catalog.items ?? []) {
        if (item.run_id && source.runId && item.run_id !== source.runId) continue;
        descriptors.push(summaryToDescriptor(source.id, item));
      }
    } catch {
      // Sessionless / partial run folder degrades gracefully instead of crashing.
    }

    if (source.folderPath) {
      try {
        const scan = await resolveFolderScanner(this.deps)(
          { folder_path: source.folderPath, recursive: false },
          signal,
        );
        for (const member of scan.members ?? []) {
          if (member.kind === "trajectory") {
            descriptors.push({
              datasetId: `trajectory:${member.path}`,
              sourceId: source.id,
              kind: "time_trajectory",
              label: member.name,
              revision: String(member.modified_unix_ms ?? member.size_bytes ?? 0),
              isDerived: false,
              provenance: {
                path: member.path,
                kind: member.kind,
                ...(member.format ? { format: member.format } : {}),
              },
            });
          }
        }
      } catch {
        // Optional trajectory scan inside saved run folder.
      }
    }

    for (const derived of registry.listForSource(
      source.id,
      buildDerivedDatasetOwnerKey({
        api: this.deps.api,
        apiBaseUrl: this.deps.clientOptions?.baseUrl,
        sessionId: this.deps.clientOptions?.sessionId,
        sessionScopeKey: this.deps.clientOptions?.sessionScopeKey,
      }),
    )) {
      descriptors.push(derivedToDescriptor(derived));
    }

    return descriptors;
  }

  async inspectCapabilities(
    source: SavedRunAnalysisSource,
    signal?: AbortSignal,
  ): Promise<AnalysisSourceCapabilities> {
    const datasets = await this.listDatasets(source, signal);
    const availableDatasets = uniqueKinds(datasets.map((d) => d.kind));
    const hasMaterialParamsForAnalytic = this.deps.hasMaterialParams
      ? this.deps.hasMaterialParams(source)
      : true;
    const isPartial = datasets.some(
      (d) =>
        d.provenance?.completeness === "partial" || d.provenance?.execution === "running",
    );

    return {
      discretization: source.discretization ?? "fdm",
      availableDatasets,
      supportedModules: deriveSupportedModules(
        availableDatasets,
        source.kind,
        hasMaterialParamsForAnalytic,
      ),
      supportsSpatial2D: true,
      supportsSpatial3D: true,
      supportsComparison: true,
      isPartial,
      hasMaterialParamsForAnalytic,
    };
  }
}

export class FolderBatchSourceAdapter
  implements AnalysisSourceAdapter<FolderBatchAnalysisSource>
{
  readonly kind = "folder-batch" as const;
  private readonly deps: AnalysisSourceAdapterDeps;

  constructor(deps: AnalysisSourceAdapterDeps = {}) {
    this.deps = deps;
  }

  async listDatasets(
    source: FolderBatchAnalysisSource,
    signal?: AbortSignal,
  ): Promise<readonly AnalysisDatasetDescriptor[]> {
    const registry = this.deps.derivedRegistry ?? derivedDatasetRegistry;
    const descriptors: AnalysisDatasetDescriptor[] = [];

    let scannedMembers: readonly { path: string; name: string; kind: string }[] = [];
    try {
      const scan = await resolveFolderScanner(this.deps)(
        { folder_path: source.rootPath, recursive: true },
        signal,
      );
      scannedMembers = scan.members ?? [];
    } catch {
      scannedMembers = source.memberPaths.map((p) => ({
        path: p,
        name: p.split(/[\\/]/).pop() ?? p,
        kind: "trajectory",
      }));
    }

    for (const member of scannedMembers) {
      descriptors.push({
        datasetId: `batch-member:${member.path}`,
        sourceId: source.id,
        kind: member.kind === "run_dir" ? "saved_scalar_trace" : "time_trajectory",
        label: member.name,
        revision: String(source.discoveryRevision),
        isDerived: false,
        provenance: {
          path: member.path,
          memberKind: member.kind,
        },
      });
    }

    for (const derived of registry.listForSource(
      source.id,
      buildDerivedDatasetOwnerKey({
        api: this.deps.api,
        apiBaseUrl: this.deps.clientOptions?.baseUrl,
        sessionId: this.deps.clientOptions?.sessionId,
        sessionScopeKey: this.deps.clientOptions?.sessionScopeKey,
      }),
    )) {
      descriptors.push(derivedToDescriptor(derived));
    }

    return descriptors;
  }

  async inspectCapabilities(
    source: FolderBatchAnalysisSource,
    signal?: AbortSignal,
  ): Promise<AnalysisSourceCapabilities> {
    const datasets = await this.listDatasets(source, signal);
    const availableDatasets = uniqueKinds(
      datasets.map((d) => d.kind),
    );
    const hasMaterialParamsForAnalytic = this.deps.hasMaterialParams
      ? this.deps.hasMaterialParams(source)
      : true;
    const hasRunDirs = datasets.some((d) => d.provenance?.memberKind === "run_dir");
    const hasTrajectories = datasets.some((d) => d.kind === "time_trajectory");

    return {
      discretization: hasRunDirs && hasTrajectories ? "mixed" : "trajectory",
      availableDatasets,
      supportedModules: deriveSupportedModules(
        availableDatasets,
        source.kind,
        hasMaterialParamsForAnalytic,
      ),
      supportsSpatial2D: true,
      supportsSpatial3D: true,
      supportsComparison: true,
      isPartial: false,
      hasMaterialParamsForAnalytic,
    };
  }
}

export class StandaloneTrajectorySourceAdapter
  implements AnalysisSourceAdapter<StandaloneFileAnalysisSource>
{
  readonly kind = "standalone-file" as const;
  private readonly deps: AnalysisSourceAdapterDeps;

  constructor(deps: AnalysisSourceAdapterDeps = {}) {
    this.deps = deps;
  }

  async listDatasets(
    source: StandaloneFileAnalysisSource,
    signal?: AbortSignal,
  ): Promise<readonly AnalysisDatasetDescriptor[]> {
    const registry = this.deps.derivedRegistry ?? derivedDatasetRegistry;
    const descriptors: AnalysisDatasetDescriptor[] = [];

    const inspected = await resolveTrajectoryInspector(this.deps)(
      { path: source.path, array_name: source.arrayName ?? null },
      signal,
    );
    const selected = inspected.arrays.find((array) => array.name === inspected.selected_array);
    if (!selected) throw new Error("No matching trajectory array was found in the selected file.");

    descriptors.push({
      datasetId: `trajectory:${source.path}`,
      sourceId: source.id,
      kind: "time_trajectory",
      label: source.label,
      revision: `${inspected.selected_array}:${selected.size_bytes}`,
      isDerived: false,
      provenance: {
        path: source.path,
        format: inspected.format,
        selectedArray: inspected.selected_array,
        dtS: inspected.dt_s,
        nyquistHz: inspected.nyquist_hz,
        uniformSampling: inspected.uniform_sampling,
      },
    });

    for (const derived of registry.listForSource(
      source.id,
      buildDerivedDatasetOwnerKey({
        api: this.deps.api,
        apiBaseUrl: this.deps.clientOptions?.baseUrl,
        sessionId: this.deps.clientOptions?.sessionId,
        sessionScopeKey: this.deps.clientOptions?.sessionScopeKey,
      }),
    )) {
      descriptors.push(derivedToDescriptor(derived));
    }

    return descriptors;
  }

  async inspectCapabilities(
    source: StandaloneFileAnalysisSource,
    signal?: AbortSignal,
  ): Promise<AnalysisSourceCapabilities> {
    const datasets = await this.listDatasets(source, signal);
    const availableDatasets = uniqueKinds(datasets.map((d) => d.kind));
    const hasMaterialParamsForAnalytic = this.deps.hasMaterialParams
      ? this.deps.hasMaterialParams(source)
      : true;

    return {
      discretization: "trajectory",
      availableDatasets,
      supportedModules: deriveSupportedModules(
        availableDatasets,
        source.kind,
        hasMaterialParamsForAnalytic,
      ),
      supportsSpatial2D: true,
      supportsSpatial3D: true,
      supportsComparison: true,
      isPartial: false,
      hasMaterialParamsForAnalytic,
    };
  }
}

export class AnalysisSourceAdapterRegistry {
  private readonly adapters = new Map<
    AnalysisSource["kind"],
    AnalysisSourceAdapter<AnalysisSource>
  >();

  constructor(initialAdapters: readonly AnalysisSourceAdapter<AnalysisSource>[] = []) {
    for (const adapter of initialAdapters) {
      this.register(adapter);
    }
  }

  register<TSource extends AnalysisSource>(adapter: AnalysisSourceAdapter<TSource>): void {
    this.adapters.set(
      adapter.kind,
      adapter as unknown as AnalysisSourceAdapter<AnalysisSource>,
    );
  }

  get<TSource extends AnalysisSource>(
    kind: TSource["kind"],
  ): AnalysisSourceAdapter<TSource> | undefined {
    return this.adapters.get(kind) as AnalysisSourceAdapter<TSource> | undefined;
  }

  listKinds(): readonly AnalysisSource["kind"][] {
    return Array.from(this.adapters.keys());
  }

  async inspectCapabilities(
    source: AnalysisSource,
    signal?: AbortSignal,
  ): Promise<AnalysisSourceCapabilities> {
    const adapter = this.adapters.get(source.kind);
    if (!adapter) {
      throw new Error(`No AnalysisSourceAdapter registered for source kind "${source.kind}".`);
    }
    return adapter.inspectCapabilities(source, signal);
  }

  async listDatasets(
    source: AnalysisSource,
    signal?: AbortSignal,
  ): Promise<readonly AnalysisDatasetDescriptor[]> {
    const adapter = this.adapters.get(source.kind);
    if (!adapter) {
      throw new Error(`No AnalysisSourceAdapter registered for source kind "${source.kind}".`);
    }
    return adapter.listDatasets(source, signal);
  }

  dispose(source: Pick<AnalysisSource, "kind" | "id">): void {
    this.adapters.get(source.kind)?.dispose?.(source.id);
  }
}

export function createAnalysisSourceAdapterRegistry(
  deps: AnalysisSourceAdapterDeps = {},
): AnalysisSourceAdapterRegistry {
  return new AnalysisSourceAdapterRegistry([
    new ActiveStudySourceAdapter(deps) as AnalysisSourceAdapter<AnalysisSource>,
    new SavedRunSourceAdapter(deps) as AnalysisSourceAdapter<AnalysisSource>,
    new FolderBatchSourceAdapter(deps) as AnalysisSourceAdapter<AnalysisSource>,
    new StandaloneTrajectorySourceAdapter(deps) as AnalysisSourceAdapter<AnalysisSource>,
  ]);
}

const apiScopedAdapterRegistries = new WeakMap<
  ControlRoomApiTargetLike,
  AnalysisSourceAdapterRegistry
>();

const apiAndDerivedScopedAdapterRegistries = new WeakMap<
  ControlRoomApiTargetLike,
  WeakMap<DerivedDatasetRegistry, AnalysisSourceAdapterRegistry>
>();

const derivedScopedAdapterRegistries = new WeakMap<
  DerivedDatasetRegistry,
  AnalysisSourceAdapterRegistry
>();

export function getAnalysisSourceAdapterRegistryForApi(
  api?: ControlRoomApiTargetLike | null,
  client?: TrajectoryPostprocessingClient,
  derivedRegistry?: DerivedDatasetRegistry,
): AnalysisSourceAdapterRegistry {
  if (client) {
    return createAnalysisSourceAdapterRegistry({
      client,
      ...(api ? { api } : {}),
      ...(derivedRegistry ? { derivedRegistry } : {}),
    });
  }
  if (!api) {
    if (!derivedRegistry || derivedRegistry === derivedDatasetRegistry) {
      return analysisSourceAdapterRegistry;
    }
    const existing = derivedScopedAdapterRegistries.get(derivedRegistry);
    if (existing) {
      return existing;
    }
    const created = createAnalysisSourceAdapterRegistry({ derivedRegistry });
    derivedScopedAdapterRegistries.set(derivedRegistry, created);
    return created;
  }
  if (derivedRegistry && derivedRegistry !== derivedDatasetRegistry) {
    let byRegistry = apiAndDerivedScopedAdapterRegistries.get(api);
    if (!byRegistry) {
      byRegistry = new WeakMap<DerivedDatasetRegistry, AnalysisSourceAdapterRegistry>();
      apiAndDerivedScopedAdapterRegistries.set(api, byRegistry);
    }
    const existing = byRegistry.get(derivedRegistry);
    if (existing) {
      return existing;
    }
    const created = createAnalysisSourceAdapterRegistry({ api, derivedRegistry });
    byRegistry.set(derivedRegistry, created);
    return created;
  }
  const existing = apiScopedAdapterRegistries.get(api);
  if (existing) {
    return existing;
  }
  const created = createAnalysisSourceAdapterRegistry({ api });
  apiScopedAdapterRegistries.set(api, created);
  return created;
}

export const analysisSourceAdapterRegistry = createAnalysisSourceAdapterRegistry();
