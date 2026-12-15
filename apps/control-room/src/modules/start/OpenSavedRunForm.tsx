"use client";

import { ChartSpline, FolderOpen, PlayCircle, X } from "lucide-react";
import { useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import {
  ANALYZE_VIEWPORT_MODULE_ID,
  type AnalysisSource,
} from "@/kernel/analysis";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { analyzeSessionTabs } from "@/kernel/layout/analyzeSessionTabs";
import { homeView } from "@/kernel/layout/homeView";
import type { KernelApi } from "@/kernel/types";
import type { TrajectoryFormat } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import { DisabledReason } from "@/shared/ui/DisabledReason";
import { Input } from "@/shared/ui/Input";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";

import { FilenameLabel } from "./home/filenameParts";
import { formatBytes, formatOpened, shortenPath } from "./model/recentIndex";
import { resultChip, resultSourceName } from "./model/resultModel";
import { displayPath, folderOf } from "./model/scriptRowModel";
import { useWorkspaceItems } from "./model/useWorkspaceItems";
import type { ApiWorkspaceItem } from "./model/workspaceApiTypes";
import { StatusPill } from "./ui/StatusPill";

const MAX_RECENT_RESULTS = 6;

function inferStandaloneTrajectoryFormat(path: string): TrajectoryFormat | null {
  const lower = path.trim().toLowerCase();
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

export interface OpenSavedRunFormProps {
  readonly kernel: KernelApi;
  readonly hideEmptySessionAction?: boolean;
  readonly recentResults?: readonly ApiWorkspaceItem[];
}

function LiveWorkspaceRecentResults({
  onOpenItem,
}: {
  readonly onOpenItem: (item: ApiWorkspaceItem) => void;
}) {
  const workspace = useWorkspaceItems();
  const items = useMemo(
    () =>
      workspace.state.kind === "ready"
        ? workspace.state.list.items
            .filter((item) => item.kind === "result" && item.status !== "missing")
            .slice(0, MAX_RECENT_RESULTS)
        : [],
    [workspace.state],
  );
  const loading = workspace.state.kind === "loading";
  return <RecentResultsDatasetRows items={items} loading={loading} onOpenItem={onOpenItem} />;
}

function RecentResultsDatasetRows({
  items,
  loading = false,
  onOpenItem,
}: {
  readonly items: readonly ApiWorkspaceItem[];
  readonly loading?: boolean;
  readonly onOpenItem: (item: ApiWorkspaceItem) => void;
}) {
  if (loading && items.length === 0) {
    return (
      <p className="fm-start-inspector__note" role="status">
        Reading indexed result datasets…
      </p>
    );
  }
  if (items.length === 0) {
    return (
      <p className="fm-start-inspector__note">
        Indexed <code>.zarr</code> result datasets from your workspace folders appear here for
        one-click playback.
      </p>
    );
  }
  return (
    <ul aria-label="Recent indexed result datasets" className="fm-analyze-results-list">
      {items.map((item) => {
        const chip = resultChip(item);
        const source = resultSourceName(item);
        const path = displayPath(item.path);
        const openedLabel = formatOpened(item.modifiedAt ?? item.lastUsedAt);
        return (
          <li className="fm-analyze-result-row" data-result-id={item.id} key={item.id}>
            <div className="fm-analyze-result-row__meta">
              <div className="fm-analyze-result-row__title">
                <FilenameLabel value={item.name} />
                <Badge variant="secondary">
                  <code>.zarr</code>
                </Badge>
                {chip ? <StatusPill label={chip.label || undefined} status={chip.status} /> : null}
              </div>
              <div className="fm-analyze-result-row__sub">
                {source ? `from ${source}` : shortenPath(folderOf(path), 3)} ·{" "}
                {formatBytes(item.sizeBytes)}
                {openedLabel ? ` · ${openedLabel}` : ""}
              </div>
            </div>
            <Button
              aria-label={`Open ${item.name} in Analyze Studio`}
              data-action="open-indexed-result"
              onClick={() => onOpenItem(item)}
              size="sm"
              type="button"
              variant="secondary"
            >
              <PlayCircle aria-hidden="true" size={14} />
              <span>Open in Analyze</span>
            </Button>
          </li>
        );
      })}
    </ul>
  );
}

/**
 * Start-screen entry points for sessionless Analyze Studio (`empty-session`,
 * external simulation folder / sweep batch / `.zarr` / `.h5`, recent indexed
 * result datasets, and durable saved project runs) — none start a solver.
 */
export function OpenSavedRunForm({
  kernel,
  hideEmptySessionAction = false,
  recentResults,
}: OpenSavedRunFormProps) {
  const id = useId();
  const optionalKernel = useOptionalKernel();
  const canQueryLiveWorkspace = Boolean(
    recentResults === undefined &&
      optionalKernel?.resources &&
      optionalKernel?.api?.workspace?.items,
  );
  const pathInputRef = useRef<HTMLInputElement>(null);

  const [analyzePath, setAnalyzePath] = useState("");
  const [asFolderBatch, setAsFolderBatch] = useState(false);
  const [analyzePending, setAnalyzePending] = useState(false);
  const [analyzeError, setAnalyzeError] = useState<string | null>(null);

  const [projectId, setProjectId] = useState("");
  const [runId, setRunId] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const detectedBadge = detectAnalyzePathBadge(analyzePath, asFolderBatch);

  const openEmptyAnalyzeStudio = () => {
    setAnalyzeError(null);
    analyzeSessionTabs.openNew({
      mode: "empty-session",
      initialAnalysisState: { activeModuleId: "analysis.runs" },
    });
    kernel.layout?.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    kernel.layout?.setFocusedSlot("viewport-main");
    homeView.close();
  };

  const openIndexedResult = (item: ApiWorkspaceItem) => {
    setAnalyzeError(null);
    analyzeSessionTabs.openNew({
      mode: "standalone-folder",
      title: item.name,
      initialAnalysisState: {
        activeSource: {
          kind: "saved-run",
          id: `saved-run:workspace-item:${item.id}`,
          runId: item.id,
          workspaceItemId: item.id,
          folderPath: item.path,
          label: item.name,
        },
        activeModuleId: "analysis.runs",
      },
    });
    kernel.layout?.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
    kernel.layout?.setFocusedSlot("viewport-main");
    homeView.close();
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
      kernel.layout?.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
      kernel.layout?.setFocusedSlot("viewport-main");
      homeView.close();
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

  const onPathKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape" && analyzePath) {
      event.preventDefault();
      setAnalyzePath("");
    }
  };

  const pathEmpty = !analyzePath.trim();
  const openPathButton = (
    <Button
      disabled={analyzePending || pathEmpty}
      size="sm"
      type="submit"
      variant="primary"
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
  );

  const savedRunMissing = !projectId.trim() || !runId.trim();
  const savedRunButton = (
    <Button
      disabled={pending || savedRunMissing}
      size="sm"
      type="submit"
      variant="secondary"
    >
      {pending ? "Checking saved run…" : "Open saved run"}
    </Button>
  );

  return (
    <div className="fm-authoring-stack" data-start-analyze-entry="true">
      {/* ── Card 1: Path, Trajectory & Sweep Batch Loader ── */}
      <section
        aria-labelledby={`${id}-path-card-title`}
        className="fm-saved-run-open"
      >
        <div className="fm-authoring-card__head">
          <div className="fm-authoring-card__copy">
            <h2 id={`${id}-path-card-title`}>Load trajectory, run folder, or sweep batch</h2>
            <p>
              Point directly to a standalone <code>.zarr</code>, <code>.zarr.zip</code>, or{" "}
              <code>.h5</code> trajectory, a single FDM/FEM run directory, or a multi-run sweep
              folder.
            </p>
          </div>
          {!hideEmptySessionAction ? (
            <Button
              data-start-open-analyze-empty="true"
              onClick={openEmptyAnalyzeStudio}
              size="sm"
              type="button"
              variant="primary"
            >
              <ChartSpline aria-hidden="true" size={14} />
              <span>Open Analyze Studio (Empty Session)</span>
            </Button>
          ) : null}
        </div>

        <form
          aria-label="Open folder, sweep batch, or trajectory in Analyze Studio"
          className="grid gap-2.5"
          data-start-open-analyze-path="true"
          onSubmit={(event) => void openPathInAnalyze(event)}
        >
          <label htmlFor={`${id}-analyze-path`}>
            Simulation folder, sweep folder, or .zarr / .h5 path
          </label>
          <div className="fm-analyze-path-row">
            <InputGroup className="fm-authoring-input-group">
              <InputGroupAddon align="inline-start">
                <FolderOpen aria-hidden="true" size={14} />
              </InputGroupAddon>
              <InputGroupInput
                autoComplete="off"
                id={`${id}-analyze-path`}
                onChange={(event) => setAnalyzePath(event.target.value)}
                onKeyDown={onPathKeyDown}
                placeholder="/path/to/run_dir, /path/to/sweep_folder, or /path/to/m_t.zarr"
                ref={pathInputRef}
                spellCheck={false}
                value={analyzePath}
              />
              {detectedBadge ? (
                <InputGroupAddon align="inline-end">
                  <Badge data-detected-format={detectedBadge.label} variant={detectedBadge.variant}>
                    {detectedBadge.label}
                  </Badge>
                  <InputGroupButton
                    aria-label="Clear path"
                    className="fm-start-search-clear"
                    onClick={() => {
                      setAnalyzePath("");
                      pathInputRef.current?.focus();
                    }}
                  >
                    <X aria-hidden="true" size={13} />
                  </InputGroupButton>
                </InputGroupAddon>
              ) : null}
            </InputGroup>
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
            {pathEmpty ? (
              <DisabledReason reason="Enter or browse to a simulation folder, sweep directory, or .zarr / .h5 trajectory path.">
                {openPathButton}
              </DisabledReason>
            ) : (
              openPathButton
            )}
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

      {/* ── Card 2: Recent Indexed Result Datasets ── */}
      <section
        aria-labelledby={`${id}-recent-results-title`}
        className="fm-saved-run-open"
        data-start-analyze-recent="true"
      >
        <div className="fm-authoring-card__head">
          <div className="fm-authoring-card__copy">
            <h2 id={`${id}-recent-results-title`}>Recent indexed result datasets</h2>
            <p>
              Open an indexed <code>.zarr</code> simulation output directly in read-only playback.
            </p>
          </div>
        </div>
        {canQueryLiveWorkspace ? (
          <LiveWorkspaceRecentResults onOpenItem={openIndexedResult} />
        ) : (
          <RecentResultsDatasetRows
            items={(recentResults ?? []).slice(0, MAX_RECENT_RESULTS)}
            onOpenItem={openIndexedResult}
          />
        )}
      </section>

      {/* ── Card 3: Durable Project & Run ID Lookup ── */}
      {kernel.savedRun ? (
        <form
          aria-label="Open saved run"
          className="fm-saved-run-open"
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
                kernel.layout?.setActiveViewportMainModule(ANALYZE_VIEWPORT_MODULE_ID);
                homeView.close();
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
          <div className="fm-authoring-card__copy">
            <h2>Open saved project run by ID</h2>
            <p>
              Look up a stored run from the project database by its Project ID and Run ID.
            </p>
          </div>
          <div className="fm-analyze-saved-grid">
            <div className="grid gap-1.5">
              <label htmlFor={`${id}-project`}>Project ID</label>
              <Input
                autoComplete="off"
                id={`${id}-project`}
                onChange={(event) => setProjectId(event.target.value)}
                placeholder="proj_..."
                required
                value={projectId}
              />
            </div>
            <div className="grid gap-1.5">
              <label htmlFor={`${id}-run`}>Run ID</label>
              <Input
                autoComplete="off"
                id={`${id}-run`}
                onChange={(event) => setRunId(event.target.value)}
                placeholder="run-0001"
                required
                value={runId}
              />
            </div>
          </div>
          <div>
            {savedRunMissing ? (
              <DisabledReason reason="Enter both a Project ID and a Run ID to open a stored project run.">
                {savedRunButton}
              </DisabledReason>
            ) : (
              savedRunButton
            )}
          </div>
          {error ? <p role="alert">{error}</p> : null}
        </form>
      ) : null}
    </div>
  );
}
