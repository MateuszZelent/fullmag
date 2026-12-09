"use client";

import {
  Activity,
  Bookmark,
  FileCode2,
  FolderOpen,
  RefreshCw,
  Trash2,
  Waves,
} from "lucide-react";
import { useCallback, useContext, useEffect, useRef, useState, useSyncExternalStore, type JSX } from "react";

import {
  useAnalysisContextSelector,
  useDerivedDatasetRegistry,
  type AnalyzeModulePanelProps,
  type DerivedDataset,
  type DerivedDatasetRegistry,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { AnalyzeCalculationRunsShelf } from "@/kernel/analysis";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { EmptyState } from "@/shared/ui/EmptyState";
import { Input } from "@/shared/ui/Input";
import { Separator } from "@/shared/ui/Separator";
import { cn } from "@/shared/utils/className";

import { formatTrajectoryFormatChip, POSTPROCESS_MODULE_ID } from "../postprocessMetadata";
import {
  basenameOfPath,
  formatByteSize,
  usePostprocessWorkspaceController,
  usePostprocessWorkspaceSelector,
  type PostprocessWorkspaceController,
} from "../postprocessWorkspaceStore";

export interface PostprocessLeftPanelProps extends AnalyzeModulePanelProps {
  readonly controller?: PostprocessWorkspaceController;
}

function useDerivedDatasetsForPostprocess(
  registry: DerivedDatasetRegistry,
): readonly DerivedDataset[] {
  const snapshotRef = useRef<{
    registry: DerivedDatasetRegistry;
    items: readonly DerivedDataset[];
  }>({ registry, items: registry.listAll() });

  const subscribe = useCallback(
    (cb: () => void) =>
      registry.subscribe(() => {
        snapshotRef.current = { registry, items: registry.listAll() };
        cb();
      }),
    [registry],
  );
  const getSnapshot = useCallback(() => {
    if (snapshotRef.current.registry !== registry) {
      snapshotRef.current = { registry, items: registry.listAll() };
    }
    return snapshotRef.current.items;
  }, [registry]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/**
 * Mauve Left Drawer panel for `analysis.postprocess`:
 * - Direct trajectory path opener + discovered `.zarr` / `.h5` list & folder-batch members
 * - Published `DerivedDataset` list with 1-click chaining into `Dispersion` / `FMR`
 * - Persisted `Saved Recipes` (`AnalysisPersistenceAdapter`) with Apply / Delete.
 */
export function PostprocessLeftPanel({
  controller: explicitController,
}: PostprocessLeftPanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const controller = usePostprocessWorkspaceController(explicitController);
  const derivedRegistry = useDerivedDatasetRegistry();
  const derivedOwnerKey = controller.getDerivedDatasetOwnerKey();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const availableTrajectories = usePostprocessWorkspaceSelector(
    (s) => s.availableTrajectories,
    controller,
  );
  const listLoading = usePostprocessWorkspaceSelector((s) => s.listLoading, controller);
  const listError = usePostprocessWorkspaceSelector((s) => s.listError, controller);
  const deviceInfo = usePostprocessWorkspaceSelector((s) => s.deviceInfo, controller);
  const selectedPath = usePostprocessWorkspaceSelector(
    (s) => s.selectedTrajectoryPath,
    controller,
  );
  const savedRecipes = usePostprocessWorkspaceSelector((s) => s.savedRecipes, controller);
  const allDerived = useDerivedDatasetsForPostprocess(derivedRegistry);

  useEffect(() => {
    if (!deviceInfo) {
      void controller.refreshDeviceInfo();
    }
  }, [controller, deviceInfo]);

  const [manualPath, setManualPath] = useState("");

  const folderMembers =
    activeSource?.kind === "folder-batch" ? activeSource.memberPaths : [];
  const derivedList = allDerived.filter(
    (d) =>
      (d.ownerKey === undefined ||
        derivedOwnerKey === undefined ||
        d.ownerKey === derivedOwnerKey) &&
      (d.compatibleModules.includes(POSTPROCESS_MODULE_ID) ||
        d.recipe.kind === "single-trajectory" ||
        d.recipe.kind === "folder-batch"),
  );

  const handleOpenManualPath = () => {
    const trimmed = manualPath.trim();
    if (!trimmed) return;
    void controller.inspectTrajectoryPath(trimmed);
  };

  const handleOpenDerivedIn = (
    dataset: DerivedDataset,
    target: "analysis.dispersion" | "analysis.resonance",
  ) => {
    void controller.openInTargetModule(target, {
      derivedDatasetId: dataset.id,
      openAnalyzeDeps: kernel?.layout ? { layout: kernel.layout } : undefined,
    });
  };

  return (
    <div
      className="flex min-w-0 flex-col gap-fm-3 p-fm-3"
      data-slot="postprocess-left-panel"
    >
      <AnalyzeCalculationRunsShelf
        moduleId="analysis.postprocess"
        title="Calculation Runs"
      />

      {/* Active Source & Manual Trajectory Opener */}
      <section className="flex min-w-0 flex-col gap-fm-2">
        <div className="flex items-center justify-between gap-fm-2">
          <span className="text-fm-xs font-semibold text-fm-primary">
            Trajectories (.zarr / .h5)
          </span>
          <Button
            size="sm"
            variant="ghost"
            disabled={listLoading}
            aria-label="Refresh discovered trajectories"
            onClick={() => void controller.refreshTrajectoryList()}
          >
            <RefreshCw
              size={12}
              className={cn(listLoading && "animate-spin")}
              aria-hidden="true"
            />
          </Button>
        </div>

        <div className="flex min-w-0 items-center gap-fm-1">
          <Input
            aria-label="Open trajectory file path"
            className="min-w-0 flex-1 font-fm-mono text-fm-xs"
            placeholder="/path/to/m_t.zarr"
            value={manualPath}
            onChange={(e) => setManualPath(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") handleOpenManualPath();
            }}
          />
          <Button
            size="sm"
            variant="secondary"
            disabled={manualPath.trim().length === 0}
            disabledReason="Enter a .zarr or .h5 file path."
            onClick={handleOpenManualPath}
          >
            Open
          </Button>
        </div>

        {listError ? (
          <div
            role="alert"
            className="rounded-fm-sm border border-fm-danger bg-fm-field px-fm-2 py-1 text-fm-2xs text-fm-danger-text"
          >
            {listError}
          </div>
        ) : null}

        {/* Folder Batch Members (when folder-batch is active) */}
        {folderMembers.length > 0 ? (
          <div className="flex min-w-0 flex-col gap-fm-1">
            <div className="flex items-center gap-fm-1 text-fm-2xs font-medium text-fm-muted">
              <FolderOpen size={11} aria-hidden="true" />
              <span className="truncate">
                Batch Members ({folderMembers.length})
              </span>
            </div>
            <div className="flex max-h-40 flex-col gap-0.5 overflow-y-auto [overscroll-behavior:contain]">
              {folderMembers.map((memberPath) => {
                const isSelected = selectedPath === memberPath;
                return (
                  <button
                    key={memberPath}
                    type="button"
                    aria-pressed={isSelected}
                    className={cn(
                      "flex min-w-0 items-center justify-between gap-fm-2 rounded-fm-sm border px-fm-2 py-1 text-left text-fm-xs transition-colors",
                      isSelected
                        ? "border-fm-analyze-accent bg-fm-raised text-fm-primary"
                        : "border-transparent bg-transparent text-fm-secondary hover:bg-fm-hover hover:text-fm-primary",
                    )}
                    onClick={() => void controller.inspectTrajectoryPath(memberPath)}
                  >
                    <span className="truncate font-fm-mono">
                      {basenameOfPath(memberPath)}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>
        ) : null}

        {/* Discovered Trajectories */}
        {availableTrajectories.length > 0 ? (
          <div className="flex flex-col gap-0.5">
            {availableTrajectories.map((item) => {
              const isSelected = selectedPath === item.path;
              return (
                <button
                  key={item.path}
                  type="button"
                  aria-pressed={isSelected}
                  className={cn(
                    "flex min-w-0 items-center justify-between gap-fm-2 rounded-fm-sm border px-fm-2 py-1 text-left text-fm-xs transition-colors",
                    isSelected
                      ? "border-fm-analyze-accent bg-fm-raised text-fm-primary"
                      : "border-transparent bg-transparent text-fm-secondary hover:bg-fm-hover hover:text-fm-primary",
                  )}
                  onClick={() => void controller.inspectTrajectoryPath(item.path)}
                >
                  <div className="flex min-w-0 flex-col">
                    <span className="truncate font-fm-mono text-fm-xs">
                      {item.name}
                    </span>
                    <span className="truncate text-fm-2xs tabular-nums text-fm-muted">
                      {formatTrajectoryFormatChip(item.format)} ·{" "}
                      {formatByteSize(item.size_bytes)}
                    </span>
                  </div>
                </button>
              );
            })}
          </div>
        ) : folderMembers.length === 0 ? (
          <EmptyState
            size="compact"
            icon={<FileCode2 size={16} aria-hidden="true" />}
            heading="No trajectories listed"
            description="Open a .zarr or .h5 path above or scan a sweep folder."
          />
        ) : null}
      </section>

      <Separator />

      {/* Derived Results Registry */}
      <section className="flex min-w-0 flex-col gap-fm-2">
        <div className="flex items-center justify-between gap-fm-2">
          <span className="text-fm-xs font-semibold text-fm-primary">
            Derived Results
          </span>
          <Badge variant="secondary">{derivedList.length}</Badge>
        </div>

        {derivedList.length > 0 ? (
          <div className="flex flex-col gap-fm-1">
            {derivedList.map((dataset) => {
              const isSelected = activeDerivedId === dataset.id;
              const supportsDispersion = dataset.compatibleModules.includes(
                "analysis.dispersion",
              );
              const supportsFmr = dataset.compatibleModules.includes("analysis.resonance");
              return (
                <div
                  key={dataset.id}
                  className={cn(
                    "flex min-w-0 flex-col gap-fm-1 rounded-fm-field border p-fm-2",
                    isSelected
                      ? "border-fm-analyze-accent bg-fm-raised"
                      : "border-fm-subtle bg-[var(--fm-section-bg)]",
                  )}
                >
                  <div className="flex min-w-0 items-center justify-between gap-fm-1">
                    <span className="truncate text-fm-xs font-medium text-fm-primary">
                      {dataset.label}
                    </span>
                    <Badge variant="secondary">{dataset.datasetKind}</Badge>
                  </div>
                  <div className="flex flex-wrap items-center gap-fm-1">
                    {supportsDispersion ? (
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => handleOpenDerivedIn(dataset, "analysis.dispersion")}
                      >
                        <Waves size={11} aria-hidden="true" />
                        <span>Dispersion</span>
                      </Button>
                    ) : null}
                    {supportsFmr ? (
                      <Button
                        size="sm"
                        variant="ghost"
                        onClick={() => handleOpenDerivedIn(dataset, "analysis.resonance")}
                      >
                        <Activity size={11} aria-hidden="true" />
                        <span>FMR</span>
                      </Button>
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        ) : (
          <p className="text-fm-2xs text-fm-muted">
            Run a single pipeline or folder batch to publish derived datasets here.
          </p>
        )}
      </section>

      <Separator />

      {/* Saved Recipes */}
      <section className="flex min-w-0 flex-col gap-fm-2">
        <div className="flex items-center justify-between gap-fm-2">
          <span className="flex items-center gap-fm-1 text-fm-xs font-semibold text-fm-primary">
            <Bookmark size={12} aria-hidden="true" />
            <span>Saved Recipes</span>
          </span>
          <Badge variant="secondary">{savedRecipes.length}</Badge>
        </div>

        {savedRecipes.length > 0 ? (
          <div className="flex flex-col gap-fm-1">
            {savedRecipes.map((recipe) => (
              <div
                key={recipe.recordId}
                className="flex min-w-0 items-center justify-between gap-fm-1 rounded-fm-sm border border-fm-subtle bg-[var(--fm-section-bg)] px-fm-2 py-1"
              >
                <button
                  type="button"
                  className="min-w-0 flex-1 truncate text-left text-fm-xs text-fm-secondary hover:text-fm-primary"
                  onClick={() => controller.applySavedRecipe(recipe)}
                >
                  {recipe.label}
                </button>
                <Button
                  size="icon"
                  variant="ghost"
                  aria-label={`Delete recipe ${recipe.label}`}
                  onClick={() => void controller.deleteSavedRecipe(recipe.recordId)}
                >
                  <Trash2 size={12} aria-hidden="true" />
                </Button>
              </div>
            ))}
          </div>
        ) : (
          <p className="text-fm-2xs text-fm-muted">
            Saved recipes persist to scene documents or folder sidecars (.fullmag-analysis.json).
          </p>
        )}
      </section>
    </div>
  );
}
