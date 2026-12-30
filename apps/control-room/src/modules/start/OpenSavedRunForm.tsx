"use client";

import { ChartSpline, ChevronDown, FolderOpen, Folders, Plus, X } from "lucide-react";
import { lazy, Suspense, useId, useRef, useState, type FormEvent } from "react";

import {
  ANALYZE_VIEWPORT_MODULE_ID,
  openAnalyzeSource,
  type AnalysisSource,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import { readReport } from "@/kernel/persistence/skyrmionWorkspace";
import { homeView } from "@/kernel/layout/homeView";
import type { KernelApi } from "@/kernel/types";
import type { TrajectoryFormat } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/shared/ui/DropdownMenu";
import { Input } from "@/shared/ui/Input";
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from "@/shared/ui/InputGroup";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import { metaString, type ApiWorkspaceItem } from "./model/workspaceApiTypes";
import { AnalyzeResults } from "./sections/AnalyzeSectionResults";

const SkyrmionReportPanel = lazy(async () => {
  const postprocess = await import("@/modules/analysis-postprocess/public");
  return { default: postprocess.SkyrmionReportPanel };
});

function inferStandaloneTrajectoryFormat(path: string): TrajectoryFormat | null {
  const lower = path.trim().replace(/[\\/]+$/, "").toLowerCase();
  if (lower.endsWith(".zarr.zip")) return "zarr_zip";
  if (lower.endsWith(".zarr")) return "zarr_v3";
  if (lower.endsWith(".h5") || lower.endsWith(".hdf5")) return "hdf5";
  return null;
}

function detectAnalyzePathBadge(
  rawPath: string,
  asFolderBatch: boolean,
): { readonly label: string; readonly variant: "accent" | "secondary" | "warning" } | null {
  const trimmed = rawPath.trim();
  if (!trimmed) return null;
  const format = inferStandaloneTrajectoryFormat(trimmed);
  if (format === "zarr_v3") return { label: "Zarr v3", variant: "accent" };
  if (format === "zarr_zip") return { label: "Zarr Zip", variant: "accent" };
  if (format === "hdf5") return { label: "HDF5", variant: "accent" };
  if (asFolderBatch) return { label: "Folder Sweep", variant: "warning" };
  return { label: "Run Folder", variant: "secondary" };
}

function basenameFromPath(rawPath: string): string {
  const cleaned = rawPath.trim().replace(/[\\/]+$/, "");
  const parts = cleaned.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? cleaned;
}

/**
 * Pure source builder for Start-screen Analyze launch paths (no live session required).
 */
export function buildStartAnalyzeSourceFromPath(
  rawPath: string,
  options: { readonly asFolderBatch?: boolean } = {},
): AnalysisSource {
  const trimmed = rawPath.trim();
  const label = basenameFromPath(trimmed) || "Analysis source";
  if (!trimmed) throw new Error("Enter a trajectory or folder path.");
  const trajectoryFormat = inferStandaloneTrajectoryFormat(trimmed);
  if (trajectoryFormat && options.asFolderBatch) throw new Error("Select the parent folder of the sweep, not an individual trajectory.");
  if (!trajectoryFormat && /\.(?:fms|py|mx3|mif|msh|stl|omf|ovf|npy|pdf|zip|png|jpg|svg|mp4|vtk)$/i.test(trimmed)) {
    throw new Error("Choose a run folder or a .zarr, .zarr.zip, .h5 or .hdf5 trajectory.");
  }

  if (trajectoryFormat) {
    return {
      kind: "standalone-file",
      id: `standalone-file:${trimmed}`,
      path: trimmed,
      format: trajectoryFormat,
      label,
    };
  }

  if (options.asFolderBatch) {
    return {
      kind: "folder-batch",
      id: `folder-batch:${trimmed}`,
      rootPath: trimmed,
      label,
      memberPaths: [],
      discoveryRevision: 0,
    };
  }

  return {
    kind: "saved-run",
    id: `saved-run:folder:${trimmed}`,
    runId: label,
    folderPath: trimmed,
    label,
  };
}

export interface OpenSavedRunFormProps {
  readonly kernel: KernelApi;
  readonly hideEmptySessionAction?: boolean;
  readonly recentResults?: readonly ApiWorkspaceItem[];
}

const SOURCE_MODES = [
  { label: "Trajectory or folder", value: "path" },
  { label: "Sweep", value: "sweep" },
  { label: "Run ID", value: "id" },
  { label: "Skyrmion report", value: "skyrmion" },
] as const;
type SourceMode = typeof SOURCE_MODES[number]["value"];

function indexedSource(item: ApiWorkspaceItem): AnalysisSource {
  return {
    kind: "saved-run",
    id: "saved-run:workspace-item:" + item.id,
    runId: metaString(item, "run_id") ?? item.id,
    workspaceItemId: item.id,
    folderPath: item.path,
    label: item.name,
  };
}

function openAnalyze(kernel: KernelApi, source?: AnalysisSource, comparison?: AnalysisSource) {
  const initialSources: AnalysisSource[] = [
    ...(source ? [source] : []),
    ...(comparison && comparison.id !== source?.id ? [comparison] : []),
  ];
  analyzeSessionTabs.openNew({
    mode: !source ? "empty-session" : source.kind === "saved-run" && !source.folderPath ? "project-readonly" : "standalone-folder",
    title: source?.label,
    leftDrawerView: "analyze-tree",
    initialAnalysisState: {
      ...(source ? { activeSource: source } : {}),
      ...(comparison ? { pinnedCompareSources: [comparison] } : {}),
      activeModuleId: "analysis.runs",
    },
    initialWorkspaceState: {
      sources: initialSources,
      selection: source ? { kind: "source", sourceId: source.id } : { kind: "none" },
    },
  });
  kernel.layout?.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
  kernel.layout?.setFocusedSlot("viewport-main");
  homeView.close();
  if (source && kernel.api && kernel.analyzeWorkspace) {
    void openAnalyzeSource(
      { source },
      {
        api: kernel.api,
        analysisContext: kernel.analysisContext,
        analyzeWorkspace: kernel.analyzeWorkspace,
        derivedRegistry: kernel.derivedDatasets,
        layout: kernel.layout,
      },
    );
  }
}

export function EmptyAnalyzeSessionButton({ kernel }: { readonly kernel: KernelApi }) {
  return (
    <Button data-start-open-analyze-empty="true" onClick={() => openAnalyze(kernel)} type="button">
      <Plus aria-hidden="true" data-icon="inline-start" size={16} />Empty session
    </Button>
  );
}

const textOptions = {
  autoCapitalize: "none", autoComplete: "off", autoCorrect: "off", required: true, spellCheck: false,
} as const;

export function OpenSavedRunForm({
  kernel, hideEmptySessionAction = false, recentResults,
}: OpenSavedRunFormProps) {
  const id = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const sessionId = kernel.api?.getActiveSessionId?.() ?? null;
  const [selectedMode, setMode] = useState<SourceMode>(() =>
    sessionId && readReport(sessionId)?.open ? "skyrmion" : "path",
  );
  const mode = selectedMode === "id" && !kernel.savedRun ? "path" : selectedMode;
  const [path, setPath] = useState("");
  const [project, setProject] = useState("");
  const [run, setRun] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [invalidPath, setInvalidPath] = useState(false);
  const sweep = mode === "sweep";
  const detected = detectAnalyzePathBadge(path, sweep);
  const byId = mode === "id";
  const disabledReason = byId ? (!project.trim() || !run.trim() ? "Enter both a Project ID and a Run ID." : null) :
    !path.trim() ? "Enter a path or browse for a source." : null;

  function changePath(value: string) {
    setPath(value);
    setError(null);
    setInvalidPath(false);
  }

  async function browse(folder: boolean) {
    if (pending || !kernel.requestServerFileBrowser) return;
    setError(null);
    setPending(true);
    try {
      const selection = await kernel.requestServerFileBrowser({
        allowCreateFolder: false,
        allowUpload: false,
        confirmLabel: "Select",
        extensions: folder ? undefined : [".zarr", ".zarr.zip", ".h5", ".hdf5"],
        initialPath: path.trim() || null,
        mode: folder ? "select-dir" : "open-file",
        title: sweep ? "Select sweep folder" : folder ? "Select run folder" : "Select trajectory",
      });
      if (selection) changePath(selection.path);
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setPending(false);
    }
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending || disabledReason) return;
    setError(null);
    if (!byId) {
      try {
        openAnalyze(kernel, buildStartAnalyzeSourceFromPath(path, { asFolderBatch: sweep }));
      } catch (failure) {
        setInvalidPath(true);
        setError(failure instanceof Error ? failure.message : String(failure));
        inputRef.current?.focus();
      }
      return;
    }
    const projectId = project.trim();
    const runId = run.trim();
    setPending(true);
    try {
      const outcome = await kernel.commands.execute(
        "workspace.open-saved-run",
        createCommandContext("inspector", kernel, {
          sessionScopeKey: null, feedback: "local", input: { projectId, runId },
        }),
      );
      if (outcome.status !== "completed") {
        setError(outcome.message ?? "Could not open the saved run.");
        return;
      }
      openAnalyze(kernel, {
        kind: "saved-run",
        id: "saved-run:" + projectId + ":" + runId,
        apiBaseUrl: kernel.api.getBaseUrl(),
        projectId, runId, label: runId,
      });
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setPending(false);
    }
  }

  return (
    <div className="fm-data-stack" data-start-analyze-entry="true">
      {!hideEmptySessionAction ? <EmptyAnalyzeSessionButton kernel={kernel} /> : null}
      <AnalyzeResults
        onOpen={(item, compare) => openAnalyze(kernel, indexedSource(item), compare ? indexedSource(compare) : undefined)}
        onPickSource={() => {
          setMode("path");
          setError(null);
          setInvalidPath(false);
          requestAnimationFrame(() => inputRef.current?.focus());
        }}
        recentResults={recentResults}
      />
      <section aria-labelledby={id + "-title"} className="fm-data-panel fm-data-pad fm-data-source">
        <div className="fm-data-row fm-data-spread">
          <h2 id={id + "-title"}>Open a source</h2>
          <SegmentedControl
            aria-label="Source type"
            onValueChange={(next) => {
              setMode(next);
              setInvalidPath(false);
              setError(null);
            }}
            columns={kernel.savedRun ? 4 : 3}
            options={SOURCE_MODES.filter((option) => option.value !== "id" || Boolean(kernel.savedRun))}
            pending={pending}
            value={mode}
          />
        </div>
        {mode === "skyrmion" ? (
          <Suspense fallback={<p role="status">Loading Skyrmion report viewer…</p>}>
            <SkyrmionReportPanel defaultOpen key={sessionId} sessionId={sessionId} />
            {sessionId && (
              <div className="flex flex-wrap gap-fm-2">
                <Button type="button" onClick={() => void kernel.commands.execute("study.export-state", createCommandContext("menu", kernel))}>
                  Save Workspace with Results…
                </Button>
                <Button type="button" onClick={() => void kernel.commands.execute("study.export-without-results", createCommandContext("menu", kernel))}>
                  Save without Results…
                </Button>
              </div>
            )}
          </Suspense>
        ) : (
          <>
            <form
              aria-label={byId ? "Open saved run" : "Open folder, sweep batch, or trajectory in Analyze Studio"}
              className="fm-data-load"
              data-start-open-analyze-path={!byId || undefined}
              onSubmit={(event) => void submit(event)}
            >
              {byId ? (
                <>
                  <div>
                    <label htmlFor={id + "-project"}>Project ID</label>
                    <Input {...textOptions} disabled={pending} id={id + "-project"} name="project" onChange={(event) => {
                      setError(null);
                      setProject(event.target.value);
                    }} placeholder="proj_…" value={project} />
                  </div>
                  <div>
                    <label htmlFor={id + "-run"}>Run ID</label>
                    <Input {...textOptions} disabled={pending} id={id + "-run"} name="run" onChange={(event) => {
                      setError(null);
                      setRun(event.target.value);
                    }} placeholder="run-…" value={run} />
                  </div>
                </>
              ) : (
                <>
                  <div className="fm-data-path">
                    <div className="fm-data-row fm-data-spread">
                      <label htmlFor={id + "-path"}>{sweep ? "Sweep folder path" : "Trajectory or run folder path"}</label>
                      {detected ? <Badge data-detected-format={detected.label} variant={detected.variant}>{detected.label}</Badge> : null}
                    </div>
                    <InputGroup className="fm-authoring-input-group">
                      <InputGroupInput
                        {...textOptions}
                        aria-describedby={id + "-hint" + (invalidPath && error ? " " + id + "-error" : "")}
                        aria-invalid={invalidPath}
                        disabled={pending}
                        id={id + "-path"}
                        name="path"
                        onChange={(event) => changePath(event.target.value)}
                        onKeyDown={(event) => {
                          if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                          if (event.key === "Escape" && path) {
                            event.preventDefault();
                            event.stopPropagation();
                            changePath("");
                          }
                        }}
                        placeholder={sweep ? "/path/to/sweep_folder" : "/path/to/run_dir or /path/to/m_t.zarr"}
                        ref={inputRef}
                        value={path}
                      />
                      {path ? (
                        <InputGroupAddon align="inline-end">
                          <TooltipProvider><Tooltip>
                            <TooltipTrigger asChild>
                              <InputGroupButton aria-label="Clear path" className="fm-start-search-clear" disabled={pending}
                                onClick={() => { changePath(""); inputRef.current?.focus(); }}>
                                <X aria-hidden="true" data-icon="inline-start" size={14} />
                              </InputGroupButton>
                            </TooltipTrigger>
                            <TooltipContent>Clear path</TooltipContent>
                          </Tooltip></TooltipProvider>
                        </InputGroupAddon>
                      ) : null}
                    </InputGroup>
                  </div>
                  {kernel.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser ? (
                    sweep ? (
                      <Button disabled={pending} onClick={() => void browse(true)} type="button">
                        <FolderOpen aria-hidden="true" data-icon="inline-start" size={15} />Browse…
                      </Button>
                    ) : (
                      <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                          <Button disabled={pending} type="button">
                            <FolderOpen aria-hidden="true" data-icon="inline-start" size={15} />Browse…
                            <ChevronDown aria-hidden="true" data-icon="inline-end" size={13} />
                          </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                          <DropdownMenuItem onSelect={() => void browse(false)}>Trajectory file…</DropdownMenuItem>
                          <DropdownMenuItem onSelect={() => void browse(true)}>Run or Zarr folder…</DropdownMenuItem>
                        </DropdownMenuContent>
                      </DropdownMenu>
                    )
                  ) : null}
                </>
              )}
              <Button disabled={pending || Boolean(disabledReason)} disabledReason={disabledReason} type="submit" variant="primary">
                {sweep ? <Folders aria-hidden="true" data-icon="inline-start" size={16} /> :
                  <ChartSpline aria-hidden="true" data-icon="inline-start" size={16} />}
                {pending && byId ? "Checking saved run…" : byId ? "Open saved run" : sweep ? "Open sweep" : "Open in Analyze"}
              </Button>
              {error ? <p id={id + "-error"} role="alert">{error}</p> : null}
            </form>
            <p id={id + "-hint"}>{byId ? "Enter both IDs from the same saved result." : sweep ?
              "A sweep collects multiple runs in a folder. Select the parent directory." :
              "Zarr folder, .zarr.zip, .h5, .hdf5 or a single run directory."}</p>
          </>
        )}
      </section>
    </div>
  );
}
