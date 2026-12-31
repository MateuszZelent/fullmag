"use client";

import { useEffect, useState } from "react";

import { useOptionalKernel } from "@/kernel/KernelContext";
import type { AnalysisInputBinding, AnalyzeWorkspaceStore } from "@/kernel/analysis";
import {
  bindSignalDataset, inspectedRecording, type SignalRecording,
} from "@/shared/domain/analysis/signalRecording";
import { createTrajectoryPostprocessingClient } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";

export interface RecordingChange {
  readonly arrayName: string | null;
  readonly inputBindings?: readonly AnalysisInputBinding[];
}

/** Array choices only fetch metadata. Compute remains an explicit, separate command. */
export function SignalRecordingField({
  workspace, selection, bindings = [], onChange,
}: {
  readonly workspace: AnalyzeWorkspaceStore;
  readonly selection: SignalRecording;
  readonly bindings?: readonly AnalysisInputBinding[];
  readonly onChange: (change: RecordingChange) => void;
}) {
  const api = useOptionalKernel()?.api;
  const { source, record, dataset, datasets, arrays, key, pending, path, arrayName } = selection;
  const [failure, setFailure] = useState<{ key: string; message: string } | null>(null);
  const [retry, setRetry] = useState(0);

  useEffect(() => {
    if (!pending || !key || !api || !record || !path || !source) return;
    const generation = workspace.getResetGeneration();
    const revision = workspace.get().sourceRevisions[source.id];
    const controller = new AbortController();
    const current = () => !controller.signal.aborted && workspace.getResetGeneration() === generation &&
      workspace.get().sourceRevisions[source.id] === revision &&
      workspace.get().sourceInspections[source.id] === record;
    const client = createTrajectoryPostprocessingClient({
      api, sessionless: source.kind !== "active-study", fallbackToLocal: false,
    });
    void client.inspectTrajectory({ path, array_name: arrayName }, { signal: controller.signal })
      .then(result => {
        if (current()) workspace.setSourceInspection(source.id, inspectedRecording(record, path, arrayName, result));
      })
      .catch(error => {
        if (current()) setFailure({ key, message: error instanceof Error ? error.message : "Inspection failed." });
      });
    return () => controller.abort();
  }, [api, arrayName, key, path, pending, record, retry, source, workspace]);

  if (!source) return null;
  const datasetKey = (row: typeof datasets[number]) => JSON.stringify([row.stageId, row.datasetId]);
  const showFile = datasets.length > 1 || (datasets.length === 1 && (!dataset || selection.unavailable));
  const showArray = arrays.length > 1 || (arrays.length > 0 && !arrays.some(row => row.name === arrayName));
  if (!showFile && !showArray && !pending && !arrayName) return null;
  return (
    <div className="grid min-w-0 gap-2 text-xs">
      {showFile ? (
        <Select value={selection.unavailable ? "" : (dataset ? datasetKey(dataset) : "")} onValueChange={id => {
          const next = datasets.find(row => datasetKey(row) === id);
          if (next) onChange({ arrayName: null, inputBindings: bindSignalDataset(source, next, bindings) });
        }}>
          <SelectTrigger aria-label="Recording" density="compact">
            <SelectValue placeholder="Choose a recording" />
          </SelectTrigger>
          <SelectContent>
            {datasets.map(row => (
              <SelectItem key={datasetKey(row)} value={datasetKey(row)}>
                {row.stageId ? row.stageId + " · " : ""}{row.label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      ) : null}
      {showArray ? (
        <label className="grid min-w-0 gap-1">
          <span>Recorded array</span>
          <Select value={arrayName ?? ""} onValueChange={name => onChange({ arrayName: name })}>
            <SelectTrigger aria-label="Recorded array" density="compact"><SelectValue /></SelectTrigger>
            <SelectContent>
              {arrays.map(row => (
                <SelectItem key={row.name} value={row.name}>
                  {row.name} · {row.shape.join(" × ")}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>
      ) : arrayName ? <p className="break-all text-fm-muted">Recorded array · {arrayName}</p> : null}
      {pending && failure && failure.key === key ? (
        <p role="alert">{failure.message} <button type="button" className="underline" onClick={() => {
          setFailure(null);
          setRetry(n => n + 1);
        }}>Retry</button></p>
      ) : pending ? <p role="status">{api ? "Reading metadata…" : "Connect to inspect this recording."}</p> : null}
    </div>
  );
}
