"use client";

import {
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  Code2,
  Copy,
  ShieldCheck,
} from "lucide-react";
import { useMemo, useState, type JSX } from "react";

import {
  formatApplicabilityStatusLabel,
  formatValidationStatusLabel,
  generateAnalyticalStudyPythonScript,
  groupParametersByGroup,
  resolveVisibleParameters,
  type AnalyticalModelManifestDto,
  type AnalyticalStudyDraft,
  type EvaluateResultDto,
  type ValidateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import { cn } from "@/shared/utils/className";

export type AnalyticalModelCardTabId =
  | "overview"
  | "parameters"
  | "equations"
  | "assumptions"
  | "publications"
  | "validation"
  | "python";

export const ANALYTICAL_MODEL_CARD_TABS: readonly {
  readonly id: AnalyticalModelCardTabId;
  readonly label: string;
}[] = [
  { id: "overview", label: "Overview" },
  { id: "parameters", label: "Parameters" },
  { id: "equations", label: "Equations" },
  { id: "assumptions", label: "Assumptions" },
  { id: "publications", label: "Publications" },
  { id: "validation", label: "Validation" },
  { id: "python", label: "Python" },
];

export interface AnalyticalModelCardProps {
  readonly manifest: AnalyticalModelManifestDto;
  readonly draft: AnalyticalStudyDraft;
  readonly evaluateResult?: EvaluateResultDto | null;
  readonly validateResult?: ValidateResultDto | null;
  readonly onApplyPreset?: (presetId: string) => void;
  readonly activeTab?: AnalyticalModelCardTabId;
  readonly onTabChange?: (tab: AnalyticalModelCardTabId) => void;
  readonly className?: string;
}

/**
 * 7-tab scientific Model Card generated strictly from `AnalyticalModelManifestDto`
 * (`Overview`, `Parameters`, `Equations`, `Assumptions`, `Publications`, `Validation`, `Python`).
 * ZERO publication-name or model-id branches!
 */
export function AnalyticalModelCard({
  manifest,
  draft,
  evaluateResult,
  validateResult,
  onApplyPreset,
  activeTab: controlledTab,
  onTabChange,
  className,
}: AnalyticalModelCardProps): JSX.Element {
  const [internalTab, setInternalTab] = useState<AnalyticalModelCardTabId>("overview");
  const [copiedPython, setCopiedPython] = useState(false);
  const currentTab = controlledTab ?? internalTab;

  const setTab = (next: string): void => {
    const tabId = next as AnalyticalModelCardTabId;
    setInternalTab(tabId);
    onTabChange?.(tabId);
  };

  const visibleParams = useMemo(
    () => resolveVisibleParameters(manifest, draft.enabledEffects),
    [draft.enabledEffects, manifest],
  );
  const groupedParams = useMemo(
    () => groupParametersByGroup(visibleParams),
    [visibleParams],
  );
  const pythonScript = useMemo(
    () => generateAnalyticalStudyPythonScript(manifest, draft),
    [draft, manifest],
  );

  const handleCopyPython = async (): Promise<void> => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(pythonScript);
      }
      setCopiedPython(true);
    } catch {
      setCopiedPython(false);
    }
  };

  const applicabilityStatus =
    validateResult?.applicability.status ??
    evaluateResult?.provenance.applicability_status ??
    "unknown";
  const applicabilityReasons =
    validateResult?.applicability.reasons ??
    evaluateResult?.provenance.applicability_reasons ??
    [];

  return (
    <section
      aria-label={`${manifest.title} model card`}
      className={cn(
        "flex flex-col gap-fm-2 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3",
        className,
      )}
      data-model-id={manifest.model_id}
      data-slot="analytical-model-card"
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex flex-col gap-0.5">
          <div className="flex flex-wrap items-center gap-fm-1.5">
            <BookOpen size={15} className="text-fm-accent" aria-hidden="true" />
            <h3 className="text-sm font-medium text-fm-primary">{manifest.title}</h3>
            <Badge variant="secondary">v{manifest.model_version}</Badge>
            <Badge variant="secondary">{manifest.model_id}</Badge>
          </div>
          <p className="text-xs text-fm-secondary">{manifest.summary}</p>
        </div>
        <div className="flex flex-wrap items-center gap-1">
          <Badge
            variant={
              manifest.implementation_validation_status ===
              "verified_publication_reproduction"
                ? "success"
                : manifest.implementation_validation_status ===
                    "analytical_limit_tested"
                  ? "accent"
                  : "secondary"
            }
          >
            {formatValidationStatusLabel(manifest.implementation_validation_status)}
          </Badge>
        </div>
      </div>

      <Tabs onValueChange={setTab} value={currentTab}>
        <TabsList className="flex flex-wrap" presentation="line">
          {ANALYTICAL_MODEL_CARD_TABS.map((tab) => (
            <TabsTrigger key={tab.id} value={tab.id}>
              {tab.label}
            </TabsTrigger>
          ))}
        </TabsList>

        {/* 1. Overview */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2.5 text-xs" value="overview">
          <p className="whitespace-pre-line text-fm-secondary">
            {manifest.documentation.overview_md}
          </p>

          <div className="flex flex-col gap-1">
            <span className="text-[11px] font-medium text-fm-primary">
              Supported outputs
            </span>
            <div className="flex flex-wrap gap-1">
              {(manifest.outputs ?? []).map((out) => (
                <Badge key={out.kind} variant="secondary">
                  {out.label} ({out.y_unit_si})
                </Badge>
              ))}
            </div>
          </div>

          {(manifest.presets ?? []).length > 0 ? (
            <div className="flex flex-col gap-1.5">
              <span className="text-[11px] font-medium text-fm-primary">
                Publication presets
              </span>
              <div className="grid gap-fm-1.5 sm:grid-cols-2">
                {(manifest.presets ?? []).map((preset) => (
                  <div
                    className={cn(
                      "flex flex-col justify-between gap-1.5 rounded-fm-input border p-fm-2",
                      draft.presetId === preset.preset_id
                        ? "border-fm-accent bg-fm-raised-selection"
                        : "border-fm-border-subtle bg-fm-field",
                    )}
                    key={preset.preset_id}
                  >
                    <div className="flex flex-col gap-0.5">
                      <span className="font-medium text-fm-primary">{preset.label}</span>
                      <span className="text-[11px] text-fm-secondary">
                        {preset.description}
                      </span>
                      <span className="font-fm-mono text-[10px] text-fm-muted">
                        {preset.figure_ref} · {preset.formulation_id}
                      </span>
                    </div>
                    {onApplyPreset ? (
                      <Button
                        onClick={() => onApplyPreset(preset.preset_id)}
                        size="sm"
                        variant="secondary"
                      >
                        Apply preset
                      </Button>
                    ) : null}
                  </div>
                ))}
              </div>
            </div>
          ) : null}
        </TabsContent>

        {/* 2. Parameters */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="parameters">
          {groupedParams.map(({ group, parameters }) => (
            <div className="flex flex-col gap-1" key={group}>
              <span className="text-[11px] font-medium capitalize text-fm-primary">
                {group}
              </span>
              <div className="overflow-x-auto rounded-fm-input border border-fm-border-subtle bg-fm-field">
                <table className="w-full border-collapse text-left text-[11px]">
                  <thead>
                    <tr className="border-b border-fm-border-subtle text-fm-muted">
                      <th className="px-2 py-1 font-medium">Symbol</th>
                      <th className="px-2 py-1 font-medium">Parameter</th>
                      <th className="px-2 py-1 font-medium">Current (SI)</th>
                      <th className="px-2 py-1 font-medium">Range (SI)</th>
                      <th className="px-2 py-1 font-medium">Fit</th>
                    </tr>
                  </thead>
                  <tbody>
                    {parameters.map((param) => {
                      const val = draft.parametersSi[param.id] ?? param.default_value_si;
                      return (
                        <tr
                          className="border-b border-fm-border-subtle/50 last:border-b-0"
                          key={param.id}
                        >
                          <td className="px-2 py-1 font-serif italic text-fm-primary">
                            {param.symbol}
                          </td>
                          <td className="px-2 py-1 text-fm-primary">
                            <div>{param.label}</div>
                            <div className="text-[10px] text-fm-muted">
                              {param.description}
                            </div>
                          </td>
                          <td className="px-2 py-1 font-fm-mono text-fm-primary">
                            {val.toExponential(3)} {param.si_unit}
                          </td>
                          <td className="px-2 py-1 font-fm-mono text-fm-muted">
                            {param.min_si != null ? param.min_si.toExponential(1) : "−∞"} …{" "}
                            {param.max_si != null ? param.max_si.toExponential(1) : "+∞"}
                          </td>
                          <td className="px-2 py-1">
                            <Badge variant={param.fittable ? "accent" : "secondary"}>
                              {param.fittable ? "Fittable" : "Fixed"}
                            </Badge>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </div>
          ))}
        </TabsContent>

        {/* 3. Equations */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="equations">
          {(manifest.documentation?.equations ?? []).map((eq, idx) => (
            <div
              className="flex flex-col gap-1 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2"
              key={`${eq.label}:${idx}`}
            >
              <span className="font-medium text-fm-primary">{eq.label}</span>
              <code className="overflow-x-auto rounded-fm-input bg-fm-panel px-2 py-1.5 font-fm-mono text-[11px] text-fm-primary">
                {eq.latex}
              </code>
              <span className="text-[11px] text-fm-secondary">{eq.description}</span>
            </div>
          ))}
        </TabsContent>

        {/* 4. Assumptions */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="assumptions">
          <p className="whitespace-pre-line text-fm-secondary">
            {manifest.documentation?.assumptions_md}
          </p>
          {(manifest.forbidden_combinations ?? []).length > 0 ? (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] font-medium text-fm-primary">
                Forbidden effect compositions
              </span>
              {(manifest.forbidden_combinations ?? []).map((rule, idx) => (
                <div
                  className="flex items-start gap-1.5 rounded-fm-input border border-fm-warning/40 bg-fm-warning/10 p-fm-1.5 text-[11px] text-fm-warning"
                  key={idx}
                >
                  <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden="true" />
                  <div>
                    <span className="font-medium">
                      {rule.formulation_id ? `[${rule.formulation_id}] ` : ""}
                      {(rule.conflicting_effects ?? []).join(" + ")}:
                    </span>{" "}
                    {rule.reason}
                  </div>
                </div>
              ))}
            </div>
          ) : null}
        </TabsContent>

        {/* 5. Publications */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="publications">
          {(manifest.publications ?? []).map((pub, idx) => (
            <div
              className="flex flex-col gap-0.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2"
              key={`${pub.title}:${idx}`}
            >
              <span className="font-medium text-fm-primary">{pub.title}</span>
              <span className="text-fm-secondary">
                {pub.authors} ({pub.year}) · <em>{pub.journal}</em>
              </span>
              <div className="flex flex-wrap gap-2 font-fm-mono text-[10px] text-fm-muted">
                {pub.doi ? <span>DOI: {pub.doi}</span> : null}
                {pub.equations?.length ? (
                  <span>Equations: {pub.equations.join(", ")}</span>
                ) : null}
              </div>
            </div>
          ))}
        </TabsContent>

        {/* 6. Validation (strictly separates Implementation Validation Status vs Applicability Status) */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="validation">
          <div className="grid gap-fm-2 sm:grid-cols-2">
            <div className="flex flex-col gap-1 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2">
              <span className="flex items-center gap-1 text-[11px] font-medium text-fm-primary">
                <ShieldCheck size={13} aria-hidden="true" />
                Implementation Validation Status
              </span>
              <Badge
                variant={
                  manifest.implementation_validation_status ===
                  "verified_publication_reproduction"
                    ? "success"
                    : "secondary"
                }
              >
                {formatValidationStatusLabel(manifest.implementation_validation_status)}
              </Badge>
              <p className="text-[11px] text-fm-secondary">
                {manifest.documentation.validation_summary_md}
              </p>
            </div>

            <div className="flex flex-col gap-1 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2">
              <span className="flex items-center gap-1 text-[11px] font-medium text-fm-primary">
                <CheckCircle2 size={13} aria-hidden="true" />
                Simulation Applicability Status
              </span>
              <Badge
                variant={
                  applicabilityStatus === "compatible"
                    ? "success"
                    : applicabilityStatus === "incompatible"
                      ? "danger"
                      : applicabilityStatus === "unknown"
                        ? "secondary"
                        : "warning"
                }
              >
                {formatApplicabilityStatusLabel(applicabilityStatus)}
              </Badge>
              {applicabilityReasons.length > 0 ? (
                <ul className="list-disc pl-4 text-[11px] text-fm-secondary">
                  {applicabilityReasons.map((reason, idx) => (
                    <li key={idx}>{reason}</li>
                  ))}
                </ul>
              ) : (
                <span className="text-[11px] text-fm-muted">
                  Supply simulation metadata during Evaluate or Validate to assess physical
                  applicability separately from implementation validation.
                </span>
              )}
            </div>
          </div>

          {(manifest.presets ?? []).some((p) => (p.expected_reference_points?.length ?? 0) > 0) ? (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] font-medium text-fm-primary">
                Reference verification points
              </span>
              <div className="overflow-x-auto rounded-fm-input border border-fm-border-subtle bg-fm-field">
                <table className="w-full border-collapse text-left text-[11px]">
                  <thead>
                    <tr className="border-b border-fm-border-subtle text-fm-muted">
                      <th className="px-2 py-1 font-medium">Reference</th>
                      <th className="px-2 py-1 font-medium">x (SI)</th>
                      <th className="px-2 py-1 font-medium">y (SI)</th>
                      <th className="px-2 py-1 font-medium">Rel. tol</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(manifest.presets ?? []).flatMap((preset) =>
                      (preset.expected_reference_points ?? []).map((pt, idx) => (
                        <tr
                          className="border-b border-fm-border-subtle/50 last:border-b-0"
                          key={`${preset.preset_id}:${pt.sample_id ?? idx}`}
                        >
                          <td className="px-2 py-1 text-fm-primary">{pt.label}</td>
                          <td className="px-2 py-1 font-fm-mono">{pt.x_si.toExponential(4)}</td>
                          <td className="px-2 py-1 font-fm-mono">{pt.y_si.toExponential(4)}</td>
                          <td className="px-2 py-1 font-fm-mono">
                            {pt.rel_tolerance.toExponential(1)}
                          </td>
                        </tr>
                      )),
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          ) : null}
        </TabsContent>

        {/* 7. Python */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="python">
          <div className="flex items-center justify-between gap-2">
            <span className="flex items-center gap-1 text-[11px] font-medium text-fm-primary">
              <Code2 size={13} aria-hidden="true" />
              Reproducible Python (`fm.analysis.models`)
            </span>
            <Button onClick={() => void handleCopyPython()} size="sm" variant="secondary">
              <Copy size={12} data-icon="inline-start" aria-hidden="true" />
              {copiedPython ? "Copied" : "Copy Python"}
            </Button>
          </div>
          <pre className="max-h-72 overflow-auto rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2 font-fm-mono text-[11px] text-fm-primary">
            {pythonScript}
          </pre>
        </TabsContent>
      </Tabs>
    </section>
  );
}
