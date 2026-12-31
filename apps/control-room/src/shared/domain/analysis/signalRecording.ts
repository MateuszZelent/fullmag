import type {
  AnalysisDatasetDescriptor, AnalysisInputBinding, AnalysisSource, SourceInspectionRecord,
} from "@/kernel/analysis";
import { resolveInspectedTargetCatalog, type TrajectoryInspectWithTarget } from "./targetScopeModel";

type Params = Readonly<Record<string, unknown>>;

const text = (value: unknown) => typeof value === "string" && value.trim() ? value.trim() : null;
export const recordingKey = (path: string, array: string | null) => JSON.stringify([path, array]);

/** Use the exact dataset and array of this analysis. Sibling drafts can use a different recording. */
export function resolveSignalRecording(
  source: AnalysisSource | null | undefined,
  record: SourceInspectionRecord | null | undefined,
  params: Params | null | undefined,
  bindings: readonly AnalysisInputBinding[] = [],
) {
  const datasets = (record?.datasets ?? []).filter(row =>
    row.kind === "time_trajectory" && row.sourceId === source?.id);
  const binding = bindings.find(b => b.kind === "source_dataset" &&
    (!b.sourceId || b.sourceId === source?.id) && (b.stageId || b.datasetId !== source?.id));
  const bound = binding?.kind === "source_dataset" ? binding : null;
  const primary = record?.trajectoryInspect;
  const primaryPath = text(record?.trajectoryPath) ?? text(primary?.path);
  const explicitPath = text(params?.trajectoryPath) ?? text(params?.sourcePath) ?? text(params?.path);
  const candidates = datasets.filter(row =>
    (!bound || (row.datasetId === bound.datasetId && (!bound.stageId || row.stageId === bound.stageId))) &&
    (!explicitPath || !row.provenance?.path || explicitPath === row.provenance.path));
  const dataset = candidates.length === 1 ? candidates[0] : null;
  const file = source?.kind === "standalone-file" ? source : null;
  const unavailable = Boolean(bound && (datasets.length || bound.stageId) &&
    (!dataset || (bound.datasetRevision !== dataset.revision && bound.datasetRevision !== record?.inspectedRevision)));
  const problem = unavailable
    ? "The selected dataset or stage is unavailable. Select another recording."
    : candidates.length > 1 ? "Select the recording to analyze."
    : datasets.length > 1 && dataset && !text(dataset.provenance?.path)
      ? "The selected dataset has no verified recording path."
    : (explicitPath && datasets.length && !dataset) || (file && explicitPath && explicitPath !== file.path)
      ? "The selected recording is no longer available for this source."
      : null;
  const path = text(dataset?.provenance?.path) ?? explicitPath ?? text(file?.path)
    ?? (datasets.length <= 1 ? primaryPath : null);
  const sameFile = !path || path === primaryPath || (!primaryPath && datasets.length <= 1 && !bound);
  const arrayName = text(params?.arrayName) ?? text(file?.arrayName) ?? text(dataset?.provenance?.selectedArray);
  const key = path ? recordingKey(path, arrayName) : null;
  const cached = key ? record?.trajectoryVariants?.[key] : undefined;
  const meta = sameFile && (!arrayName || primary?.selected_array === arrayName) ? primary : cached;
  const catalog = resolveInspectedTargetCatalog(meta);
  const inspection: SourceInspectionRecord | undefined = !record ? undefined : meta === primary && sameFile && (!arrayName || meta)
    ? record
    : meta ? {
        ...record, trajectoryPath: path, trajectoryInspect: meta, targetCatalog: catalog,
        isSynthetic: Boolean(meta.synthetic_fallback),
        isFemNodalTrajectory: meta.axis_order === "fem_nodal" || catalog?.discretization === "fem_nodal",
        simulationProvenance: meta.simulation_provenance ?? null,
      } : undefined;
  const needsMetadata = Boolean(path && !meta && (arrayName || (!sameFile && (primary || bound || datasets.length > 1))));
  const pending = Boolean(!problem && record?.status === "ready" && needsMetadata);
  return {
    source, record, datasets, dataset, path, key, pending, inspection, unavailable,
    arrayName: arrayName ?? meta?.selected_array ?? null,
    arrays: (meta ?? (sameFile ? primary : path ? record?.trajectoryVariants?.[recordingKey(path, null)] : undefined))
      ?.arrays?.filter(row => row.name && (row.name === meta?.selected_array ||
        (row.shape.length >= 2 && row.shape[0] > 1 &&
          !/^(?:time_s|t|time|times|coords|positions|mean_m|table)$/.test(row.name.split("/").pop() ?? "")))) ?? [],
    problem: problem ?? (needsMetadata || record?.status === "inspecting"
      ? "Inspect the selected recording before computing."
      : record?.status === "error" ? record.errorMessage || "Reopen the source to inspect it again." : null),
  };
}

export type SignalRecording = ReturnType<typeof resolveSignalRecording>;

export function bindSignalDataset(
  source: AnalysisSource, dataset: AnalysisDatasetDescriptor, bindings: readonly AnalysisInputBinding[],
): readonly AnalysisInputBinding[] {
  return [
    {
      kind: "source_dataset", role: "primary", sourceId: source.id,
      runId: source.kind === "saved-run" || source.kind === "active-study" ? source.runId : source.id,
      stageId: dataset.stageId, datasetId: dataset.datasetId, datasetRevision: dataset.revision,
      label: dataset.label,
    },
    ...bindings.filter(b => b.kind !== "source_dataset"),
  ];
}

export function inspectedRecording(
  record: SourceInspectionRecord, path: string, requested: string | null, inspected: TrajectoryInspectWithTarget,
): SourceInspectionRecord {
  if (!inspected.selected_array || inspected.synthetic_fallback ||
      (requested && requested !== inspected.selected_array)) {
    throw new Error("The requested array is unavailable in this recording.");
  }
  return {
    ...record,
    trajectoryVariants: {
      ...record.trajectoryVariants,
      [recordingKey(path, requested)]: inspected,
      [recordingKey(path, inspected.selected_array)]: inspected,
    },
  };
}

export function resetRecordingParams(params: Params, arrayName: string | null, changeFile: boolean) {
  const next = { ...params, arrayName } as Record<string, unknown>;
  if (changeFile) {
    delete next.trajectoryPath;
    delete next.sourcePath;
    delete next.path;
  }
  // Crops, frame indices and a direction inferred on one grid do not belong to another.
  for (const key of ["frameStart", "frameEnd", "tStartS", "tEndS", "axisAngleDeg"]) delete next[key];
  return next;
}
