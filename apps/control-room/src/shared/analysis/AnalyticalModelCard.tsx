"use client";

import {
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  Code2,
  Copy,
  ShieldCheck,
} from "lucide-react";
import { useMemo, useState, type JSX, type ReactNode } from "react";

import {
  createDefaultAnalyticalStudyDraft,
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
import { ScientificEquation } from "@/shared/ui/ScientificEquation";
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
  /** Optional active study draft; defaults to manifest defaults when browsing the catalog. */
  readonly draft?: AnalyticalStudyDraft | null;
  readonly evaluateResult?: EvaluateResultDto | null;
  readonly validateResult?: ValidateResultDto | null;
  readonly onApplyPreset?: (presetId: string) => void;
  /** Label for the preset action button (`Apply preset` in workspace, `Load preset` in catalog). */
  readonly presetActionLabel?: string;
  /** Optional header action controls (e.g. `Add to Analytical Studies`, `Add & Open Study`). */
  readonly headerActions?: ReactNode;
  readonly activeTab?: AnalyticalModelCardTabId;
  readonly onTabChange?: (tab: AnalyticalModelCardTabId) => void;
  readonly className?: string;
}

function formatDisplayValue(siValue: number, displayScale: number): string {
  if (!Number.isFinite(siValue)) return "—";
  const scaled = siValue * (Number.isFinite(displayScale) && displayScale !== 0 ? displayScale : 1);
  if (scaled === 0) return "0";
  const abs = Math.abs(scaled);
  if (abs >= 1e-3 && abs < 1e5) {
    return Number(scaled.toPrecision(4)).toString();
  }
  return scaled.toExponential(3);
}

/**
 * Shared 7-tab Scientific Model Card generated strictly from `AnalyticalModelManifestDto`
 * (`Overview`, `Parameters`, `Equations`, `Assumptions`, `Publications`, `Validation`, `Python`).
 *
 * Combines:
 * - Native MathML rendering (`ScientificEquation`) for equations, formulations, and symbols;
 * - Supported Formulations overview and Publication Presets;
 * - Human display units (`display_unit` / `display_scale`) alongside SI bounds;
 * - Strictly separated `Implementation Validation Status` vs `Simulation Applicability Status`
 *   and `expected_reference_points` verification tables;
 * - Reproducible `fm.analysis.models` Python script with Copy button.
 *
 * ZERO publication-name or model-ID branches!
 */
export function AnalyticalModelCard({
  manifest,
  draft: explicitDraft = null,
  evaluateResult,
  validateResult,
  onApplyPreset,
  presetActionLabel = "Apply preset",
  headerActions,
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

  const draft = useMemo(
    () => explicitDraft ?? createDefaultAnalyticalStudyDraft(manifest),
    [explicitDraft, manifest],
  );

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
    validateResult?.applicability?.status ??
    evaluateResult?.provenance?.applicability_status ??
    "unknown";
  const applicabilityReasons =
    validateResult?.applicability?.reasons ??
    evaluateResult?.provenance?.applicability_reasons ??
    [];

  const formulations = manifest.formulations ?? [];
  const outputs = manifest.outputs ?? [];
  const presets = manifest.presets ?? [];
  const equations = manifest.documentation?.equations ?? [];
  const forbiddenCombinations = manifest.forbidden_combinations ?? [];
  const publications = manifest.publications ?? [];

  return (
    <section
      aria-label={`${manifest.title} model card`}
      className={cn(
        "flex min-w-0 flex-col gap-fm-2.5 rounded-fm-card border border-fm-border-subtle bg-fm-panel p-fm-3",
        className,
      )}
      data-analytical-model-card={manifest.model_id}
      data-model-id={manifest.model_id}
      data-slot="analytical-model-card"
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-fm-1.5">
            <BookOpen size={15} className="shrink-0 text-fm-accent" aria-hidden="true" />
            <h3 className="text-sm font-medium text-fm-primary">{manifest.title}</h3>
            <Badge variant="secondary">v{manifest.model_version}</Badge>
            <Badge variant="secondary">{manifest.model_id}</Badge>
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
          <p className="text-xs text-fm-secondary">{manifest.summary}</p>
        </div>
        {headerActions ? (
          <div className="flex shrink-0 flex-wrap items-center gap-fm-1.5">
            {headerActions}
          </div>
        ) : null}
      </div>

      {/* Supported output badges */}
      {outputs.length > 0 ? (
        <div className="flex flex-wrap items-center gap-1 text-[11px]">
          <span className="font-medium text-fm-secondary">Outputs:</span>
          {outputs.map((out) => (
            <Badge key={out.kind} variant="accent">
              {out.label} ({out.y_unit_si})
            </Badge>
          ))}
        </div>
      ) : null}

      <Tabs onValueChange={setTab} value={currentTab}>
        <TabsList className="flex flex-wrap" presentation="line">
          {ANALYTICAL_MODEL_CARD_TABS.map((tab) => (
            <TabsTrigger key={tab.id} value={tab.id}>
              {tab.label}
            </TabsTrigger>
          ))}
        </TabsList>

        {/* 1. Overview (including Supported Formulations + Publication Presets) */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-3 text-xs" value="overview">
          <p className="whitespace-pre-line leading-relaxed text-fm-secondary">
            {manifest.documentation?.overview_md}
          </p>

          {formulations.length > 0 ? (
            <div className="flex flex-col gap-1.5">
              <span className="text-[11px] font-medium text-fm-primary">
                Supported Formulations ({formulations.length})
              </span>
              <div className="flex flex-col gap-1.5">
                {formulations.map((form) => (
                  <div
                    className={cn(
                      "flex flex-col gap-1 rounded-fm-input border p-fm-2",
                      draft.formulationId === form.id
                        ? "border-fm-accent/60 bg-fm-raised-selection"
                        : "border-fm-border-subtle bg-fm-field",
                    )}
                    key={form.id}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-medium text-fm-primary">{form.label}</span>
                      <div className="flex items-center gap-1">
                        <Badge variant="secondary">{form.id}</Badge>
                        {form.is_default ? <Badge variant="accent">Default</Badge> : null}
                      </div>
                    </div>
                    <p className="text-[11px] text-fm-secondary">{form.description}</p>
                    {form.equation_latex ? (
                      <ScientificEquation
                        className="mt-0.5 py-fm-1.5"
                        label={form.label}
                        latex={form.equation_latex}
                      />
                    ) : null}
                  </div>
                ))}
              </div>
            </div>
          ) : null}

          {presets.length > 0 ? (
            <div className="flex flex-col gap-1.5">
              <span className="text-[11px] font-medium text-fm-primary">
                Publication Presets ({presets.length})
              </span>
              <div className="grid gap-fm-1.5 sm:grid-cols-2">
                {presets.map((preset) => (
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
                        {presetActionLabel}
                      </Button>
                    ) : null}
                  </div>
                ))}
              </div>
            </div>
          ) : null}
        </TabsContent>

        {/* 2. Parameters (MathML symbol + Display unit + SI value + SI range + Fit flag) */}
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
                      <th className="px-2 py-1 font-medium">Display value</th>
                      <th className="px-2 py-1 font-medium">SI value</th>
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
                          <td className="px-2 py-1 font-serif text-fm-primary">
                            <ScientificEquation
                              inline
                              label={param.label}
                              latex={param.latex || param.symbol}
                            />
                          </td>
                          <td className="px-2 py-1 text-fm-primary">
                            <div>{param.label}</div>
                            <div className="text-[10px] text-fm-muted">
                              {param.description}
                            </div>
                          </td>
                          <td className="px-2 py-1 font-fm-mono tabular-nums text-fm-primary">
                            {formatDisplayValue(val, param.display_scale)} {param.display_unit}
                          </td>
                          <td className="px-2 py-1 font-fm-mono tabular-nums text-fm-secondary">
                            {val.toExponential(3)} {param.si_unit}
                          </td>
                          <td className="px-2 py-1 font-fm-mono tabular-nums text-fm-muted">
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

        {/* 3. Equations (native MathML via ScientificEquation — never raw LaTeX) */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="equations">
          {equations.length === 0 ? (
            <p className="text-fm-muted">
              No supplemental equations documented; see formulation equations in Overview.
            </p>
          ) : (
            equations.map((eq, idx) => (
              <div
                className="flex flex-col gap-1.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2"
                key={`${eq.label}:${idx}`}
              >
                <span className="font-medium text-fm-primary">{eq.label}</span>
                <ScientificEquation label={eq.label} latex={eq.latex} />
                <span className="text-[11px] text-fm-secondary">{eq.description}</span>
              </div>
            ))
          )}
        </TabsContent>

        {/* 4. Assumptions */}
        <TabsContent className="mt-fm-2 flex flex-col gap-fm-2 text-xs" value="assumptions">
          <p className="whitespace-pre-line leading-relaxed text-fm-secondary">
            {manifest.documentation?.assumptions_md}
          </p>
          {forbiddenCombinations.length > 0 ? (
            <div className="flex flex-col gap-1">
              <span className="text-[11px] font-medium text-fm-primary">
                Fail-closed composition guards
              </span>
              {forbiddenCombinations.map((rule, idx) => (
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
          {publications.map((pub, idx) => (
            <div
              className="flex flex-col gap-0.5 rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2"
              key={`${pub.title}:${idx}`}
            >
              <span className="font-medium text-fm-primary">{pub.title}</span>
              <span className="text-fm-secondary">
                {pub.authors} ({pub.year}) · <em>{pub.journal}</em>
              </span>
              <div className="flex flex-wrap gap-2 font-fm-mono text-[10px] text-fm-muted">
                {pub.doi ? <span className="text-fm-accent">DOI: {pub.doi}</span> : null}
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
                {manifest.documentation?.validation_summary_md}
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

          {presets.some((p) => (p.expected_reference_points?.length ?? 0) > 0) ? (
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
                    {presets.flatMap((preset) =>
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
          <pre
            className="max-h-72 overflow-auto rounded-fm-input border border-fm-border-subtle bg-fm-field p-fm-2 font-fm-mono text-[11px] text-fm-primary"
            data-slot="analytical-model-python-script"
          >
            {pythonScript}
          </pre>
        </TabsContent>
      </Tabs>
    </section>
  );
}
