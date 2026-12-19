import { AlertTriangle, Hammer, HelpCircle, PackageCheck, Zap } from "lucide-react";
import type { BuildReadinessInfo } from "../model/buildReadiness";

export interface BuildReadinessPillProps {
  readonly readiness: BuildReadinessInfo;
  readonly compact?: boolean;
  readonly showEstimate?: boolean;
  readonly testId?: string;
}

export function BuildReadinessPill({
  readiness,
  compact = false,
  showEstimate = false,
  testId,
}: BuildReadinessPillProps) {
  const Icon =
    readiness.status === "warm_slot"
      ? Zap
      : readiness.status === "cached_package"
        ? PackageCheck
        : readiness.status === "cached_other_profile"
          ? AlertTriangle
          : readiness.status === "needs_build"
            ? Hammer
            : HelpCircle;

  const toneClass =
    readiness.status === "warm_slot"
      ? "tl-build-pill--warm"
      : readiness.status === "cached_package"
        ? "tl-build-pill--cached"
        : readiness.status === "cached_other_profile" || readiness.status === "needs_build"
          ? "tl-build-pill--needs-build"
          : "tl-build-pill--unknown";

  return (
    <span
      className={`tl-pill tl-build-pill ${toneClass}${compact ? " tl-build-pill--compact" : ""}`}
      title={readiness.detailLabel}
      data-testid={testId ?? "build-readiness-pill"}
      data-readiness={readiness.status}
    >
      <Icon size={compact ? 12 : 13} aria-hidden="true" />
      <span>{readiness.shortLabel}</span>
      {showEstimate && readiness.estimatedTimeLabel !== "—" ? (
        <span className="tl-build-pill__eta">· {readiness.estimatedTimeLabel}</span>
      ) : null}
    </span>
  );
}
