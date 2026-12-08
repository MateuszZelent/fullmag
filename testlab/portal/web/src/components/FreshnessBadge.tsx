import {
  AlertOctagon,
  CheckCircle2,
  Clock,
  HelpCircle,
  Play,
} from "lucide-react";

import type { ScenarioFreshnessRecord } from "@testlab/contracts";
import {
  formatAgeHours,
  getFreshnessVisualMeta,
  shortSha,
} from "../model/v2Helpers";

export interface FreshnessBadgeProps {
  readonly freshness: ScenarioFreshnessRecord | null | undefined;
  readonly variant?: "pill" | "banner";
  readonly onRerunCurrentHead?: () => void;
  readonly busy?: boolean;
}

export function FreshnessBadge({
  freshness,
  variant = "pill",
  onRerunCurrentHead,
  busy,
}: FreshnessBadgeProps) {
  const meta = getFreshnessVisualMeta(freshness);

  if (variant === "pill") {
    const tooltipParts = [meta.label];
    if (freshness?.reason) tooltipParts.push(freshness.reason);
    if (freshness?.impacting_files?.length) {
      tooltipParts.push(`Zmienione pliki: ${freshness.impacting_files.slice(0, 5).join(", ")}`);
    }

    return (
      <span
        className={`tl-freshness-pill tl-freshness-pill--${meta.tone}`}
        data-freshness-status={meta.status}
        title={tooltipParts.join(" — ")}
      >
        <span className="tl-freshness-dot" aria-hidden="true" />
        <span>{meta.shortLabel}</span>
      </span>
    );
  }

  const impacted = freshness?.impacting_files ?? [];
  const visibleFiles = impacted.slice(0, 6);
  const extraFiles = Math.max(0, impacted.length - visibleFiles.length);

  return (
    <div
      className={`tl-freshness-banner tl-freshness-banner--${meta.tone}`}
      data-testid="scenario-freshness-banner"
      data-freshness-status={meta.status}
      role={meta.urgent ? "alert" : "status"}
    >
      <div className="tl-freshness-banner__main">
        <div className="tl-freshness-banner__title-row">
          {meta.tone === "danger" ? (
            <AlertOctagon size={16} aria-hidden="true" />
          ) : meta.tone === "ok" ? (
            <CheckCircle2 size={16} aria-hidden="true" />
          ) : meta.tone === "warn" ? (
            <Clock size={16} aria-hidden="true" />
          ) : (
            <HelpCircle size={16} aria-hidden="true" />
          )}
          <strong>{meta.label}</strong>
          {freshness?.remote_head_sha ? (
            <span className="tl-pill tl-pill--mono">
              {freshness.ref_name} @ {shortSha(freshness.remote_head_sha)}
            </span>
          ) : null}
          {freshness?.last_verified_sha ? (
            <span className="tl-pill tl-pill--mono">
              ostatni test: {shortSha(freshness.last_verified_sha)}
              {freshness.age_hours !== null ? ` (${formatAgeHours(freshness.age_hours)})` : ""}
            </span>
          ) : null}
          {freshness?.commits_behind !== null &&
          freshness?.commits_behind !== undefined &&
          freshness.commits_behind > 0 ? (
            <span className="tl-pill tl-pill--mono">+{freshness.commits_behind} commitów</span>
          ) : null}
        </div>

        <p className="tl-freshness-banner__reason">
          {freshness?.reason ||
            "Brak zsynchronizowanego stanu zdalnego repozytorium lub czystego wyniku na gałęzi bazowej."}
        </p>

        {visibleFiles.length > 0 ? (
          <div className="tl-freshness-files" aria-label="Zmienione pliki wpływające na ten test">
            <span className="tl-freshness-files__label">Zmienione pliki w zakresie testu:</span>
            <div className="tl-freshness-files__list">
              {visibleFiles.map((filePath) => (
                <code key={filePath} className="tl-freshness-file-chip">
                  {filePath}
                </code>
              ))}
              {extraFiles > 0 ? (
                <span className="tl-pill tl-pill--danger">+{extraFiles} więcej</span>
              ) : null}
            </div>
          </div>
        ) : null}
      </div>

      {onRerunCurrentHead && (meta.status === "needs_rerun" || meta.status === "never_run") ? (
        <button
          type="button"
          className={`fm-button ${meta.urgent ? "fm-button--danger" : "fm-button--primary"}`}
          style={{ flex: "0 0 auto", paddingInline: 12 }}
          disabled={busy}
          onClick={onRerunCurrentHead}
          data-testid="freshness-rerun-now-btn"
        >
          <Play size={13} aria-hidden="true" />
          <span>Powtórz na aktualnym HEAD</span>
        </button>
      ) : null}
    </div>
  );
}
