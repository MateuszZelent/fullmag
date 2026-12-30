"use client";

import {
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  Copy,
  Download,
  Eye,
  EyeOff,
  Link2,
  Pin,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useMemo, useState, type JSX } from "react";

import { matchCompatibleAnalyticalModels } from "@/kernel/analysis/workspace/analyzeAvailabilityMatcher";
import type {
  AnalyticalLineStyle,
  AnalyticalModelApplicabilityStatus,
  AnalyticalModelInstance,
  AnalyticalModelValidationStatus,
  AnalyticalQuantityKind,
  AnalyticalReferenceBinding,
  AnalyticalReferencePresentation,
} from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";
import {
  applyParameterImportDiff,
  computeParameterImportDiff,
  formatApplicabilityStatusLabel,
  formatValidationStatusLabel,
  toAnalyticalModelCatalogSummary,
  type AnalyticalModelManifestDto,
  type AnalyticalParameterImportPreview,
  type AnalyticalParameterImportSource,
  type EvaluateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";
import { cn } from "@/shared/utils/className";

export interface AnalyticalModelsReferenceSectionProps {
  /** Accepted physical quantities declared by the host module (manifest-driven matching). */
  readonly acceptedReferenceQuantities: readonly AnalyticalQuantityKind[];
  /** Built-in scientific model manifests from `useAnalyticalModelLibraryResource`. */
  readonly catalogManifests: readonly AnalyticalModelManifestDto[];
  /** Project-local `AnalyticalModelInstance` nodes available for Link / Copy. */
  readonly projectModels: readonly AnalyticalModelInstance[];
  /** Current analytical references attached to the host analysis instance. */
  readonly references: readonly AnalyticalReferenceBinding[];
  /** Optional evaluated result map by `modelInstanceId` enabling `Pin current result`. */
  readonly evaluatedResultsByModelId?: Readonly<Record<string, EvaluateResultDto | undefined>>;
  /** Optional Ferromagnet / Region parameter sources for explicit import diff preview. */
  readonly importSources?: readonly AnalyticalParameterImportSource[];
  readonly activeImportManifest?: AnalyticalModelManifestDto | null;
  readonly activeImportCurrentParamsSi?: Readonly<Record<string, number>> | null;
  readonly onLinkModel?: (
    modelInstance: AnalyticalModelInstance,
    quantityKind: AnalyticalQuantityKind,
  ) => void;
  readonly onCopyModel?: (
    modelInstance: AnalyticalModelInstance,
    quantityKind: AnalyticalQuantityKind,
  ) => void;
  readonly onPinResult?: (
    modelInstance: AnalyticalModelInstance,
    quantityKind: AnalyticalQuantityKind,
    result: EvaluateResultDto,
  ) => void;
  readonly onCreateFromCatalog?: (
    manifest: AnalyticalModelManifestDto,
    quantityKind: AnalyticalQuantityKind,
  ) => void;
  /** Opens the unified wide 7-tab Analytical Model Library modal scoped to this host. */
  readonly onBrowseLibrary?: () => void;
  /** Display-only update (`visible`, `lineStyle`, `colorToken`). NEVER marks host analysis Stale. */
  readonly onPresentationChange?: (
    referenceId: string,
    patch: Partial<AnalyticalReferencePresentation>,
  ) => void;
  readonly onRemoveReference?: (referenceId: string) => void;
  readonly onApplyImportedParameters?: (
    nextParamsSi: Record<string, number>,
    preview: AnalyticalParameterImportPreview,
  ) => void;
  readonly className?: string;
}

function applicabilityBadgeVariant(
  status: AnalyticalModelApplicabilityStatus,
): "success" | "warning" | "danger" | "secondary" {
  switch (status) {
    case "compatible":
      return "success";
    case "approximation":
    case "outside_validity_range":
      return "warning";
    case "incompatible":
      return "danger";
    case "unknown":
    default:
      return "secondary";
  }
}

function validationBadgeVariant(
  status: AnalyticalModelValidationStatus,
): "success" | "accent" | "secondary" {
  switch (status) {
    case "verified_publication_reproduction":
      return "success";
    case "analytical_limit_tested":
      return "accent";
    case "unverified":
    default:
      return "secondary";
  }
}

/**
 * Shared manifest-driven `Analytical Models` Inspector section (Spec 36 §6, ADR 0096).
 *
 * - Pairs backend model manifests with host module `acceptedReferenceQuantities` via
 *   `matchCompatibleAnalyticalModels` (ZERO publication-name branches!).
 * - Supports `Link existing model`, `Create independent copy`, and `Pin current result`.
 * - Keeps `Validation Status` strictly separated from `Applicability Status`.
 * - Display toggles (`visible`, `lineStyle`) NEVER mark the host analysis `Stale`.
 * - Supports `Import parameters from Ferromagnet/Region` with explicit diff preview.
 */
export function AnalyticalModelsReferenceSection({
  acceptedReferenceQuantities,
  catalogManifests,
  projectModels,
  references,
  evaluatedResultsByModelId,
  importSources,
  activeImportManifest,
  activeImportCurrentParamsSi,
  onLinkModel,
  onCopyModel,
  onPinResult,
  onCreateFromCatalog,
  onBrowseLibrary,
  onPresentationChange,
  onRemoveReference,
  onApplyImportedParameters,
  className,
}: AnalyticalModelsReferenceSectionProps): JSX.Element {
  const [selectedProjectModelId, setSelectedProjectModelId] = useState<string>("");
  const [selectedImportSourceId, setSelectedImportSourceId] = useState<string>("");

  const manifestById = useMemo(
    () => new Map(catalogManifests.map((m) => [m.model_id, m])),
    [catalogManifests],
  );

  const compatibleCatalogMatches = useMemo(() => {
    const summaries = catalogManifests.map((manifest) => ({
      ...toAnalyticalModelCatalogSummary(manifest),
      manifest,
    }));
    return matchCompatibleAnalyticalModels(acceptedReferenceQuantities, summaries);
  }, [acceptedReferenceQuantities, catalogManifests]);

  const compatibleProjectModels = useMemo(() => {
    const compatibleMap = new Map(
      compatibleCatalogMatches.map((m) => [m.model.modelId, m.matchedQuantities]),
    );
    return projectModels
      .map((model) => {
        const matchedQuantities = compatibleMap.get(model.modelId) ?? [];
        return { model, matchedQuantities };
      })
      .filter((item) => item.matchedQuantities.length > 0);
  }, [compatibleCatalogMatches, projectModels]);

  const activeProjectCandidate =
    compatibleProjectModels.find(
      (item) => item.model.modelInstanceId === selectedProjectModelId,
    ) ?? compatibleProjectModels[0] ?? null;

  const activeCandidateEvalResult = activeProjectCandidate
    ? evaluatedResultsByModelId?.[activeProjectCandidate.model.modelInstanceId]
    : undefined;

  const activeImportSource = useMemo(
    () =>
      (importSources ?? []).find((s) => s.sourceId === selectedImportSourceId) ??
      null,
    [importSources, selectedImportSourceId],
  );

  const importPreview = useMemo(() => {
    if (!activeImportSource || !activeImportManifest || !activeImportCurrentParamsSi) {
      return null;
    }
    return computeParameterImportDiff(
      activeImportManifest,
      activeImportCurrentParamsSi,
      activeImportSource,
    );
  }, [activeImportCurrentParamsSi, activeImportManifest, activeImportSource]);

  return (
    <section
      aria-label="Analytical Models"
      className={cn(
        "flex min-w-0 flex-col gap-fm-2 overflow-hidden rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-2",
        className,
      )}
      data-slot="analytical-models-reference-section"
    >
      <div className="flex flex-wrap items-center justify-between gap-fm-1">
        <div className="flex items-center gap-fm-1.5 text-fm-primary">
          <BookOpen size={14} aria-hidden="true" />
          <span className="text-xs font-medium">Analytical Models</span>
        </div>
        <div className="flex items-center gap-fm-1">
          <Badge variant="secondary">
            {compatibleCatalogMatches.length} compatible
          </Badge>
          {onBrowseLibrary ? (
            <Button
              onClick={onBrowseLibrary}
              size="sm"
              type="button"
              variant="ghost"
            >
              Browse Library…
            </Button>
          ) : null}
        </div>
      </div>

      {/* Attach from existing project analytical models (Link / Copy / Pin) */}
      {compatibleProjectModels.length > 0 ? (
        <div className="flex flex-col gap-fm-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-1.5">
          <span className="text-[11px] font-medium text-fm-primary">
            Project model reference
          </span>
          <Select
            onValueChange={setSelectedProjectModelId}
            value={activeProjectCandidate?.model.modelInstanceId ?? ""}
          >
            <SelectTrigger aria-label="Select project analytical model" density="compact">
              <SelectValue placeholder="Choose compatible project model" />
            </SelectTrigger>
            <SelectContent>
              {compatibleProjectModels.map(({ model, matchedQuantities }) => (
                <SelectItem key={model.modelInstanceId} value={model.modelInstanceId}>
                  {model.label} ({matchedQuantities.join(", ")})
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          {activeProjectCandidate ? (
            <div className="flex flex-wrap gap-fm-1">
              <Button
                disabled={!onLinkModel}
                onClick={() =>
                  onLinkModel?.(
                    activeProjectCandidate.model,
                    activeProjectCandidate.matchedQuantities[0]!,
                  )
                }
                size="sm"
                variant="secondary"
              >
                <Link2 size={12} data-icon="inline-start" aria-hidden="true" />
                Link existing model
              </Button>
              <Button
                disabled={!onCopyModel}
                onClick={() =>
                  onCopyModel?.(
                    activeProjectCandidate.model,
                    activeProjectCandidate.matchedQuantities[0]!,
                  )
                }
                size="sm"
                variant="secondary"
              >
                <Copy size={12} data-icon="inline-start" aria-hidden="true" />
                Create independent copy
              </Button>
              <Button
                disabled={!onPinResult || !activeCandidateEvalResult}
                disabledReason={
                  !activeCandidateEvalResult
                    ? "Evaluate this analytical model first before pinning its result."
                    : undefined
                }
                onClick={() => {
                  if (activeCandidateEvalResult) {
                    onPinResult?.(
                      activeProjectCandidate.model,
                      activeProjectCandidate.matchedQuantities[0]!,
                      activeCandidateEvalResult,
                    );
                  }
                }}
                size="sm"
                variant="secondary"
              >
                <Pin size={12} data-icon="inline-start" aria-hidden="true" />
                Pin current result
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Compatible catalog models matched purely by acceptedReferenceQuantities */}
      {compatibleCatalogMatches.length > 0 && onCreateFromCatalog ? (
        <div className="flex flex-col gap-1">
          <span className="text-[11px] text-fm-secondary">
            Compatible library models
          </span>
          <div className="flex flex-col gap-1">
            {compatibleCatalogMatches.map(({ model, matchedQuantities }) => (
              <div
                className="flex items-center justify-between gap-2 rounded-fm-input border border-fm-border-subtle bg-fm-field px-fm-2 py-fm-1"
                key={model.modelId}
              >
                <div className="flex min-w-0 flex-col">
                  <span className="truncate text-xs font-medium text-fm-primary">
                    {model.title}
                  </span>
                  <span className="font-fm-mono text-[10px] text-fm-muted">
                    {matchedQuantities.join(" · ")}
                  </span>
                </div>
                <Button
                  className="shrink-0"
                  onClick={() =>
                    onCreateFromCatalog(model.manifest, matchedQuantities[0]!)
                  }
                  size="sm"
                  variant="ghost"
                >
                  Add
                </Button>
              </div>
            ))}
          </div>
        </div>
      ) : compatibleCatalogMatches.length === 0 ? (
        <p className="text-[11px] text-fm-muted">
          No library models match this module&apos;s accepted quantities (
          {acceptedReferenceQuantities.join(", ") || "none"}).
        </p>
      ) : null}

      {/* Attached analytical references with separate Validation vs Applicability status */}
      {references.length > 0 ? (
        <div className="flex flex-col gap-fm-1.5">
          <span className="text-[11px] text-fm-secondary">
            Attached references ({references.length})
          </span>
          {references.map((ref) => {
            const linkedModel = ref.targetModelInstanceId
              ? projectModels.find(
                  (m) => m.modelInstanceId === ref.targetModelInstanceId,
                )
              : null;
            const modelId =
              ref.pinnedSnapshot?.provenance.modelId ??
              ref.copiedConfig?.modelId ??
              linkedModel?.modelId;
            const manifest = modelId ? manifestById.get(modelId) : undefined;
            const validationStatus: AnalyticalModelValidationStatus =
              ref.pinnedSnapshot?.provenance.implementationValidationStatus ??
              linkedModel?.provenance?.implementationValidationStatus ??
              manifest?.implementation_validation_status ??
              "unverified";

            return (
              <div
                className="flex min-w-0 flex-col gap-fm-1.5 overflow-hidden rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-1.5"
                data-reference-id={ref.referenceId}
                key={ref.referenceId}
              >
                <div className="flex min-w-0 items-start justify-between gap-2">
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <span className="truncate text-xs font-medium text-fm-primary">
                      {ref.label}
                    </span>
                    <div className="flex flex-wrap items-center gap-1">
                      <Badge variant="secondary">
                        {ref.bindingMode === "link"
                          ? "Linked"
                          : ref.bindingMode === "copy"
                            ? "Independent copy"
                            : "Pinned"}
                      </Badge>
                      <Badge variant="secondary">{ref.quantityKind}</Badge>
                      {ref.status === "stale" ? (
                        <Badge variant="warning">Stale</Badge>
                      ) : ref.status === "error" ? (
                        <Badge variant="danger">Error</Badge>
                      ) : (
                        <Badge variant="success">Ready</Badge>
                      )}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    {onPresentationChange ? (
                      <Button
                        aria-label={
                          ref.presentation.visible
                            ? `Hide ${ref.label}`
                            : `Show ${ref.label}`
                        }
                        onClick={() =>
                          onPresentationChange(ref.referenceId, {
                            visible: !ref.presentation.visible,
                          })
                        }
                        size="icon"
                        variant="ghost"
                      >
                        {ref.presentation.visible ? (
                          <Eye size={13} aria-hidden="true" />
                        ) : (
                          <EyeOff size={13} aria-hidden="true" />
                        )}
                      </Button>
                    ) : null}
                    {onRemoveReference ? (
                      <Button
                        aria-label={`Remove ${ref.label}`}
                        onClick={() => onRemoveReference(ref.referenceId)}
                        size="icon"
                        variant="ghost"
                      >
                        <Trash2 size={13} aria-hidden="true" />
                      </Button>
                    ) : null}
                  </div>
                </div>

                {/* Separate Validation Status vs Applicability Status (Spec 36 §6) */}
                <div className="flex min-w-0 flex-col gap-1.5 border-t border-fm-border-subtle pt-1.5 text-[11px]">
                  <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <span className="flex shrink-0 items-center gap-1 text-fm-secondary">
                      <ShieldCheck size={12} className="shrink-0" aria-hidden="true" />
                      Validation Status
                    </span>
                    <Badge
                      className="max-w-full min-w-0"
                      variant={validationBadgeVariant(validationStatus)}
                    >
                      <span className="min-w-0 whitespace-normal break-words text-left leading-tight">
                        {formatValidationStatusLabel(validationStatus)}
                      </span>
                    </Badge>
                  </div>
                  <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <span className="flex shrink-0 items-center gap-1 text-fm-secondary">
                      {ref.applicabilityStatus === "compatible" ? (
                        <CheckCircle2 size={12} className="shrink-0 text-fm-success" aria-hidden="true" />
                      ) : (
                        <AlertTriangle size={12} className="shrink-0 text-fm-warning" aria-hidden="true" />
                      )}
                      Applicability Status
                    </span>
                    <Badge
                      className="max-w-full min-w-0"
                      variant={applicabilityBadgeVariant(ref.applicabilityStatus)}
                    >
                      <span className="min-w-0 whitespace-normal break-words text-left leading-tight">
                        {formatApplicabilityStatusLabel(ref.applicabilityStatus)}
                      </span>
                    </Badge>
                  </div>
                  {ref.applicabilityReasons.length > 0 ? (
                    <ul className="list-disc pl-4 text-[10px] text-fm-muted">
                      {ref.applicabilityReasons.map((reason, idx) => (
                        <li key={idx}>{reason}</li>
                      ))}
                    </ul>
                  ) : null}
                  {ref.staleReason ? (
                    <span className="break-words text-[10px] text-fm-warning">
                      {ref.staleReason}
                    </span>
                  ) : null}
                </div>

                {/* Presentation-only controls (Live — never marks host Stale) */}
                {onPresentationChange ? (
                  <div className="flex min-w-0 flex-col gap-1 border-t border-fm-border-subtle pt-1.5">
                    <span className="text-[10px] text-fm-muted">Display line (live)</span>
                    <SegmentedControl<AnalyticalLineStyle>
                      aria-label={`Line style for ${ref.label}`}
                      className="w-full"
                      columns={3}
                      onValueChange={(lineStyle) =>
                        onPresentationChange(ref.referenceId, { lineStyle })
                      }
                      options={[
                        { value: "solid", label: "Solid" },
                        { value: "dashed", label: "Dash" },
                        { value: "dotted", label: "Dot" },
                      ]}
                      value={ref.presentation.lineStyle ?? "dashed"}
                    />
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : null}

      {/* Explicit `Import parameters from Ferromagnet/Region` diff preview (Spec 36 §6) */}
      {importSources &&
      importSources.length > 0 &&
      activeImportManifest &&
      activeImportCurrentParamsSi &&
      onApplyImportedParameters ? (
        <div className="flex flex-col gap-fm-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-1.5">
          <div className="flex items-center gap-1.5 text-[11px] font-medium text-fm-primary">
            <Download size={12} aria-hidden="true" />
            <span>Import parameters from Ferromagnet/Region</span>
          </div>
          <Select
            onValueChange={setSelectedImportSourceId}
            value={selectedImportSourceId}
          >
            <SelectTrigger aria-label="Import source Ferromagnet or Region" density="compact">
              <SelectValue placeholder="Choose Ferromagnet or Region to preview diff" />
            </SelectTrigger>
            <SelectContent>
              {importSources.map((src) => (
                <SelectItem key={src.sourceId} value={src.sourceId}>
                  {src.sourceKind === "ferromagnet" ? "Ferromagnet" : "Region"}:{" "}
                  {src.sourceLabel}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          {importPreview ? (
            <div className="flex flex-col gap-fm-1">
              <div className="flex items-center justify-between text-[10px] text-fm-secondary">
                <span>
                  {importPreview.changedCount} changed · {importPreview.missingCount} missing in{" "}
                  {importPreview.sourceLabel}
                </span>
              </div>
              <div className="max-h-40 overflow-y-auto rounded-fm-input border border-fm-border-subtle bg-fm-panel p-1 text-[10px]">
                {importPreview.items.map((item) => (
                  <div
                    className="flex items-center justify-between gap-2 border-b border-fm-border-subtle/50 py-1 last:border-b-0"
                    key={item.parameterId}
                  >
                    <span className="font-medium text-fm-primary">
                      {item.symbol} ({item.siUnit})
                    </span>
                    {item.status === "missing_in_source" ? (
                      <Badge variant="warning">Missing — keep current</Badge>
                    ) : item.status === "unchanged" ? (
                      <span className="font-fm-mono text-fm-muted">
                        {item.currentSi?.toExponential(3)} (unchanged)
                      </span>
                    ) : (
                      <span className="font-fm-mono text-fm-accent">
                        {item.currentSi?.toExponential(3)} →{" "}
                        {item.importedSi?.toExponential(3)}
                      </span>
                    )}
                  </div>
                ))}
              </div>
              <div className="flex items-center justify-end gap-fm-1">
                <Button
                  onClick={() => setSelectedImportSourceId("")}
                  size="sm"
                  variant="ghost"
                >
                  Cancel
                </Button>
                <Button
                  disabled={importPreview.changedCount === 0}
                  disabledReason={
                    importPreview.changedCount === 0
                      ? "No differing parameters available in selected source."
                      : undefined
                  }
                  onClick={() => {
                    const nextParams = applyParameterImportDiff(
                      activeImportCurrentParamsSi,
                      importPreview,
                    );
                    onApplyImportedParameters(nextParams, importPreview);
                    setSelectedImportSourceId("");
                  }}
                  size="sm"
                  variant="primary"
                >
                  Apply {importPreview.changedCount} imported parameter(s)
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Guardrail toggle note: never auto-overlays */}
      <div className="flex items-center justify-between text-[10px] text-fm-muted">
        <span>Explicit reference attachments only (no automatic overlays).</span>
        <Switch aria-label="Auto analytical overlays disabled" checked={false} disabled />
      </div>
    </section>
  );
}
