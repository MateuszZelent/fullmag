"use client";

import { useCallback, useState } from "react";

import type { AnalysisSource, SourceInspectionRecord } from "@/kernel/analysis";
import { useKernel, useOptionalKernel } from "@/kernel/KernelContext";
import { useResource } from "@/kernel/resources/useResource";
import {
  fetchRunScopedTableRows,
  fetchTrajectoryFrame,
  listRunScopedTables,
  type TrajectoryInspectResponse,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Slider } from "@/shared/ui/Slider";

import {
  ResultNotice, ResultPanel, ResultTable, ScalarSamples, VectorTable, type ResultViewProps,
} from "./SolverResultSamples";

type ArchiveProps = ResultViewProps & {
  source: AnalysisSource;
  inspection: SourceInspectionRecord;
};

const readOptions = {
  abortStaleInflight: true,
  retryPolicy: null,
  notifyOnError: false,
} as const;

function ArchiveFrame({ product, stage, trajectory, revision }: ResultViewProps & {
  trajectory: TrajectoryInspectResponse;
  revision: string | null;
}) {
  const { api } = useKernel();
  const [index, setIndex] = useState(0);
  const { path, selected_array: array, total_frames: count } = trajectory;
  const load = useCallback(({ signal }: { signal: AbortSignal }) => fetchTrajectoryFrame(
    { path, array_name: array, frame_index: index, max_cells: 4096 },
    { api, sessionless: true, fallbackToLocal: false },
    { signal },
  ), [api, array, index, path]);
  const { data: frame, error } = useResource({
    ...readOptions, load,
    resourceKey: `solver:trajectory:${JSON.stringify([stage.nodeId, path, array, revision, index])}`,
  });

  const content = () => {
    if (error || !frame) return <ResultNotice product={product} reason={error?.message} />;
    if (frame.path !== path || frame.selected_array !== array || frame.frame_index !== index ||
        (count != null && frame.total_frames !== count) || !frame.vectors.length ||
        frame.vectors.length !== 3 * frame.grid_shape[0] * frame.grid_shape[1] * frame.grid_shape[2]) {
      return <ResultNotice product={product} reason="The frame does not match this trajectory. Inspect the archive again." />;
    }
    const grid = frame.grid_shape.join(" × ");
    const original = frame.source_grid_shape.join(" × ");
    const detail = `${array} · t = ${frame.time_s} s · ${grid === original ? grid : `Preview ${grid} of ${original}`}`;
    return (
      <ResultPanel product={product} stage={stage} detail={detail}>
        <VectorTable vectors={frame.vectors} />
      </ResultPanel>
    );
  };

  return (
    <>
      {count && count > 1 ? (
        <div className="flex items-center gap-3 text-xs">
          <span className="whitespace-nowrap">Frame {index + 1} of {count}</span>
          <Slider
            aria-label="Magnetization frame"
            defaultValue={[0]} min={0} max={count - 1} step={1}
            onValueCommit={([value]) => setIndex(value ?? 0)}
            valueText={(value) => `Frame ${value + 1}`}
          />
        </div>
      ) : null}
      {content()}
    </>
  );
}

// A scalar-only archive can expose multiple tables. Never substitute the first
// table of another stage when there is no unambiguous owner.
function ArchiveScalarTable({ product, stage, source, inspection }: ArchiveProps & {
  source: Extract<AnalysisSource, { kind: "saved-run" }>;
}) {
  const { api } = useKernel();
  const { runId, folderPath, projectId } = source;
  const dataset = inspection.datasets?.find((item) => item.datasetId === product.datasetId);
  const load = useCallback(async ({ signal }: { signal: AbortSignal }) => {
    const client = { api, sessionless: true, fallbackToLocal: false };
    const scope = { folder_path: folderPath, project_id: projectId };
    const { tables } = await listRunScopedTables(runId, scope, client, { signal });
    const table = tables.find((item) => item.table_id === dataset?.datasetId) ??
      (tables.length === 1 ? tables[0] : null);
    if (!table) throw new Error("No unique scalar table was identified for this archive.");
    const result = await fetchRunScopedTableRows(
      runId, table.table_id, { ...scope, target_points: 1024 }, client, { signal },
    );
    if (result.table_id !== table.table_id || (result.series && result.series.run_id !== runId) ||
        (dataset?.stageId && result.series?.step_id !== dataset.stageId)) {
      throw new Error("The recorded table does not match the selected run and stage.");
    }
    return result;
  }, [api, dataset, folderPath, projectId, runId]);
  const { data, error } = useResource({
    ...readOptions, load,
    resourceKey: `solver:scalars:${JSON.stringify([stage.nodeId, runId, folderPath, projectId, inspection.inspectedRevision, dataset?.revision])}`,
  });
  if (error || !data) return <ResultNotice product={product} reason={error?.message} />;
  if (!data.rows.length || !data.columns.length) return <ResultNotice product={product} reason="The saved table has no samples." />;
  const detail = `${data.table_id} · ${data.rows.length} of ${data.total_rows} samples`;
  return (
    <ResultPanel product={product} stage={stage} detail={detail}>
      <ScalarSamples
        stage={stage} columns={data.columns.map((column) => column.column_id)}
        rows={data.rows} coverage={data.decimation?.mode ?? "none"} revision={String(data.revision)}
      />
    </ResultPanel>
  );
}

export function SolverArchiveSamples({ source, stage, product, inspection }: ArchiveProps) {
  const kernel = useOptionalKernel();
  const trajectory = inspection.trajectoryInspect;
  const revision = inspection.inspectedRevision;
  if (inspection.isSynthetic || trajectory?.synthetic_fallback) {
    return <ResultNotice product={product} reason="A synthetic preview cannot be used as a solver result." />;
  }
  if (!trajectory) {
    if (kernel && source.kind === "saved-run" && product.kind === "time_traces" &&
        inspection.datasets?.some((d) => d.kind === "saved_scalar_trace" && d.sourceId === source.id)) {
      return <ArchiveScalarTable product={product} stage={stage} source={source} inspection={inspection} />;
    }
    return <ResultNotice product={product} reason="No readable trajectory was found. Open a saved Zarr or HDF5 trajectory." />;
  }
  const { selected_array: array, arrays, time_s_preview: times, mean_m_preview: means } = trajectory;
  if (!trajectory.path || !array || !arrays.some((a) => a.name === array) ||
      (source.kind === "standalone-file" && (source.path !== (inspection.trajectoryPath ?? trajectory.path) ||
        (source.arrayName && source.arrayName !== array)))) {
    return <ResultNotice product={product} reason="The inspected array does not match this source. Inspect it again." />;
  }
  if (product.kind === "saved_fields") {
    return (
      <ResultPanel product={product} stage={stage} detail={`${trajectory.format} · Selected array ${array}`}>
        <ResultTable
          label="Stored arrays" columns={["Array", "Shape", "Type", "Bytes"]} count={arrays.length}
          row={(i) => {
            const item = arrays[i]!;
            return [item.name, item.shape.join(" × "), item.dtype, item.size_bytes];
          }}
        />
      </ResultPanel>
    );
  }
  if (product.kind === "magnetization") {
    return kernel
      ? <ArchiveFrame product={product} stage={stage} trajectory={trajectory} revision={revision} />
      : <ResultNotice product={product} reason="Connect to the archive service to read a field frame." />;
  }
  if (!times.length || means.length !== 3 || means.some((component) => component.length !== times.length)) {
    return <ResultNotice product={product} reason="This trajectory has no aligned time and mean magnetization preview." />;
  }
  const rows = times.map((time, i) => [time, means[0][i]!, means[1][i]!, means[2][i]!]);
  return (
    <ResultPanel product={product} stage={stage} detail={`${array} · Mean magnetization preview · ${rows.length} samples`}>
      <ScalarSamples stage={stage} columns={["time", "mx", "my", "mz"]} rows={rows} revision={revision} coverage="trajectory preview" />
    </ResultPanel>
  );
}
