import type { ReactNode } from "react";

import type { AnalysisRunCatalogItem } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Badge } from "@/shared/ui/Badge";
import {
  deriveModalPublicationUiState,
  formatRecoveredRunTooltip,
  isModalCatalogRun,
  type ModalPublicationUiState,
  type ModalWindowCompletenessInfo,
} from "./FrequencyDomainPublishedState";

export interface ModalPublicationStatusBannerProps {
  readonly moduleTitle: string;
  readonly catalogRun: AnalysisRunCatalogItem | null;
  readonly modeCount: number;
  readonly windowCompleteness: ModalWindowCompletenessInfo | null;
  readonly spectrumConfirmed?: boolean;
  readonly extraBadges?: ReactNode;
  readonly hasAnalyticOverlayFallback?: boolean;
  readonly showWhenIdle?: boolean;
}

/**
 * Shared 5-state modal publication honesty strip & incomplete-window warning banner
 * rendered consistently across Eigensolve and Dispersion headers.
 */
export function ModalPublicationStatusBanner({
  moduleTitle,
  catalogRun,
  modeCount,
  windowCompleteness,
  spectrumConfirmed,
  extraBadges,
  hasAnalyticOverlayFallback = false,
  showWhenIdle = false,
}: ModalPublicationStatusBannerProps) {
  const modalCatalogRun = isModalCatalogRun(catalogRun) ? catalogRun : null;
  const uiState: ModalPublicationUiState = deriveModalPublicationUiState(
    modalCatalogRun,
    modeCount,
    spectrumConfirmed !== undefined ? { spectrumConfirmed } : undefined,
  );
  const hasDiagnosticsWarning = Boolean(windowCompleteness?.warningLabel);
  const hasCatalogContext = Boolean(modalCatalogRun || windowCompleteness);

  if (
    !showWhenIdle &&
    !hasCatalogContext &&
    !hasDiagnosticsWarning &&
    !extraBadges
  ) {
    return null;
  }

  if (uiState === "publication_failed") {
    return (
      <section
        aria-label={`${moduleTitle} publication status`}
        className="fm-analyze-notice fm-analyze-notice--error fm-analyze-notice--compact"
        data-modal-publication-state={uiState}
        role="status"
      >
        <div className="fm-analyze-notice__header">
          <h4 className="fm-analyze-notice__title">
            Publication failed — computed modes not published
          </h4>
          <Badge variant="danger">Failed</Badge>
          {hasAnalyticOverlayFallback ? (
            <Badge variant="warning">
              ANALYTIC MODEL (no published simulation modes)
            </Badge>
          ) : null}
          {extraBadges}
        </div>
        <p className="fm-analyze-notice__message">
          {catalogRun?.failure_reason ??
            "Solver terminated before verified modal outputs could be published."}
        </p>
      </section>
    );
  }

  if (uiState === "solving") {
    return (
      <section
        aria-label={`${moduleTitle} publication status`}
        className="fm-analyze-notice fm-analyze-notice--loading fm-analyze-notice--compact"
        data-modal-publication-state={uiState}
        role="status"
      >
        <div className="fm-analyze-notice__header">
          <h4 className="fm-analyze-notice__title">{moduleTitle}</h4>
          <Badge variant="accent">Solving…</Badge>
          {windowCompleteness?.warningLabel ? (
            <Badge variant="warning">{windowCompleteness.warningLabel}</Badge>
          ) : null}
          {extraBadges}
        </div>
      </section>
    );
  }

  const recoveredTooltip =
    uiState === "recovered" ? formatRecoveredRunTooltip(catalogRun) : undefined;
  const incompleteTooltip = windowCompleteness?.truncatedByRequestedCount
    ? "Solver stopped at requested_mode_count before exhausting the target frequency window."
    : "Target frequency window completeness check reported partial modal coverage.";

  if (uiState === "published_empty" && hasCatalogContext && spectrumConfirmed !== false) {
    return (
      <section
        aria-label={`${moduleTitle} publication status`}
        className="fm-analyze-notice fm-analyze-notice--partial fm-analyze-notice--compact"
        data-modal-publication-state={uiState}
        role="status"
      >
        <div className="fm-analyze-notice__header">
          <h4 className="fm-analyze-notice__title">{moduleTitle}</h4>
          <Badge variant="secondary">0 modes found in window</Badge>
          {windowCompleteness?.warningLabel ? (
            <Badge variant="warning" title={incompleteTooltip}>
              {windowCompleteness.warningLabel}
            </Badge>
          ) : null}
          {extraBadges}
        </div>
      </section>
    );
  }

  const showRecovered = uiState === "recovered";
  const showPublishedBadge =
    uiState === "published" && Boolean(catalogRun) && !showRecovered;

  if (!showRecovered && !showPublishedBadge && !hasDiagnosticsWarning && !extraBadges) {
    return null;
  }

  return (
    <div
      aria-label={`${moduleTitle} publication status`}
      data-modal-publication-state={uiState}
      style={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        gap: "var(--fm-space-2)",
        minInlineSize: 0,
        padding: "var(--fm-space-2) var(--fm-space-3)",
        border: "1px solid var(--fm-border-default)",
        borderRadius: "var(--fm-radius-md)",
        background: "var(--fm-bg-surface)",
      }}
    >
      {showRecovered ? (
        <Badge
          variant="accent"
          title={recoveredTooltip}
          aria-label={recoveredTooltip}
        >
          Recovered
        </Badge>
      ) : null}
      {showPublishedBadge ? <Badge variant="success">Published</Badge> : null}
      {windowCompleteness?.warningLabel ? (
        <Badge
          variant="warning"
          title={incompleteTooltip}
          aria-label={windowCompleteness.warningLabel}
        >
          {windowCompleteness.warningLabel}
        </Badge>
      ) : null}
      {extraBadges}
    </div>
  );
}
