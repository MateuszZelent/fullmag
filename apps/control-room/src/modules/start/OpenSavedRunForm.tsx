"use client";

import { ChartSpline, FolderOpen, PlayCircle } from "lucide-react";
import { useId, useState } from "react";

import {
  ANALYZE_VIEWPORT_MODULE_ID,
  type AnalysisSource,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import type { KernelApi } from "@/kernel/types";
import type { TrajectoryFormat } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import { Input } from "@/shared/ui/Input";

function inferStandaloneTrajectoryFormat(path: string): TrajectoryFormat | null {
  const lower = path.trim().toLowerCase();
  if (lower.endsWith(".zarr.zip")) return "zarr_zip";
  if (lower.endsWith(".zarr")) return "zarr_v3";
  if (lower.endsWith(".h5") || lower.endsWith(".hdf5")) return "hdf5";
  return null;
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
  const trajectoryFormat = inferStandaloneTrajectoryFormat(trimmed);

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

/**
 * Start-screen entry points for sessionless Analyze Studio (`empty-session`,
 * external simulation folder / sweep batch / `.zarr` / `.h5`, and durable
 * saved project runs) — none of these start a live simulation session.
 */
export function OpenSavedRunForm({ kernel }: { kernel: KernelApi }) {
  const id = useId();
  const [analyzePath, setAnalyzePath] = useState("");
  const [asFolderBatch, setAsFolderBatch] = useState(false);
  const [analyzePending, setAnalyzePending] = useState(false);
  const [analyzeError, setAnalyzeError] = useState<string | null>(null);

  const [projectId, setProjectId] = useState("");
  const [runId, setRunId] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const openEmptyAnalyzeStudio = () => {
    setAnalyzeError(null);
    analyzeSessionTabs.openNew({
      mode: "empty-session",
      initialAnalysisState: { activeModuleId: "analysis.runs" },
    });
    kernel.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    kernel.layout.setFocusedSlot("viewport-main");
  };

  const openPathInAnalyze = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const trimmed = analyzePath.trim();
    if (!trimmed || analyzePending) return;
    setAnalyzePending(true);
    setAnalyzeError(null);
    try {
      const source = buildStartAnalyzeSourceFromPath(trimmed, {
        asFolderBatch,
      });
      const moduleId =
        source.kind === "standalone-file" || source.kind === "folder-batch"
          ? ("analysis.postprocess" as const)
          : ("analysis.runs" as const);
      analyzeSessionTabs.openNew({
        mode: "standalone-folder",
        title: source.label,
        initialAnalysisState: {
          activeSource: source,
          activeModuleId: moduleId,
        },
      });
      kernel.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
      kernel.layout.setFocusedSlot("viewport-main");
      setAnalyzePath("");
    } catch (failure) {
      setAnalyzeError(
        failure instanceof Error ? failure.message : String(failure),
      );
    } finally {
      setAnalyzePending(false);
    }
  };

  const openServerBrowser = async () => {
    if (!kernel.requestServerFileBrowser) return;
    setAnalyzeError(null);
    try {
      const selection = await kernel.requestServerFileBrowser({
        allowCreateFolder: false,
        allowUpload: false,
        confirmLabel: "Select",
        extensions: asFolderBatch ? undefined : [".zarr", ".zarr.zip", ".h5", ".hdf5"],
        initialPath: analyzePath.trim() || null,
        mode: asFolderBatch ? "select-dir" : "open-file",
        title: asFolderBatch
          ? "Select Sweep or Simulation Folder"
          : "Select Run Folder or Trajectory (.zarr / .h5)",
      });
      if (selection) {
        setAnalyzePath(selection.path);
      }
    } catch (failure) {
      setAnalyzeError(
        failure instanceof Error ? failure.message : String(failure),
      );
    }
  };

  return (
    <div className="grid gap-3" data-start-analyze-entry="true">
      <section
        aria-label="Open Analyze Studio without a live session"
        className="fm-saved-run-open"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2>Start offline postprocessing</h2>
            <p>
              Open an empty Analyze Studio session immediately, or point directly
              to an FDM/FEM simulation folder, multi-run sweep folder, or{" "}
              <code>.zarr</code> / <code>.h5</code> trajectory.
            </p>
          </div>
          <Button
            data-start-open-analyze-empty="true"
            size="sm"
            type="button"
            variant="primary"
            onClick={openEmptyAnalyzeStudio}
          >
            <ChartSpline aria-hidden="true" size={14} />
            <span>Open Analyze Studio (Empty Session)</span>
          </Button>
        </div>

        <form
          aria-label="Open folder, sweep batch, or trajectory in Analyze Studio"
          className="grid gap-2 pt-2"
          data-start-open-analyze-path="true"
          onSubmit={openPathInAnalyze}
        >
          <label htmlFor={`${id}-analyze-path`}>
            Simulation folder, sweep folder, or .zarr / .h5 path
          </label>
          <div className="flex flex-wrap items-center gap-2">
            <Input
              autoComplete="off"
              className="min-w-0 flex-1"
              id={`${id}-analyze-path`}
              placeholder="/path/to/run_dir, /path/to/sweep_folder, or /path/to/m_t.zarr"
              value={analyzePath}
              onChange={(event) => setAnalyzePath(event.target.value)}
            />
            {kernel.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser ? (
              <Button
                disabled={analyzePending}
                onClick={() => void openServerBrowser()}
                size="sm"
                type="button"
                variant="secondary"
              >
                <FolderOpen aria-hidden="true" size={14} />
                <span>Browse…</span>
              </Button>
            ) : null}
            <Button
              disabled={analyzePending || !analyzePath.trim()}
              size="sm"
              type="submit"
              variant="secondary"
            >
              {asFolderBatch ? (
                <FolderOpen aria-hidden="true" size={14} />
              ) : (
                <PlayCircle aria-hidden="true" size={14} />
              )}
              <span>
                {analyzePending
                  ? "Opening in Analyze…"
                  : asFolderBatch
                    ? "Open Folder / Batch"
                    : "Open in Analyze"}
              </span>
            </Button>
          </div>
          <label className="inline-flex items-center gap-2 text-fm-xs text-fm-secondary">
            <Checkbox
              aria-label="Treat folder as multi-run sweep batch"
              checked={asFolderBatch}
              onChange={(event) => setAsFolderBatch(event.target.checked)}
            />
            <span>Treat directory as multi-run sweep / Folder Batch</span>
          </label>
          {analyzeError ? <p role="alert">{analyzeError}</p> : null}
        </form>
      </section>

      {kernel.savedRun ? (
        <form
          className="fm-saved-run-open"
          aria-label="Open saved run"
          onSubmit={async (event) => {
            event.preventDefault();
            if (pending) return;
            setPending(true);
            setError(null);
            try {
              const outcome = await kernel.commands.execute(
                "workspace.open-saved-run",
                createCommandContext("inspector", kernel, {
                  sessionScopeKey: null,
                  feedback: "local",
                  input: { projectId, runId },
                }),
              );
              if (outcome.status !== "completed") {
                setError(outcome.message ?? "Could not open the saved run.");
              } else {
                const trimmedProject = projectId.trim();
                const trimmedRun = runId.trim();
                analyzeSessionTabs.openNew({
                  mode: "project-readonly",
                  title: trimmedRun,
                  initialAnalysisState: {
                    activeSource: {
                      kind: "saved-run",
                      id: `saved-run:${trimmedProject}:${trimmedRun}`,
                      apiBaseUrl: kernel.api.getBaseUrl(),
                      projectId: trimmedProject,
                      runId: trimmedRun,
                      label: trimmedRun,
                    },
                    activeModuleId: "analysis.runs",
                  },
                });
                kernel.layout.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
              }
            } catch (failure) {
              setError(
                failure instanceof Error ? failure.message : String(failure),
              );
            } finally {
              setPending(false);
            }
          }}
        >
          <h2>Open saved run</h2>
          <p>
            Inspect stored fields without starting a simulation. Enter the
            project and run IDs from the result.
          </p>
          <label htmlFor={`${id}-project`}>Project ID</label>
          <Input
            id={`${id}-project`}
            value={projectId}
            onChange={(event) => setProjectId(event.target.value)}
            required
            autoComplete="off"
          />
          <label htmlFor={`${id}-run`}>Run ID</label>
          <Input
            id={`${id}-run`}
            value={runId}
            onChange={(event) => setRunId(event.target.value)}
            required
            autoComplete="off"
          />
          <Button
            type="submit"
            variant="secondary"
            disabled={pending || !projectId.trim() || !runId.trim()}
          >
            {pending ? "Checking saved run…" : "Open saved run"}
          </Button>
          {error ? <p role="alert">{error}</p> : null}
        </form>
      ) : null}
    </div>
  );
}
