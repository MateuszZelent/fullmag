import type {
  CreateCampaignInput,
  EnvironmentRecord,
  RenderVariantsRequest,
  RenderVariantsResponse,
} from "@testlab/contracts";
import type { StudyLiveScriptDraft } from "./studyDefinitionDraft";
import type { TargetRevisionApiFields } from "./v2Helpers";
import type { ParsedSweepPoint, WizardCriterionDraft } from "./v3Helpers";

export type AirboxField = "hmax_nm" | "hmin_nm" | "padding_factor" | "growth_rate" |
  "field_atol" | "field_rtol" | "max_dofs" | "optimize_iterations";

const decimal = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/;

export function airboxNumber(field: AirboxField, raw: string) {
  const clean = raw.trim().replace(",", ".");
  if (!clean && ["field_atol", "field_rtol", "max_dofs", "optimize_iterations", "hmin_nm"].includes(field)) {
    return { value: null, issue: null };
  }
  const value = Number(clean);
  let issue = null;
  if (!decimal.test(clean) || !Number.isFinite(value)) issue = "Podaj skończoną liczbę.";
  else if (field === "field_rtol" && value < 0) issue = "Podaj liczbę nieujemną.";
  else if (field === "field_atol" && value <= 0) issue = "Podaj liczbę dodatnią.";
  else if (field === "hmax_nm" && value < 0.5) issue = "Minimum wynosi 0,5 nm.";
  else if (field === "hmin_nm" && value < 0.2) issue = "Minimum wynosi 0,2 nm.";
  else if (field === "growth_rate" && (value < 1.05 || value > 2.5)) issue = "Dozwolony zakres to 1,05–2,5.";
  else if (field === "padding_factor" && (value < 1.5 || value > 10)) issue = "Dozwolony zakres to 1,5–10.";
  else if ((field === "max_dofs" || field === "optimize_iterations") && (!Number.isSafeInteger(value) || value <= 0)) {
    issue = "Podaj dodatnią liczbę całkowitą.";
  }
  return { value: issue ? null : value, issue };
}

export interface CustomSweep {
  readonly name: string;
  readonly unit: string;
  readonly text: string;
}

/** The legacy parser skips invalid tokens and repeated labels. Never submit the reduced set silently. */
export function sweepIssue(custom: CustomSweep, points: readonly ParsedSweepPoint[]) {
  const name = custom.name.trim();
  const unit = custom.unit.trim();
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) {
    return { field: "name", message: "Użyj liter A–Z, cyfr i podkreślenia. Zacznij od litery lub podkreślenia." };
  }
  const time = /^(?:dt|fixdt|fix_dt)$/i.test(name);
  if (time && unit && !/^[fpnuµμm]?s$/i.test(unit)) {
    return { field: "unit", message: "Wybierz jednostkę czasu od fs do s. Puste pole oznacza sekundy." };
  }
  const tokens = custom.text.split(/[\s,;]+/).filter(Boolean);
  if (!tokens.length) return { field: "values", message: "Podaj co najmniej jedną wartość." };
  const invalid = tokens.find(token => !decimal.test(token) || !Number.isFinite(Number(token)));
  if (invalid) return { field: "values", message: `„${invalid}” nie jest liczbą. Użyj kropki dziesiętnej.` };
  if (tokens.length !== points.length || new Set(points.map(p => p.value)).size !== points.length) {
    return { field: "values", message: "Usuń powtarzające się wartości." };
  }
  if (time && points.some(p => p.value <= 0)) return { field: "values", message: "Krok czasu musi być dodatni." };
  if (/^n[xyz]$/i.test(name) && points.some(p => p.value <= 0 || !Number.isSafeInteger(p.value))) {
    return { field: "values", message: "Liczby komórek siatki muszą być dodatnie i całkowite." };
  }
  return null;
}

function sourceKey(row: WizardCriterionDraft) {
  // The translator's description carries the expression, whose identity survives a line move.
  return JSON.stringify([row.metricKey, row.sourceLabel, row.description?.replace(/reference\.mx3:\d+ /, "")]);
}

export function pythonWizardCriteria(rows: readonly WizardCriterionDraft[]) {
  return rows.filter(row => row.mode !== "oracle_mumax3")
    .map(row => row.sourceLine == null ? row : { ...row, sourceLine: null, sourceLabel: null, description: null });
}

function uniqueSources(rows: readonly WizardCriterionDraft[]) {
  const index = new Map<string, WizardCriterionDraft | null>();
  for (const row of rows) {
    const key = sourceKey(row);
    index.set(key, index.has(key) ? null : row);
  }
  return index;
}

const editedFields = ["atol", "rtol", "expectedValue", "unit", "mode", "metricKey"] as const;

/** Keep manual edits, follow fresh defaults, and never guess a match for repeated expressions. */
export function reconcileWizardCriteria(
  current: readonly WizardCriterionDraft[],
  previous: readonly WizardCriterionDraft[],
  incoming: readonly WizardCriterionDraft[],
) {
  const rows = current.filter(row => row.sourceLine == null);
  const detected = current.filter(row => row.sourceLine != null);
  const previousSources = uniqueSources(previous);
  const incomingSources = uniqueSources(incoming);
  const previousById = new Map(previous.map(row => [row.id, row]));
  const detectedById = new Map(detected.map(row => [row.id, row]));
  const retained = new Set<WizardCriterionDraft>();
  const translated: WizardCriterionDraft[] = [];
  for (const next of incoming) {
    const key = sourceKey(next);
    const original = incomingSources.get(key) && previousSources.get(key);
    if (!original) {
      translated.push(next);
      continue;
    }
    const edited = detectedById.get(original.id);
    // A user may deliberately have deleted an extracted comparison.
    if (!edited || edited.sourceLine !== original.sourceLine) continue;
    retained.add(edited);
    const changes = editedFields.filter(field => edited[field] !== original[field]);
    translated.push({ ...next, ...Object.fromEntries(changes.map(field => [field, edited[field]])) });
  }
  let detached = 0;
  for (const edited of detected) {
    if (retained.has(edited)) continue;
    const original = previousById.get(edited.id);
    if (original && original.sourceLine === edited.sourceLine && editedFields.every(field => edited[field] === original[field])) continue;
    // The expression was removed or changed. Keep the user's values without obsolete source metadata.
    rows.push({ ...edited, sourceLine: null, sourceLabel: null, description: null });
    detached++;
  }
  return { rows: [...rows, ...translated], detached };
}

export function classifyPlan(plan: RenderVariantsResponse) {
  return {
    disabled: plan.capabilities.filter(cell => !cell.supported),
    blocked: plan.blocked_simulations,
    runnable: plan.runnable_simulations,
    total: plan.total_simulations,
  };
}

export function workerLabel(
  environment: string,
  worker: string,
  environments?: readonly Pick<EnvironmentRecord, "environment_id" | "name">[],
) {
  const labels: Record<string, string> = {
    "env-mumax3-oracle": "MuMax3 Oracle",
    "env-fullmag-solver-gpu": "Fullmag GPU",
    "env-fullmag-solver": "Fullmag CPU",
  };
  const customName = environments?.find((e) => e.environment_id === environment)?.name?.trim();
  const envName = labels[environment] ?? customName ?? environment;
  const cleanWorker = worker.trim();
  if (!cleanWorker) return `${envName} · bez wskazania`;
  if (cleanWorker.toLowerCase().startsWith(`${envName.toLowerCase()} · `)) return cleanWorker;
  return `${envName} · ${cleanWorker}`;
}

export interface SummarizedPlanWorkerPill {
  readonly key: string;
  readonly label: string;
  readonly job_count: number;
}

export function summarizePlanWorkers(
  groups: RenderVariantsResponse["worker_summary"],
  environments?: readonly Pick<EnvironmentRecord, "environment_id" | "name">[],
): SummarizedPlanWorkerPill[] {
  const byLabel = new Map<string, number>();
  for (const group of groups) {
    const label = workerLabel(group.environment_id, group.worker_hint, environments);
    byLabel.set(label, (byLabel.get(label) ?? 0) + group.job_count);
  }
  return [...byLabel.entries()].map(([label, job_count]) => ({
    key: label,
    label,
    job_count,
  }));
}

export function targetLabel(target: TargetRevisionApiFields) {
  switch (target.target_ref_kind) {
    case "worktree":
      return [target.target_checkout, target.target_node_id, target.target_commit?.slice(0, 10),
        target.target_dirty ? "lokalne zmiany" : null].filter(Boolean).join(" · ");
    case "commit_sha": return target.target_commit?.slice(0, 10) || "Nie wybrano commita";
    case "branch": return target.target_ref ?? "Nie wybrano gałęzi";
    case "latest_remote_master": return "origin/master";
  }
}

export function studyId(id: string, title: string) {
  return (id.trim() || title.trim())
    .normalize("NFKD").replace(/[\u0300-\u036f]/g, "")
    .toLowerCase().replace(/ł/g, "l").replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "");
}

export interface OracleSettings {
  readonly requested: boolean;
  readonly sweep: boolean;
  readonly rerun: boolean;
}

export function oracleOptions(settings: OracleSettings, hasSource: boolean, required: boolean, hasSweep: boolean) {
  const include = hasSource && (required || settings.requested);
  return {
    include_mumax3_oracle: include,
    mumax3_include_sweep: include && hasSweep && settings.sweep,
    mumax3_force_rerun: include && settings.rerun,
  };
}

/** A campaign uses the exact effective parameters previewed by the planner. */
export function campaignSettings(
  plan: RenderVariantsRequest,
  revision: TargetRevisionApiFields,
): CreateCampaignInput & Pick<TargetRevisionApiFields, "target_dirty"> {
  return {
    target_ref_kind: revision.target_ref_kind,
    target_ref: revision.target_ref,
    target_checkout: revision.target_checkout,
    target_commit: revision.target_commit,
    target_node_id: revision.target_node_id,
    target_dirty: revision.target_dirty,
    force_rerun: revision.force_rerun,
    include_mumax3_oracle: plan.include_mumax3_oracle,
    mumax3_include_sweep: plan.mumax3_include_sweep,
    mumax3_force_rerun: plan.mumax3_force_rerun,
    baseline_mode: plan.include_mumax3_oracle ? "oracle_mumax3" : "baseline_variant",
    variants: plan.variants,
    sweep_param_name: plan.sweep_param_name,
    sweep_param_unit: plan.sweep_param_unit,
    sweep_points: plan.sweep_points,
  };
}

// The same totals can describe different runnable variants. Compare each job
// before submission, ignoring scheduling hints that may change between polls.
export function matchesStudyPreview(shown: RenderVariantsResponse, current: RenderVariantsResponse) {
  return shown.runnable_simulations === current.runnable_simulations &&
    shown.blocked_simulations === current.blocked_simulations &&
    shown.jobs.length === current.jobs.length && shown.jobs.every((job, index) => {
      const fresh = current.jobs[index];
      return fresh && job.node_id === fresh.node_id && job.variant_id === fresh.variant_id &&
        job.blocked === fresh.blocked && job.effective_script === fresh.effective_script &&
        job.script_filename === fresh.script_filename && job.cache_policy === fresh.cache_policy &&
        job.target_environment_id === fresh.target_environment_id && JSON.stringify(job.spec) === JSON.stringify(fresh.spec);
    });
}

export async function preserveCompanions(
  paths: readonly string[],
  entrypoint: string,
  edited: Readonly<Record<string, string | undefined>>,
  read: (path: string) => Promise<string | undefined>,
): Promise<Record<string, string>> {
  const companions = [...new Set([...paths, ...Object.keys(edited)])].filter(
    path => path !== "scenario.yaml" && path !== entrypoint && path !== "reference.mx3" && !path.startsWith("variants/"),
  );
  const files = await Promise.all(companions.map(async path => {
    try {
      const local = Object.hasOwn(edited, path) ? edited[path] : undefined;
      const content = local ?? await read(path);
      if (typeof content !== "string") throw new Error("Brak treści pliku w odpowiedzi Hubu.");
      return [path, content] as const;
    } catch (error) {
      throw new Error(`Nie udało się odczytać pliku ${path}. ${error instanceof Error ? error.message : String(error)}`);
    }
  }));
  return Object.fromEntries(files);
}

export function variantEditConflict(
  jobs: RenderVariantsResponse["jobs"],
  live: Pick<StudyLiveScriptDraft, "dirtyFiles" | "extraFiles"> | null,
) {
  return jobs.find(job => !job.blocked && job.script_filename.startsWith("variants/") &&
    live?.dirtyFiles?.[job.script_filename] && live.extraFiles?.[job.script_filename] !== job.effective_script);
}
