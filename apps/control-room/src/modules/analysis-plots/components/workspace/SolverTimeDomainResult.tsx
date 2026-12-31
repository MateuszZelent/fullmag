"use client";

import { useCallback, useState } from "react";

import type { AnalysisSource, SolverResultProductDescriptor, SourceInspectionRecord } from "@/kernel/analysis";
import type { StudyStageResult } from "@/kernel/api/apiTypes";
import { studyResultCacheKey } from "@/kernel/api/studyResultPlayback";
import { useKernel, useOptionalKernel } from "@/kernel/KernelContext";
import { useStudyResultPlaybackResources, useStudyResultScalarsResource } from "@/kernel/resources/studyResultPlaybackResources";
import { useScalarWindowResource } from "@/kernel/resources/studyRuntimeResources";
import { useResource } from "@/kernel/resources/useResource";
import { useActiveSessionId } from "@/kernel/resources/useSessionCollection";
import { Button } from "@/shared/ui/Button";

import { SolverArchiveSamples } from "./SolverArchiveSamples";
import { ResultNotice, ResultPanel, ResultTable, ScalarSamples, VectorTable, type ResultViewProps } from "./SolverResultSamples";

export function isTimeProduct(product: SolverResultProductDescriptor): boolean {
  return product.kind === "time_traces" || product.kind === "magnetization" || product.kind === "saved_fields";
}

type PinnedProps = ResultViewProps & { result: StudyStageResult };
const WINDOW = 512;

function StudyTraces({ stage, product, result }: PinnedProps) {
  const [start, setStart] = useState(0);
  const { data, error } = useStudyResultScalarsResource(result, start, WINDOW);
  if (error || !data) return <ResultNotice product={product} reason={error?.message} />;
  if (!data.rows.length || !data.columns.length) return <ResultNotice product={product} reason="No scalar samples were retained for this attempt." />;
  const detail = data.coverage === "terminal_sample"
    ? "Only the terminal sample was retained for this attempt."
    : `Samples ${start + 1}–${start + data.rows.length} of ${data.total_rows}`;
  return (
    <ResultPanel product={product} stage={stage} detail={detail}>
      {start || data.next_start != null ? (
        <div className="fm-analyze-stage__actions">
          <Button size="sm" type="button" disabled={!start} onClick={() => setStart(Math.max(0, start - WINDOW))}>
            Previous window
          </Button>
          <Button size="sm" type="button" disabled={data.next_start == null} onClick={() => setStart(data.next_start ?? start)}>
            Next window
          </Button>
        </div>
      ) : null}
      <ScalarSamples
        key={start} rows={data.rows} columns={data.columns} stage={stage}
        coverage={data.coverage} revision={data.content_sha256} offset={start}
      />
    </ResultPanel>
  );
}

function CurrentTraces({ stage, product }: ResultViewProps) {
  const { data, error, status } = useScalarWindowResource({ limit: WINDOW, tail: true });
  if (error || status === "loading") return <ResultNotice product={product} reason={error?.message} />;
  if (!data?.series || data.series.run_id !== stage.runId || data.series.step_id !== stage.stageId ||
      !data.rows.length || !data.columns.length) {
    return <ResultNotice product={product} reason="No scalar series is linked to this stage and run." />;
  }
  return (
    <ResultPanel product={product} stage={stage} detail={`Latest ${data.rows.length} of ${data.total_rows} recorded samples`}>
      <ScalarSamples
        rows={data.rows} columns={data.columns} stage={stage} coverage="latest samples"
        revision={String(data.revision)} offset={data.total_rows - data.rows.length}
      />
    </ResultPanel>
  );
}

// Read just the pinned descriptor for the inventory. Opening Saved Fields
// should not materialize topology or the binary field.
function StudyFields({ stage, product, result }: PinnedProps) {
  const { api } = useKernel();
  const load = useCallback(({ signal }: { signal: AbortSignal }) =>
    api.persistence.projects.studyResultState(result, { signal }), [api, result]);
  const { data, error } = useResource({
    resourceKey: `project:study-result:${studyResultCacheKey(result)}`,
    load, abortStaleInflight: true, retryPolicy: null, notifyOnError: false,
  });
  if (error || !data) return <ResultNotice product={product} reason={error?.message} />;
  const domain = data.geometry;
  const shape = domain.kind === "fdm" ? domain.grid_cells.join(" × ")
    : domain.kind === "fem" ? `${domain.node_count} nodes` : `${domain.layers.length} layers`;
  return (
    <ResultPanel product={product} stage={stage} detail={`Saved state · ${domain.kind} · ${shape}`}>
      <ResultTable
        columns={["Field", "Samples", "Step", "Time (s)"]} count={1} label="Saved Study fields"
        row={() => ["Magnetization", data.sample_count, data.step, data.time_s]}
      />
    </ResultPanel>
  );
}

function StudyMagnetization({ stage, product, result }: PinnedProps) {
  const { state, magnetization } = useStudyResultPlaybackResources(result);
  const error = state.error ?? magnetization.error;
  if (error || !state.data || !magnetization.data) return <ResultNotice product={product} reason={error?.message} />;
  const { time_s, step, geometry, sample_count } = state.data;
  if (magnetization.data.samples.length !== sample_count * 3) {
    return <ResultNotice product={product} reason="The saved field size does not match the recorded domain." />;
  }
  return (
    <ResultPanel product={product} stage={stage} detail={`Saved ${geometry.kind} state · Step ${step} · t = ${time_s} s`}>
      <VectorTable vectors={magnetization.data.samples} />
    </ResultPanel>
  );
}

function PinnedResult({ stage, product, result }: PinnedProps) {
  if (stage.runId !== result.source.run_id || stage.artifactId !== result.artifact_id ||
      (result.authored_stage_id ?? result.source.step_id) !== stage.stageId ||
      (stage.studyStageResult && studyResultCacheKey(stage.studyStageResult) !== studyResultCacheKey(result))) {
    return <ResultNotice product={product} reason="The saved result does not match this stage, run and revision." />;
  }
  if (product.kind === "time_traces") return <StudyTraces product={product} stage={stage} result={result} />;
  if (!result.supports_magnetization_input) {
    return <ResultNotice product={product} reason="The selected result does not provide a saved magnetic state." />;
  }
  return product.kind === "saved_fields"
    ? <StudyFields product={product} stage={stage} result={result} />
    : <StudyMagnetization product={product} stage={stage} result={result} />;
}

function ActiveStudySamples({ stage, product, source }: ResultViewProps & {
  source: Extract<AnalysisSource, { kind: "active-study" }>;
}) {
  const sessionId = useActiveSessionId();
  if (sessionId && sessionId !== "current" && sessionId !== source.sessionId) {
    return <ResultNotice product={product} reason="Return to the Study session that owns this result." />;
  }
  if (stage.studyStageResult) {
    return <PinnedResult product={product} stage={stage} result={stage.studyStageResult} />;
  }
  if (!stage.artifactId && stage.runId && product.kind === "time_traces") {
    return <CurrentTraces product={product} stage={stage} />;
  }
  return <ResultNotice product={product} reason="No saved artifact is linked to this stage. Open its output archive if available." />;
}

export function SolverTimeDomainResult({ product, stage, source, inspection }: ResultViewProps & {
  source: AnalysisSource | null;
  inspection?: SourceInspectionRecord;
}) {
  const kernel = useOptionalKernel();
  if (!source || source.id !== stage.sourceId || stage.isArchiveBacked === (source.kind === "active-study")) {
    return <ResultNotice product={product} reason="Reopen the source that owns this stage." />;
  }
  if (source.kind === "active-study" || (source.kind === "saved-run" && source.studyStageResult)) {
    if (!kernel) return <ResultNotice product={product} reason="Connect to the Study result service to read this attempt." />;
    if (source.kind === "active-study") return <ActiveStudySamples stage={stage} product={product} source={source} />;
    if (source.studyStageResult) return <PinnedResult stage={stage} product={product} result={source.studyStageResult} />;
  }
  if (inspection?.status === "inspecting") return <ResultNotice product={product} />;
  if (inspection?.status !== "ready") {
    return <ResultNotice product={product} reason={inspection?.errorMessage || "Inspect this archive before opening its results."} />;
  }
  return <SolverArchiveSamples stage={stage} product={product} source={source} inspection={inspection} />;
}
