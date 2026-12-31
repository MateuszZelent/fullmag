"use client";

import { FolderOpen, Play, Square, Waves } from "lucide-react";
import { useId, useMemo, useState, type ReactNode } from "react";

import type { AnalysisSource } from "@/kernel/analysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { useWorkspaceSessionMode } from "@/kernel/layout/WorkspaceContentScope";
import type { FdmBlochRequest } from "@/kernel/api/apiTypes";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { BLOCH_PATHS, suggestedBlochPath, validateBlochRequest } from "../fdmBlochModel";
import { useFdmBloch } from "../useFdmBloch";
import { BlochDispersionBandCard } from "./BlochDispersionBandCard";

interface Props {
  api?: ControlRoomApi;
  source: AnalysisSource | null;
  scope: string | null;
  children: ReactNode;
}

export function FdmBlochWorkbench(props: Props) {
  const { api, source, scope } = props;
  if (!api?.analysis?.postprocessing?.fdmBloch) return props.children;
  return <BlochWorkspace {...props} api={api} key={JSON.stringify([scope, source?.id])} />;
}

const VIEWS = [
  { value: "new", label: "Calculate" },
  { value: "open", label: "Open job" },
] as const;

function BlochWorkspace({ api, source, scope, children }: Props & { api: ControlRoomApi }) {
  const { snapshot, resource, modeStatus, selected, openMode, clear } = useFdmBloch(api, scope, source?.id ?? null);
  const { pending, job, request, bands, error } = snapshot;
  const [view, setView] = useState<"new" | "open">(job && !request ? "open" : "new");
  const [jobId, setJobId] = useState(job?.job_id ?? "");
  const [path, setPath] = useState(request?.path ?? suggestedBlochPath(source));
  // Keep the existing run's plots in view when the source is unrelated to an FDM equilibrium.
  const sessionMode = useWorkspaceSessionMode();
  const [expanded, setExpanded] = useState(sessionMode === "empty-session" || !source || Boolean(path || job));
  const [route, setRoute] = useState<FdmBlochRequest["route"]>(request?.route ?? "GXMYG");
  const [count, setCount] = useState(String(request?.count ?? 4));
  const [intervals, setIntervals] = useState(String(request?.intervals ?? 2));
  const inputId = useId();
  const draft: FdmBlochRequest = {
    path: path.trim().replace(/\/$/, ""), route, count: Number(count),
    intervals: route === "G" ? 1 : Number(intervals),
  };
  const validation = validateBlochRequest(draft);
  const problem = view === "new" ? validation.error
    : /^[0-9a-f]{32}$/.test(jobId.trim()) ? null : "Enter a 32-character Bloch job ID.";
  const showProblem = Boolean(problem && (view === "new" ? path : jobId));
  const running = job?.state === "running";
  const selection = useMemo(() => ({ selected, open: openMode }), [openMode, selected]);
  const diagnostics = selected && job?.result?.samples[selected.sampleIndex]?.modes[selected.modeIndex];

  return (
    <>
      <section aria-label="FDM Bloch analysis" className="fm-analysis-plots__panel fm-bloch">
        <header className="fm-analysis-plots__header">
          <div className="fm-bloch__line">
            <Waves aria-hidden="true" size={16} />
            <h3>FDM Bloch modes</h3>
            <Badge variant="secondary">CPU · FP64</Badge>
          </div>
          {job ? (
            running ? (
              <Button size="sm" disabled={Boolean(pending)} onClick={() => void resource.refresh(true)}>
                <Square data-icon="inline-start" size={12} aria-hidden="true" />
                {pending === "cancelling" ? "Cancelling…" : "Cancel"}
              </Button>
            ) : (
              <Button size="sm" onClick={() => { clear(); setView("new"); }}>New calculation</Button>
            )
          ) : !expanded ? (
            <Button size="sm" onClick={() => setExpanded(true)}>Analyze Zarr</Button>
          ) : (
            <SegmentedControl
              aria-label="Bloch job action" options={VIEWS} value={view} onValueChange={setView}
              disabled={Boolean(pending)}
            />
          )}
        </header>
        {!job && expanded && (
          <form
            className="fm-bloch__content"
            onSubmit={(event) => {
              event.preventDefault();
              if (problem || pending) return;
              if (view === "new") void resource.submit(draft);
              else void resource.open(jobId.trim());
            }}
          >
            {view === "new" ? (
              <>
                <label className="fm-bloch__control">
                  Equilibrium Zarr path
                  <Input
                    autoComplete="off" spellCheck={false} value={path} disabled={Boolean(pending)}
                    placeholder="/user-data/film/film.zarr" onChange={(event) => setPath(event.target.value)}
                    aria-describedby={inputId} className="font-mono"
                  />
                </label>
                <div className="fm-bloch__controls">
                  <div className="fm-bloch__control">
                    <span>Wavevector path</span>
                    <Select value={route} onValueChange={(v) => setRoute(v as FdmBlochRequest["route"])} disabled={Boolean(pending)}>
                      <SelectTrigger aria-label="Wavevector path" density="compact"><SelectValue /></SelectTrigger>
                      <SelectContent>
                        {Object.entries(BLOCH_PATHS).map(([id, label]) => (
                          <SelectItem value={id} key={id}>{label}</SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <label className="fm-bloch__control">
                    Intervals per segment
                    <Input type="number" min={1} max={16} step={1} disabled={Boolean(pending) || route === "G"}
                      value={route === "G" ? "" : intervals} onChange={(event) => setIntervals(event.target.value)} />
                  </label>
                  <label className="fm-bloch__control">
                    Modes per point
                    <Input type="number" min={1} max={32} step={1} disabled={Boolean(pending)}
                      value={count} onChange={(event) => setCount(event.target.value)} />
                  </label>
                  <Button type="submit" disabled={Boolean(problem || pending)} disabledReason={problem} variant="primary">
                    <Play data-icon="inline-start" size={13} aria-hidden="true" />
                    {pending ? "Starting…" : "Compute bands"}
                  </Button>
                </div>
                <span id={inputId} role={showProblem ? "alert" : undefined} className="fm-bloch__note">
                  {showProblem ? problem : validation.error
                    ? "Use a converged Fullmag FDM equilibrium on the server. No time trajectory is required."
                    : `${validation.samples} k-points · ${validation.vectors} modes · Periodic x, y · Open z · No damping`}
                </span>
              </>
            ) : (
              <div className="fm-bloch__line">
                <label className="fm-bloch__control grow">
                  Job ID
                  <Input className="font-mono" autoComplete="off" spellCheck={false} value={jobId}
                    disabled={Boolean(pending)} onChange={(event) => setJobId(event.target.value)} />
                </label>
                <Button type="submit" disabled={Boolean(problem || pending)} disabledReason={problem} variant="primary">
                  <FolderOpen data-icon="inline-start" size={14} aria-hidden="true" />
                  {pending ? "Opening…" : "Load job"}
                </Button>
                {showProblem && <span className="fm-bloch__note">{problem}</span>}
              </div>
            )}
          </form>
        )}
        {job && (
          <div className="fm-bloch__content">
            <div className="fm-bloch__line">
              {error && running ? (
                <Badge variant="warning">Status unavailable</Badge>
              ) : (
                <Badge variant={job.state === "failed" ? "danger" : running ? "accent" : bands ? "success" : "secondary"}>
                  {job.state}
                </Badge>
              )}
              <span role={job.state === "failed" ? "alert" : "status"}>
                {error && running && "Last update · "}{job.message}
              </span>
              {running && !error && <progress aria-label="Solving Bloch modes" />}
              {job.result && (
                <span className="fm-bloch__note">
                  {job.result.grid.join(" × ")} cells · Max residual {job.result.max_residual.toExponential(2)}
                </span>
              )}
            </div>
            <div className="fm-bloch__line fm-bloch__note">
              <span>Job ID <code className="select-all">{job.job_id}</code></span>
              {request && <span>{request.path}</span>}
              {job.result && (
                <details>
                  <summary>Source and grid</summary>
                  <span>{job.result.cell_m.map((v) => +(v * 1e9).toPrecision(5)).join(" × ")} nm per cell</span>
                  <div>Source hash <code className="select-all">{job.result.source_hash}</code></div>
                </details>
              )}
            </div>
          </div>
        )}
        {error && (
          <div role="alert" className="fm-bloch__content">
            {error}
            {running && (
              <div className="fm-bloch__line">
                <Button size="sm" onClick={() => void resource.refresh()}>Retry status</Button>
                <Button
                  size="sm"
                  title="Keep this ID and return to the job form without cancelling"
                  onClick={() => {
                    setJobId(job.job_id);
                    setView("open");
                    clear();
                  }}
                >
                  Back to jobs
                </Button>
              </div>
            )}
          </div>
        )}
      </section>

      {bands && (
        <>
          <BlochDispersionBandCard payload={bands} fieldSelection={selection} />
          <section aria-label="Bloch mode selection" className="fm-analysis-plots__panel fm-bloch">
            <div className="fm-bloch__content">
              <div className="fm-bloch__line">
                <div className="fm-bloch__control grow">
                  <span>Spatial mode</span>
                  <Select
                    value={selected?.id ?? ""}
                    onValueChange={(id) => {
                      const mode = bands.modes.find((m) => m.id === id);
                      if (mode) void openMode(mode);
                    }}
                  >
                    <SelectTrigger aria-label="Spatial Bloch mode" density="compact">
                      <SelectValue placeholder="Choose a mode or click a point" />
                    </SelectTrigger>
                    <SelectContent>
                      {bands.modes.map((mode) => (
                        <SelectItem value={mode.id} key={mode.id}>
                          {mode.sampleIndex + 1} · {mode.sampleLabel || "k"} · {mode.label} · {mode.frequencyGHz.toFixed(5)} GHz
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                {selected && (
                  <Button size="sm" onClick={() => void openMode(selected)}>Show map</Button>
                )}
              </div>
              {modeStatus.loading && <span role="status">Loading complex mode…</span>}
              {modeStatus.error && <span role="alert">{modeStatus.error}</span>}
              {selected && diagnostics && (
                <span className="fm-bloch__note">
                  k = ({selected.kVectorRadPerM.map((v) => +(v * 1e-6).toFixed(5)).join(", ")}) rad/μm
                  {" · "}Residual {diagnostics.residual.toExponential(2)}
                  {selected.sampleIndex > 0 && ` · Overlap ${diagnostics.overlap.toFixed(4)}`}
                </span>
              )}
            </div>
          </section>
        </>
      )}
      {!job && !pending && children}
    </>
  );
}
