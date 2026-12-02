/**
 * Pure TypeScript status dictionary (Spec 32 §7) and Decision 2B scientific
 * provenance metadata shared across AnalyzeStudioHost, SpatialModeViewerPane,
 * and all Analyze plugins.
 */

export type AnalyzeStateKind =
  | "loading"
  | "partial"
  | "stale"
  | "missing"
  | "incompatible"
  | "unsupported"
  | "error";

export type AnalyzeProvenanceBadge =
  | "analytic-model"
  | "approximate-client"
  | "simulated"
  | "derived";

export interface AnalyzeStateMetadata {
  readonly kind: AnalyzeStateKind;
  readonly statusTag: string;
  readonly defaultTitle: string;
  readonly ariaRole: "status" | "alert";
}

export interface AnalyzeProvenanceMetadata {
  readonly kind: AnalyzeProvenanceBadge;
  readonly label: string;
  readonly description: string;
}

export const ANALYZE_STATE_METADATA: Readonly<Record<AnalyzeStateKind, AnalyzeStateMetadata>> = {
  loading: {
    kind: "loading",
    statusTag: "loading",
    defaultTitle: "Loading analysis data",
    ariaRole: "status",
  },
  partial: {
    kind: "partial",
    statusTag: "partial",
    defaultTitle: "Partial result available",
    ariaRole: "status",
  },
  stale: {
    kind: "stale",
    statusTag: "stale",
    defaultTitle: "Analysis view may be stale",
    ariaRole: "status",
  },
  missing: {
    kind: "missing",
    statusTag: "missing",
    defaultTitle: "Result not yet available",
    ariaRole: "status",
  },
  incompatible: {
    kind: "incompatible",
    statusTag: "incompatible",
    defaultTitle: "Incompatible source or dataset",
    ariaRole: "status",
  },
  unsupported: {
    kind: "unsupported",
    statusTag: "unsupported",
    defaultTitle: "Unsupported for current run",
    ariaRole: "status",
  },
  error: {
    kind: "error",
    statusTag: "error",
    defaultTitle: "Analysis module error",
    ariaRole: "alert",
  },
};

export const ANALYZE_PROVENANCE_METADATA: Readonly<
  Record<AnalyzeProvenanceBadge, AnalyzeProvenanceMetadata>
> = {
  "analytic-model": {
    kind: "analytic-model",
    label: "ANALYTIC MODEL",
    description: "Computed analytically from material and geometry parameters (not simulated).",
  },
  "approximate-client": {
    kind: "approximate-client",
    label: "APPROXIMATE (Client)",
    description: "Client-side numerical approximation derived from loaded field vectors.",
  },
  simulated: {
    kind: "simulated",
    label: "SIMULATED",
    description: "Directly computed by the Fullmag micromagnetic solver.",
  },
  derived: {
    kind: "derived",
    label: "DERIVED",
    description: "Computed via the trajectory postprocessing pipeline.",
  },
};

export interface FormattedAnalyzeStateNotice {
  readonly state: AnalyzeStateKind;
  readonly title: string;
  readonly message: string;
  readonly statusTag: string;
  readonly ariaRole: "status" | "alert";
  readonly provenanceLabel: string | null;
}

export function formatAnalyzeStateNotice(input: {
  readonly state: AnalyzeStateKind;
  readonly title?: string;
  readonly message: string;
  readonly provenance?: AnalyzeProvenanceBadge | null;
}): FormattedAnalyzeStateNotice {
  const meta = ANALYZE_STATE_METADATA[input.state];
  return {
    state: input.state,
    title: input.title ?? meta.defaultTitle,
    message: input.message,
    statusTag: meta.statusTag,
    ariaRole: meta.ariaRole,
    provenanceLabel: input.provenance
      ? ANALYZE_PROVENANCE_METADATA[input.provenance].label
      : null,
  };
}
