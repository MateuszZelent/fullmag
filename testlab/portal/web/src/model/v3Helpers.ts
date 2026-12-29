import type {
  CampaignDagEdgeRecord,
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  DeclarativeCatalogEntry,
  ExecutionStatusKind,
  FemAirboxConfig,
  FidelityStatusKind,
  Mx3ExpectExpression,
  Mx3TranslateResponse,
  ConvergenceOrderAssertion,
  NumericCloseAssertion,
  ParityCloseAssertion,
  PhysicsVerdictKind,
  RenderedVariantJobPreview,
  RenderVariantsRequest,
  ScenarioRecord,
  SolverDevice,
  SolverEngineKind,
  StudyCheckoutTrendsResponse,
  StudyResultsComparisonResponse,
  StudySourceKind,
  StudyVariantConfigRecord,
} from "@testlab/contracts";

export interface WizardStepMeta {
  readonly id: "source" | "translate" | "variants" | "queue";
  readonly number: number;
  readonly label: string;
  readonly shortLabel: string;
}

export function getWizardSteps(sourceKind: StudySourceKind): readonly WizardStepMeta[] {
  if (sourceKind === "mx3") {
    return [
      { id: "source", number: 1, label: "Źródło .mx3 i MuMax3 Oracle", shortLabel: "1. Źródło (.mx3)" },
      { id: "translate", number: 2, label: "Translacja .mx3 → Fullmag", shortLabel: "2. Translacja" },
      { id: "variants", number: 3, label: "Warianty FDM/FEM, Airbox & Sweep", shortLabel: "3. Warianty i Sweep" },
      { id: "queue", number: 4, label: "Kolejka, workery i start", shortLabel: "4. Kolejka i start" },
    ];
  }
  return [
    { id: "source", number: 1, label: "Skrypt Python Fullmag i cel", shortLabel: "1. Skrypt Python" },
    { id: "variants", number: 2, label: "Warianty FDM/FEM, Airbox & Sweep", shortLabel: "2. Warianty i Sweep" },
    { id: "queue", number: 3, label: "Kolejka, workery i start", shortLabel: "3. Kolejka i start" },
  ];
}

export const DEFAULT_STUDY_AIRBOX: FemAirboxConfig = {
  mode: "auto",
  padding_factor: 3,
  boundary: "poisson_robin",
  hmax_nm: 8,
  hmin_nm: 2,
  growth_rate: 1.35,
  field_atol: null,
  field_rtol: null,
  max_dofs: null,
  force: false,
  optimize: "Netgen",
  optimize_iterations: null,
};

export function initialStudyAirbox(variants: readonly StudyVariantConfigRecord[]): FemAirboxConfig {
  const saved = variants.find((variant) => variant.enabled && variant.spec.fem_airbox)?.spec.fem_airbox
    ?? variants.find((variant) => variant.spec.fem_airbox)?.spec.fem_airbox;
  return saved
    ? {
        ...saved,
        mode: saved.mode ?? "manual",
        force: Boolean(saved.force),
        optimize: saved.optimize ?? "Netgen",
        optimize_iterations: saved.optimize_iterations ?? null,
      }
    : DEFAULT_STUDY_AIRBOX;
}

export function autoAirboxIssue(airbox: FemAirboxConfig): string | null {
  if (
    airbox.optimize_iterations != null &&
    (!Number.isSafeInteger(airbox.optimize_iterations) || airbox.optimize_iterations <= 0)
  ) {
    return "optimize_iterations musi być dodatnią liczbą całkowitą.";
  }
  if (airbox.mode !== "auto") return null;
  const { field_atol: atol, field_rtol: rtol, max_dofs: budget } = airbox;
  if (atol != null && (!Number.isFinite(atol) || atol <= 0)) return "field_atol musi być dodatnią, skończoną liczbą.";
  if (rtol != null && (!Number.isFinite(rtol) || rtol < 0)) return "field_rtol musi być nieujemną, skończoną liczbą.";
  if (budget != null && (!Number.isSafeInteger(budget) || budget <= 0)) {
    return "max_dofs musi być dodatnią, bezpieczną liczbą całkowitą.";
  }
  return null;
}

export function createDefaultStudyVariants(): StudyVariantConfigRecord[] {
  return [
    {
      variant_id: "fdm-cpu-fp64",
      label: "FDM CPU FP64",
      enabled: true,
      spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "cpu",
        precision: "double",
        execution_mode: "strict",
        integrator: "rk4",
      },
    },
    {
      variant_id: "fdm-gpu-fp64",
      label: "FDM GPU FP64",
      enabled: true,
      spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        integrator: "rk4",
      },
    },
    {
      variant_id: "fdm-gpu-fp32",
      label: "FDM GPU FP32 (mixed-red.)",
      enabled: true,
      spec: {
        engine: "fullmag",
        discretization: "fdm",
        device: "gpu",
        precision: "single",
        execution_mode: "strict",
        integrator: "rk4",
      },
    },
    {
      variant_id: "fem-gpu-robin",
      label: "FEM GPU FP64 (Poisson)",
      enabled: false,
      spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        fem_airbox: DEFAULT_STUDY_AIRBOX,
        integrator: "rk4",
      },
    },
    {
      variant_id: "fem-cpu-robin",
      label: "FEM CPU FP64 (Poisson)",
      enabled: false,
      spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "cpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        fem_airbox: DEFAULT_STUDY_AIRBOX,
        integrator: "rk4",
      },
    },
    {
      variant_id: "fem-cpu-fk",
      label: "FEM CPU FP64 (Fredkin-Koehler, bez Airbox)",
      enabled: false,
      spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "cpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "fredkin_koehler",
        fem_airbox: null,
        integrator: "rk4",
      },
    },
  ];
}

// A pair of explicit nulls marks a saved body mesh without a demag strategy.
// Older unspecified settings keep the catalog's automatic Airbox behavior.
function bodyOnlyFem({ spec }: StudyVariantConfigRecord): boolean {
  return spec.discretization === "fem" && spec.fem_demag === null && spec.fem_airbox === null;
}

export function usesFemAirbox(variant: StudyVariantConfigRecord): boolean {
  return variant.spec.discretization === "fem" && variant.spec.fem_demag !== "fredkin_koehler" &&
    !bodyOnlyFem(variant);
}

export function readWizardPreset(source: string, id: string) {
  const catalog: { scenarios: DeclarativeCatalogEntry[] } = JSON.parse(source);
  const study = catalog.scenarios.find(s => s.scenario_id === id);
  if (!study?.default_variants?.length) throw new Error(`Brak wariantów szablonu ${id} w katalogu.`);
  const criteria: WizardCriterionDraft[] = [];
  // Rules the criteria table cannot edit. The wizard saves them unchanged.
  const fixedAssertions: ConvergenceOrderAssertion[] = [];
  for (const rule of study.assertions) {
    if (rule.kind === "solver.completed") continue;
    if (rule.kind === "convergence.order") {
      fixedAssertions.push(rule);
      continue;
    }
    if (rule.kind !== "numeric.close" || !Number.isFinite(rule.expected_value) ||
        rule.actual.artifact !== "observables.json") {
      throw new Error(`Nieobsługiwane kryterium szablonu ${id} w katalogu.`);
    }
    criteria.push({
      id: rule.assertion_id, metricKey: rule.actual.field, expectedValue: String(rule.expected_value),
      atol: String(rule.atol), rtol: String(rule.rtol), unit: rule.unit, description: rule.description,
      sourceLine: rule.source_line,
      catalogRule: {
        ...(rule.norm ? { norm: rule.norm } : {}),
        ...(rule.apply_on_sweep ? { apply_on_sweep: rule.apply_on_sweep } : {}),
        ...(rule.discretization_limits ? { discretization_limits: rule.discretization_limits } : {}),
      },
    });
  }
  return { variants: [...study.default_variants], criteria, fixedAssertions };
}

function solverVariantSignature(v: StudyVariantConfigRecord): string {
  const s = v.spec;
  return [
    s.engine,
    s.discretization ?? "fdm",
    s.device,
    s.precision,
    s.fem_demag ?? "",
  ].join("|");
}

/**
 * Merges a study version's saved default_variants with the applicable
 * FDM/FEM catalog so the user can always inspect and toggle any legal solver
 * lane (CPU/GPU, FP64/FP32, FEM Poisson-Robin+Airbox, FEM Fredkin-Koehler)
 * without duplicating equivalent solver lanes that use an alias variant_id
 * (e.g. `fem-gpu-fp64-robin` vs `fem-gpu-robin`).
 */
export function mergeStudyVariantsWithDefaults(
  savedVariants?: readonly StudyVariantConfigRecord[] | null,
): StudyVariantConfigRecord[] {
  if (!savedVariants?.length) return createDefaultStudyVariants();
  const bodyOnly = savedVariants.some(bodyOnlyFem);
  const catalog = createDefaultStudyVariants().filter(v => !bodyOnly || v.spec.discretization !== "fem");
  const remaining = savedVariants.map((variant) => {
    const airbox = variant.spec.fem_airbox;
    const saved = airbox && airbox.mode == null
      ? { ...variant, spec: { ...variant.spec, fem_airbox: { ...airbox, mode: "manual" as const } } }
      : variant;
    return { saved, used: false };
  });

  const merged: StudyVariantConfigRecord[] = catalog.map((base) => {
    const baseSig = solverVariantSignature(base);
    const exactMatch = remaining.find((entry) => !entry.used && entry.saved.variant_id === base.variant_id);
    const sigMatch =
      exactMatch ??
      remaining.find((entry) => !entry.used && solverVariantSignature(entry.saved) === baseSig);
    if (!sigMatch) {
      return { ...base, enabled: false };
    }
    sigMatch.used = true;
    const match = sigMatch.saved;
    const mergedAirbox =
      match.spec.fem_airbox && base.spec.fem_airbox
        ? {
            ...base.spec.fem_airbox,
            ...match.spec.fem_airbox,
          }
        : match.spec.fem_airbox !== undefined
          ? match.spec.fem_airbox
          : base.spec.fem_airbox;
    return {
      ...base,
      ...match,
      spec: {
        ...base.spec,
        ...match.spec,
        fem_airbox: mergedAirbox,
      },
    };
  });
  for (const entry of remaining) {
    if (!entry.used) {
      merged.push(entry.saved);
    }
  }
  return merged;
}

interface FemPreviewRequest {
  readonly payload: RenderVariantsRequest;
  readonly cachedScript: string | null;
  readonly issue: string | null;
}

export type FemPreviewResult = { readonly request: FemPreviewRequest } & (
  | { readonly script: string }
  | { readonly error: string }
);

export function createFemPreviewRequest(
  studyPy: string,
  referenceMx3: string | null,
  airbox: FemAirboxConfig,
  translation: Pick<Mx3TranslateResponse, "study_py" | "fem_study_py"> | null,
): FemPreviewRequest | null {
  if (!studyPy.trim()) return null;
  const defaults = Object.keys(DEFAULT_STUDY_AIRBOX) as (keyof FemAirboxConfig)[];
  const matchesDefaults = defaults.every((key) => {
    if (key === "force") return Boolean(airbox.force) === Boolean(DEFAULT_STUDY_AIRBOX.force);
    if (key === "optimize") return (airbox.optimize ?? "Netgen") === DEFAULT_STUDY_AIRBOX.optimize;
    return (airbox[key] ?? null) === (DEFAULT_STUDY_AIRBOX[key] ?? null);
  });
  return {
    issue: autoAirboxIssue(airbox),
    cachedScript: matchesDefaults && translation?.study_py === studyPy ? translation.fem_study_py ?? null : null,
    payload: {
      study_py: studyPy,
      reference_mx3: referenceMx3,
      include_mumax3_oracle: false,
      variants: [{
        variant_id: "fem-gpu-robin", label: "FEM GPU FP64", enabled: true,
        spec: {
          engine: "fullmag", discretization: "fem", device: "gpu", precision: "double",
          execution_mode: "strict", integrator: "rk4", fem_demag: airbox.boundary, fem_airbox: airbox,
        },
      }],
    },
  };
}

type FemPreviewJob = Pick<RenderedVariantJobPreview, "effective_script" | "blocked" | "block_reason">;

export function watchFemPreview(
  request: FemPreviewRequest | null,
  render: (payload: RenderVariantsRequest) => Promise<{ readonly jobs: readonly FemPreviewJob[] }>,
  publish: (result: FemPreviewResult) => void,
): (() => void) | undefined {
  if (!request || request.cachedScript || request.issue) return;
  let active = true;
  const timer = setTimeout(async () => {
    try {
      const { jobs } = await render(request.payload);
      if (!active) return;
      const job = jobs[0];
      if (!job || job.blocked || !job.effective_script.trim()) {
        publish({ request, error: job?.block_reason || "Brak dostępnego skryptu FEM." });
      } else {
        publish({ request, script: job.effective_script });
      }
    } catch (error) {
      if (active) publish({ request, error: error instanceof Error ? error.message : String(error) });
    }
  }, 220);
  return () => {
    active = false;
    clearTimeout(timer);
  };
}

export function presentFemPreview(request: FemPreviewRequest | null, result: FemPreviewResult | null) {
  if (!request) return { text: "# Brak skryptu źródłowego.", badge: "brak źródła" };
  if (request.issue) return { text: `# ${request.issue}`, badge: "podgląd niedostępny" };
  if (request.cachedScript) return { text: request.cachedScript, badge: "podgląd FEM" };
  if (result?.request !== request) return { text: "# Generowanie wariantu FEM…", badge: "odświeżanie…" };
  if ("error" in result) return { text: `# ${result.error}`, badge: "podgląd niedostępny" };
  return { text: result.script, badge: "podgląd FEM" };
}

export interface ParsedSweepPoint {
  readonly label: string;
  readonly value: number;
}

/**
 * Parses a comma/semicolon/whitespace-separated list of numeric sweep values
 * for any arbitrary physical parameter (e.g. "40, 20, 10" with unit "fs").
 */
export function parseCustomSweepPoints(
  rawValues: string,
  unit: string,
): ParsedSweepPoint[] {
  const cleanUnit = unit.trim();
  const tokens = rawValues
    .split(/[\s,;]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  const out: ParsedSweepPoint[] = [];
  const seen = new Set<string>();
  for (const tok of tokens) {
    const num = Number(tok);
    if (!Number.isFinite(num)) continue;
    const label = cleanUnit ? `${tok}${cleanUnit}` : tok;
    if (seen.has(label)) continue;
    seen.add(label);
    out.push({ label, value: num });
  }
  return out;
}

export interface StudyFamilyGroup {
  readonly familyKey: string;
  readonly label: string;
  readonly items: readonly ScenarioRecord[];
  readonly impactedCount: number;
}

const FAMILY_LABELS: Record<string, string> = {
  anisotropy_energy: "Anizotropia i zachowanie energii",
  exchange_convergence: "Wymiana i zbieżność przestrzenna",
  demag_fem: "Demagnetyzacja i FEM / Airbox",
  mumax_parity: "Parytet MuMax3 / Fullmag",
  dynamics_llg: "Dynamika LLG i relaksacja",
  repo_unit_ci: "Testy jednostkowe, kontraktowe i CI",
  control_room_ui: "Control Room UI / E2E",
  other_physics: "Inne badania fizyczne",
};

export function resolveStudyFamilyKey(scenario: ScenarioRecord): string {
  if (scenario.study_family && scenario.study_family.trim()) {
    return scenario.study_family.trim();
  }
  if (scenario.mode === "ui") return "control_room_ui";
  if (scenario.execution_adapter === "repo_command" || scenario.execution_adapter === "external_ci") {
    return "repo_unit_ci";
  }
  if (scenario.source_kind === "mx3" || scenario.scenario_id.startsWith("mx3-")) {
    return "mumax_parity";
  }
  if (scenario.product_area === "fem" || scenario.product_area === "mesh") {
    return "demag_fem";
  }
  if (scenario.product_area === "fdm") {
    return "dynamics_llg";
  }
  return "other_physics";
}

export function groupScenariosByFamily(scenarios: readonly ScenarioRecord[]): StudyFamilyGroup[] {
  const map = new Map<string, ScenarioRecord[]>();
  for (const sc of scenarios) {
    const key = resolveStudyFamilyKey(sc);
    const list = map.get(key) ?? [];
    list.push(sc);
    map.set(key, list);
  }
  const order = [
    "anisotropy_energy",
    "exchange_convergence",
    "mumax_parity",
    "demag_fem",
    "dynamics_llg",
    "other_physics",
    "control_room_ui",
    "repo_unit_ci",
  ];
  return [...map.entries()]
    .sort(([a], [b]) => {
      const ia = order.indexOf(a);
      const ib = order.indexOf(b);
      if (ia !== -1 && ib !== -1) return ia - ib;
      if (ia !== -1) return -1;
      if (ib !== -1) return 1;
      return a.localeCompare(b);
    })
    .map(([familyKey, items]) => ({
      familyKey,
      label: FAMILY_LABELS[familyKey] ?? familyKey,
      items,
      impactedCount: items.filter((s) => s.freshness?.status === "needs_rerun").length,
    }));
}

export function isPhysicalSolverStudy(scenario: ScenarioRecord): boolean {
  if (scenario.mode !== "solver_headless") return false;
  return (
    scenario.execution_adapter === "fullmag_solver" ||
    scenario.execution_adapter === "mumax3_oracle" ||
    Boolean(scenario.source_kind) ||
    scenario.test_level === "physics_validation"
  );
}

// ── Graphical Sweep DAG Layout Math ──

export interface PositionedDagNode {
  readonly node: CampaignDagNodeRecord;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface DagLayoutResult {
  readonly width: number;
  readonly height: number;
  readonly positionedNodes: readonly PositionedDagNode[];
  readonly edges: readonly {
    readonly id: string;
    readonly from: PositionedDagNode;
    readonly to: PositionedDagNode;
    readonly style: CampaignDagEdgeRecord["style"];
  }[];
}

export function computeDagLayout(
  nodes: readonly CampaignDagNodeRecord[],
  edges: readonly CampaignDagEdgeRecord[],
): DagLayoutResult {
  const NODE_W = 248;
  const NODE_H = 82;
  const COL_GAP = 56;
  const ROW_GAP = 22;
  const PAD_X = 24;
  const PAD_Y = 24;

  const rootNode = nodes.find((n) => n.kind === "root") ?? null;
  const aggNode = nodes.find((n) => n.kind === "aggregation") ?? null;
  const branchOrder: string[] = [];
  const byBranch = new Map<string, CampaignDagNodeRecord[]>();

  for (const n of nodes) {
    if (n.kind === "root" || n.kind === "aggregation") continue;
    if (!byBranch.has(n.branch_id)) {
      branchOrder.push(n.branch_id);
      byBranch.set(n.branch_id, []);
    }
    byBranch.get(n.branch_id)!.push(n);
  }

  // Place MuMax3 oracle branch first at top for clear visual hierarchy.
  branchOrder.sort((a, b) => {
    const aOracle = byBranch.get(a)?.[0]?.kind === "oracle" ? 0 : 1;
    const bOracle = byBranch.get(b)?.[0]?.kind === "oracle" ? 0 : 1;
    return aOracle - bOracle;
  });

  const maxBranchDepth = Math.max(
    1,
    ...Array.from(byBranch.values()).map((arr) => arr.length),
  );
  const branchCount = Math.max(1, branchOrder.length);
  const totalHeight = Math.max(220, PAD_Y * 2 + branchCount * NODE_H + (branchCount - 1) * ROW_GAP);
  const centerY = totalHeight / 2 - NODE_H / 2;

  const positioned: PositionedDagNode[] = [];
  const byId = new Map<string, PositionedDagNode>();

  if (rootNode) {
    const p: PositionedDagNode = {
      node: rootNode,
      x: PAD_X,
      y: centerY,
      width: NODE_W,
      height: NODE_H,
    };
    positioned.push(p);
    byId.set(rootNode.node_id, p);
  }

  const branchStartCol = rootNode ? 1 : 0;
  for (let rowIdx = 0; rowIdx < branchOrder.length; rowIdx += 1) {
    const bId = branchOrder[rowIdx]!;
    const branchNodes = byBranch.get(bId) ?? [];
    const y = PAD_Y + rowIdx * (NODE_H + ROW_GAP);
    for (let colIdx = 0; colIdx < branchNodes.length; colIdx += 1) {
      const n = branchNodes[colIdx]!;
      const x = PAD_X + (branchStartCol + colIdx) * (NODE_W + COL_GAP);
      const p: PositionedDagNode = { node: n, x, y, width: NODE_W, height: NODE_H };
      positioned.push(p);
      byId.set(n.node_id, p);
    }
  }

  const aggCol = branchStartCol + maxBranchDepth;
  if (aggNode) {
    const p: PositionedDagNode = {
      node: aggNode,
      x: PAD_X + aggCol * (NODE_W + COL_GAP),
      y: centerY,
      width: NODE_W + 14,
      height: NODE_H,
    };
    positioned.push(p);
    byId.set(aggNode.node_id, p);
  }

  const totalCols = aggCol + (aggNode ? 1 : 0);
  const totalWidth = Math.max(760, PAD_X * 2 + totalCols * NODE_W + Math.max(0, totalCols - 1) * COL_GAP + 24);

  const layoutEdges = edges
    .map((e, idx) => {
      const from = byId.get(e.from_node_id);
      const to = byId.get(e.to_node_id);
      if (!from || !to) return null;
      return {
        id: `edge-${idx}-${e.from_node_id}-${e.to_node_id}`,
        from,
        to,
        style: e.style,
      };
    })
    .filter((item): item is NonNullable<typeof item> => item !== null);

  return {
    width: totalWidth,
    height: totalHeight,
    positionedNodes: positioned,
    edges: layoutEdges,
  };
}

// ── Formatting & Theme-Safe Chart Colors ──

export function formatScientific(val: number | null | undefined, digits = 3): string {
  if (val === null || val === undefined || !Number.isFinite(val)) return "—";
  if (val === 0) return "0";
  const abs = Math.abs(val);
  if (abs >= 1e-3 && abs < 1e4) {
    return Number(val.toPrecision(digits + 1)).toString();
  }
  return val.toExponential(digits);
}

export function formatDurationMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(2)} s`;
  const m = Math.floor(ms / 60_000);
  const s = ((ms % 60_000) / 1000).toFixed(1);
  return `${m}m ${s}s`;
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes <= 0) return "—";
  const mib = bytes / (1024 * 1024);
  if (mib < 1024) return `${mib.toFixed(0)} MiB`;
  return `${(mib / 1024).toFixed(2)} GiB`;
}

const CHART_PALETTE = [
  "#f59e0b", // amber (oracle)
  "#3b82f6", // blue (FDM CPU)
  "#14b8a6", // teal (FDM GPU FP64)
  "#a855f7", // purple (FDM GPU FP32)
  "#ec4899", // pink (FEM Robin)
  "#22c55e", // green (FEM FK)
  "#f97316", // orange
  "#06b6d4", // cyan
];

/** Campaign lists are newest first. Never fall back to another version. */
export function selectVersionCampaigns<T extends Pick<ComparisonCampaignRecord, "scenario_id" | "version_id" | "campaign_id">>(
  list: readonly T[], scenarioId: string | null, versionId: string | null, preferredId: string | null,
) {
  const campaigns = list.filter((c) => c.scenario_id === scenarioId && c.version_id === versionId);
  const selected = campaigns.find((c) => c.campaign_id === preferredId) ?? campaigns[0];
  return { campaigns, campaignId: selected?.campaign_id ?? null };
}

export function matchesCampaignResult(
  result: Pick<StudyResultsComparisonResponse, "scenario_id" | "campaign_id" | "metric_key">,
  scenarioId: string, campaignId: string, metric: string,
): boolean {
  return result.scenario_id === scenarioId && result.campaign_id === campaignId &&
    (!metric || result.metric_key === metric);
}

// Keep filter choices available after an error, without rendering stale data.
export function trendControlState<T extends Pick<StudyCheckoutTrendsResponse,
  "scenario_id" | "metric_key" | "selected_gpu_uuid" | "available_metrics" | "available_gpus">>(
  previous: T | null, scenarioId: string, filter: { metric: string; gpuUuid: string }, error: string | null,
) {
  const scoped = previous?.scenario_id === scenarioId ? previous : null;
  const metric = filter.metric || scoped?.metric_key || "";
  const matches = scoped?.metric_key === metric;
  const gpus = matches ? scoped?.available_gpus ?? [] : [];
  return {
    metric,
    metrics: scoped?.available_metrics ?? [],
    gpus,
    missingGpu: Boolean(filter.gpuUuid) && !gpus.some((g) => g.gpu_uuid === filter.gpuUuid),
    data: !error && matches && (scoped?.selected_gpu_uuid ?? "") === filter.gpuUuid ? scoped : null,
  };
}

/** A zero breaks a log line. Draw a dot when the adjacent samples are both gaps. */
export function drawSeriesLine(
  ctx: Pick<CanvasRenderingContext2D, "beginPath" | "stroke" | "moveTo" | "lineTo" | "arc" | "fill">,
  xs: readonly number[], values: readonly number[],
  toX: (x: number) => number, toY: (y: number) => number, logMagnitude: boolean,
) {
  let length = 0;
  let startX = 0;
  let startY = 0;
  const finishSegment = () => {
    if (length === 1) {
      ctx.beginPath();
      ctx.arc(startX, startY, 3, 0, Math.PI * 2);
      ctx.fill();
    } else if (length > 1) {
      ctx.stroke();
    }
    length = 0;
  };
  for (let i = 0; i < Math.min(xs.length, values.length); i++) {
    const y = logMagnitude ? Math.log10(Math.abs(values[i]!)) : values[i]!;
    if (!Number.isFinite(y) || !Number.isFinite(xs[i])) {
      finishSegment();
      continue;
    }
    const px = toX(xs[i]!);
    const py = toY(y);
    if (length === 0) {
      ctx.beginPath();
      ctx.moveTo(px, py);
      startX = px;
      startY = py;
    } else {
      ctx.lineTo(px, py);
    }
    length++;
  }
  finishSegment();
}

export function getSeriesColor(index: number, engine?: SolverEngineKind): string {
  if (engine === "mumax3") return CHART_PALETTE[0]!;
  return CHART_PALETTE[(index % (CHART_PALETTE.length - 1)) + 1]!;
}

export function executionStatusLabel(status: ExecutionStatusKind | null | undefined): {
  label: string;
  tone: "ok" | "warn" | "danger" | "muted";
} {
  switch (status) {
    case "completed":
      return { label: "Ukończono", tone: "ok" };
    case "unsupported_combination":
      return { label: "Zablokowane (planner)", tone: "muted" };
    case "timed_out":
      return { label: "Timeout", tone: "danger" };
    case "infra_error":
      return { label: "Błąd infra", tone: "danger" };
    case "failed":
      return { label: "Błąd wykonania", tone: "danger" };
    case "cancelled":
      return { label: "Anulowano", tone: "muted" };
    default:
      return { label: "W toku / Oczekuje", tone: "muted" };
  }
}

export function fidelityStatusLabel(status: FidelityStatusKind | null | undefined): {
  label: string;
  tone: "ok" | "warn" | "danger" | "muted";
} {
  switch (status) {
    case "verified":
      return { label: "Wierność potwierdzona", tone: "ok" };
    case "warning":
      return { label: "Ostrzeżenie wierności", tone: "warn" };
    case "diverged":
      return { label: "Rozbieżność eksperymentu!", tone: "danger" };
    case "blocked_by_fidelity":
      return { label: "Zablokowane przez wierność", tone: "danger" };
    default:
      return { label: "Nie dotyczy", tone: "muted" };
  }
}

export function physicsVerdictLabel(verdict: PhysicsVerdictKind | null | undefined): {
  label: string;
  tone: "ok" | "warn" | "danger" | "muted";
} {
  switch (verdict) {
    case "passed":
      return { label: "Fizyka zgodna (PASS)", tone: "ok" };
    case "failed":
      return { label: "Przekroczona tolerancja (FAIL)", tone: "danger" };
    case "blocked_by_fidelity":
      return { label: "Zablokowane przez wierność", tone: "danger" };
    case "incomplete":
      return { label: "Niekompletne dane", tone: "warn" };
    default:
      return { label: "Nieocenione", tone: "muted" };
  }
}

export function resolveDagNodeBadge(node: CampaignDagNodeRecord): string {
  if (node.kind === "root") return "ŹRÓDŁO";
  if (node.kind === "aggregation") return "AGREGACJA";
  if (node.execution_status === "unsupported_combination") return "LOCKED";
  if (node.fidelity_status === "diverged") return "DIVERGED";
  if (
    node.status === "failed" ||
    node.physics_verdict === "failed" ||
    node.physics_verdict === "blocked_by_fidelity"
  ) {
    return "FAIL";
  }
  if (node.status === "cancelled") return "ANULOWANO";
  if (node.physics_verdict === "incomplete") return "NIEPEŁNE";
  if (node.status === "running") return `${Math.round(node.progress_pct)}%`;
  if (node.cache_hit) return "CACHE HIT";
  if (node.physics_verdict === "passed") return "PASS";
  return "QUEUED";
}

export interface CampaignProgressSegments {
  readonly total: number;
  readonly passedPct: number;
  readonly warnPct: number;
  readonly runningPct: number;
  readonly failedPct: number;
  readonly queuedPct: number;
  readonly terminalPct: number;
}

export function computeCampaignProgressSegments(
  nodes: readonly CampaignDagNodeRecord[],
): CampaignProgressSegments {
  const runNodes = nodes.filter((n) => n.kind === "oracle" || n.kind === "variant_run");
  const total = runNodes.length;
  if (total === 0) {
    return {
      total: 0,
      passedPct: 0,
      warnPct: 0,
      runningPct: 0,
      failedPct: 0,
      queuedPct: 0,
      terminalPct: 0,
    };
  }

  let passedCount = 0;
  let warnCount = 0;
  let runningCount = 0;
  let failedCount = 0;
  let queuedCount = 0;
  let terminalCount = 0;

  for (const node of runNodes) {
    if (
      node.status === "completed" ||
      node.status === "failed" ||
      node.status === "cancelled" ||
      node.execution_status === "unsupported_combination"
    ) {
      terminalCount += 1;
    }

    if (
      node.execution_status === "unsupported_combination" ||
      node.status === "cancelled"
    ) {
      queuedCount += 1;
    } else if (
      node.fidelity_status === "diverged" ||
      node.status === "failed" ||
      node.physics_verdict === "failed" ||
      node.physics_verdict === "blocked_by_fidelity"
    ) {
      failedCount += 1;
    } else if (node.status === "running") {
      runningCount += 1;
    } else if (
      node.physics_verdict === "incomplete" ||
      (node.physics_verdict === "passed" &&
        node.tolerance_budget_pct !== null &&
        node.tolerance_budget_pct > 70) ||
      (node.status === "completed" && node.fidelity_status === "warning")
    ) {
      warnCount += 1;
    } else if (
      node.physics_verdict === "passed" ||
      (node.status === "completed" && node.execution_status === "completed")
    ) {
      passedCount += 1;
    } else {
      queuedCount += 1;
    }
  }

  return {
    total,
    passedPct: (passedCount / total) * 100,
    warnPct: (warnCount / total) * 100,
    runningPct: (runningCount / total) * 100,
    failedPct: (failedCount / total) * 100,
    queuedPct: (queuedCount / total) * 100,
    terminalPct: Math.min(100, Math.round((terminalCount / total) * 100)),
  };
}

export function resolveCampaignPhysicsTone(
  campaign: ComparisonCampaignRecord,
): "ok" | "warn" | "danger" | "muted" {
  const ex = campaign.execution_summary;
  const ph = campaign.physics_summary;
  if (
    campaign.fidelity_status === "diverged" ||
    ex.failed > 0 ||
    ph.failed > 0 ||
    ph.blocked > 0
  ) {
    return "danger";
  }
  if (ph.warn > 0) {
    return "warn";
  }
  if (ex.completed > 0 && ph.passed > 0) {
    return "ok";
  }
  return "muted";
}

export function isInverseSweepParam(
  paramName: string,
  paramUnit?: string | null,
): boolean {
  const unit = (paramUnit ?? "").trim().toLowerCase();
  if (
    unit === "cells" ||
    unit === "elements" ||
    unit === "nodes" ||
    unit === "points" ||
    unit === "count"
  ) {
    return true;
  }
  const name = paramName.trim().toLowerCase();
  return /^(?:n[xyz]?|n_?(?:cells|elem|elements|grid|pts|points)|cells|mesh_?n|refinement|grid_?size|resolution)$/.test(
    name,
  );
}

export function findNearestXIndex(xValues: readonly number[], targetX: number): number {
  if (xValues.length === 0) return -1;
  let bestIdx = 0;
  let bestDist = Math.abs(xValues[0]! - targetX);
  for (let i = 1; i < xValues.length; i += 1) {
    const dist = Math.abs(xValues[i]! - targetX);
    if (dist < bestDist) {
      bestDist = dist;
      bestIdx = i;
    }
  }
  return bestIdx;
}

/** Interpolate the displayed line at the cursor time, without extrapolating. */
export function sampleTrajectoryAtX(
  xs: readonly number[],
  ys: readonly number[],
  x: number,
): number | undefined {
  const size = Math.min(xs.length, ys.length);
  if (!Number.isFinite(x) || size === 0 || x < xs[0]! || x > xs[size - 1]!) return undefined;
  let lo = 0;
  let hi = size - 1;
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2);
    if (xs[mid]! < x) lo = mid + 1;
    else hi = mid;
  }
  const rightY = ys[lo]!;
  if (!Number.isFinite(rightY)) return undefined;
  if (xs[lo] === x) return rightY;
  const leftY = ys[lo - 1]!;
  if (lo === 0 || !Number.isFinite(leftY)) return undefined;
  const fraction = (x - xs[lo - 1]!) / (xs[lo]! - xs[lo - 1]!);
  return leftY + fraction * (rightY - leftY);
}

export interface WizardSourceSwitchInput {
  readonly nextKind: StudySourceKind;
  readonly currentMx3Source: string;
  readonly currentStudyPy: string;
  readonly defaultPythonStarter: string;
  readonly defaultMx3Starter: string;
}

export interface WizardSourceSwitchResult {
  readonly sourceKind: StudySourceKind;
  readonly mx3Source: string;
  readonly studyPy: string;
  readonly includeMumax3Oracle: boolean;
  readonly preservedExistingPython: boolean;
}

/**
 * Non-destructive transition when switching between MuMax3 (.mx3) and Fullmag Python
 * in StudyWizard Step 1. Preserves both the user's .mx3 script and any already-translated
 * or edited Fullmag Python script so switching modes never silently clobbers user work
 * or replaces the physical problem with a different benchmark.
 */
export function resolveWizardSourceSwitch(
  input: WizardSourceSwitchInput,
): WizardSourceSwitchResult {
  if (input.nextKind === "fullmag_python") {
    const hasStudyPy = input.currentStudyPy.trim().length > 0;
    return {
      sourceKind: "fullmag_python",
      mx3Source: input.currentMx3Source,
      studyPy: hasStudyPy ? input.currentStudyPy : input.defaultPythonStarter,
      includeMumax3Oracle: false,
      preservedExistingPython: hasStudyPy,
    };
  }
  return {
    sourceKind: "mx3",
    mx3Source:
      input.currentMx3Source.trim().length > 0
        ? input.currentMx3Source
        : input.defaultMx3Starter,
    studyPy: input.currentStudyPy,
    includeMumax3Oracle: true,
    preservedExistingPython: false,
  };
}

export interface ScriptCompareOption {
  readonly key: string;
  readonly label: string;
}

/**
 * Resolves a valid pair of left/right script keys for side-by-side comparison editors,
 * preferring `preferredLeftKey` (e.g. `reference.mx3`) on the left and a distinct script
 * on the right whenever at least two scripts are available.
 */
export function resolveComparePairSelection(
  items: readonly ScriptCompareOption[],
  requestedLeft: string,
  requestedRight: string,
  preferredLeftKey?: string | null,
): { readonly leftKey: string; readonly rightKey: string } {
  if (items.length === 0) {
    return { leftKey: "", rightKey: "" };
  }
  const hasKey = (key: string) => items.some((item) => item.key === key);
  const leftKey = hasKey(requestedLeft)
    ? requestedLeft
    : preferredLeftKey && hasKey(preferredLeftKey)
      ? preferredLeftKey
      : items[0]!.key;

  let rightKey = hasKey(requestedRight) ? requestedRight : "";
  if (!rightKey || (items.length > 1 && rightKey === leftKey)) {
    const other = items.find((item) => item.key !== leftKey);
    rightKey = other ? other.key : leftKey;
  }
  return { leftKey, rightKey };
}

export interface WizardCriterionDraft {
  readonly id: string;
  readonly mode?: "fixed" | "oracle_mumax3";
  readonly metricKey: string;
  readonly expectedValue: string;
  readonly atol: string;
  readonly rtol: string;
  readonly unit: string;
  readonly sourceLine?: number | null;
  readonly sourceLabel?: string | null;
  readonly description?: string | null;
  /** Rule settings that come from the catalog and are not edited in the table. */
  readonly catalogRule?: Pick<NumericCloseAssertion, "norm" | "apply_on_sweep" | "discretization_limits">;
}

function allocateUniqueId(base: string, used: Set<string>, line?: number | null, idx?: number): string {
  const cleanBase = base.replace(/[^a-zA-Z0-9_.-]+/g, "_").replace(/^_+|_+$/g, "") || "metric";
  if (!used.has(cleanBase)) {
    used.add(cleanBase);
    return cleanBase;
  }
  if (line !== null && line !== undefined && Number.isFinite(line)) {
    const withLine = `${cleanBase}_l${Math.round(line)}`;
    if (!used.has(withLine)) {
      used.add(withLine);
      return withLine;
    }
  }
  let suffix = (idx ?? used.size) + 1;
  while (used.has(`${cleanBase}_${suffix}`)) {
    suffix += 1;
  }
  const unique = `${cleanBase}_${suffix}`;
  used.add(unique);
  return unique;
}

export function mx3ComparisonIssue(ex: Mx3ExpectExpression): string | null {
  if (ex.comparison_issue) return ex.comparison_issue;
  if (!ex.observable_key?.trim()) return "Brak odpowiadającej obserwabli Fullmaga.";
  if (!Number.isFinite(ex.expected_value)) return "Nie określono liczbowej wartości oczekiwanej.";
  if (ex.tolerance == null || !Number.isFinite(ex.tolerance) || ex.tolerance < 0) {
    return "Nie określono nieujemnej tolerancji liczbowej.";
  }
  if (!ex.unit?.trim()) return "Brak jednostki obserwabli.";
  return null;
}

/** Importability describes the source, independently of saved or edited assertions and run verdicts. */
export function mx3ImportSummary(translation: Pick<Mx3TranslateResponse,
  "extracted_expects" | "stages_detected" | "static_probes_detected" | "diagnostics" | "fidelity_status"
>) {
  const total = translation.extracted_expects.length;
  const skipped = translation.extracted_expects.filter(ex => mx3ComparisonIssue(ex) !== null).length;
  const staticProbes = translation.static_probes_detected ?? 0;
  return {
    total, eligible: total - skipped, skipped, staticProbes,
    otherStages: translation.stages_detected - staticProbes,
    needsReview: skipped > 0 || translation.diagnostics.length > 0 || translation.fidelity_status !== "verified",
  };
}

/** The AST bridge can return a Python error stub even when parsing failed. */
export function mx3ImportFailure(translation: Pick<Mx3TranslateResponse, "diagnostics" | "study_py">): string | null {
  const issue = translation.diagnostics.find(d => d.construct === "parse_or_interpret");
  if (!issue && translation.study_py.trim() && !/^raise (?:SystemExit|ValueError)\(/m.test(translation.study_py)) {
    return null;
  }
  const first = issue ?? translation.diagnostics[0];
  const location = first?.line ? `Linia ${first.line} · ` : "";
  const index = first?.message.match(/Vector index out of range:\s*(-?\d+)/i)?.[1];
  if (index) return `${location}Indeks ${index} jest poza zakresem. Wybierz składową 0, 1 lub 2.`;
  return location + (first?.message.replace(/^line \d+:\s*/i, "") || "Nie udało się przetłumaczyć pliku .mx3.");
}

export function mx3ScriptConflict(current: string, generated: string): boolean {
  return current.trim().length > 0 && current !== generated;
}

export function mx3ExpectsToWizardCriteria(
  expects: readonly Mx3ExpectExpression[],
): WizardCriterionDraft[] {
  const used = new Set<string>();
  return expects.flatMap((ex, index) => {
    if (mx3ComparisonIssue(ex)) return [];
    const key = ex.observable_key!.trim();
    const call = ex.kind === "vector_component" ? "expectv" : "expect";
    return [{
      id: allocateUniqueId(key, used, ex.line, index),
      metricKey: key,
      expectedValue: String(ex.expected_value),
      atol: String(ex.tolerance),
      rtol: "0",
      unit: ex.unit!.trim(),
      sourceLine: ex.line,
      sourceLabel: ex.label,
      description: `Wykryto z reference.mx3:${ex.line} ${call}("${ex.label}", ${ex.actual_expr})`,
    }];
  });
}

export function replaceWizardMx3Criteria(
  rows: readonly WizardCriterionDraft[],
  expects: readonly Mx3ExpectExpression[],
): WizardCriterionDraft[] {
  return [...rows.filter(row => row.sourceLine == null), ...mx3ExpectsToWizardCriteria(expects)];
}

export function wizardCriterionIssue(row: WizardCriterionDraft, sourceKind?: StudySourceKind): string | null {
  if (row.mode === "oracle_mumax3" && sourceKind === "fullmag_python") {
    return "To kryterium wymaga źródła MuMax3. Wybierz stałą wartość albo wróć do skryptu .mx3.";
  }
  if (!row.metricKey.trim()) return "Podaj nazwę obserwabli.";
  if (row.mode !== "oracle_mumax3") {
    if (!row.expectedValue.trim() || !Number.isFinite(Number(row.expectedValue))) {
      return "Podaj skończoną wartość oczekiwaną.";
    }
  }
  for (const [label, value] of [["atol", row.atol], ["rtol", row.rtol]] as const) {
    if (!value.trim() || !Number.isFinite(Number(value)) || Number(value) < 0) {
      return `Podaj nieujemną, skończoną tolerancję ${label}.`;
    }
  }
  if (!row.unit.trim()) return "Podaj jednostkę (1 dla wielkości bezwymiarowej).";
  return null;
}

export function appendWizardOraclePreset(
  rows: readonly WizardCriterionDraft[],
  preset: "m_average" | "energies",
  mx3Source?: string | null,
): WizardCriterionDraft[] {
  const existing = new Set(rows.map((r) => r.metricKey.trim()));
  const usedIds = new Set(rows.map((r) => r.id.trim()));
  const cleanedMx3 = (mx3Source ?? "").replace(
    /^\s*(?:Dind|Dbulk)\s*=\s*[+-]?0(?:\.0*)?(?:e[+-]?\d+)?\s*;?\s*(?:\/\/[^\n]*)?$/gim,
    "",
  );
  const dmiActive = /\b(?:(?:ext_(?:Inter|Scale))?D(?:ind|bulk)|Include|TableAddAs|TableAddVar)\b/i.test(cleanedMx3);
  const templates =
    preset === "m_average"
      ? [
          { key: "mx_final", atol: "0.001", rtol: "0", unit: "1", desc: "Średnia <mx> z MuMax3 Oracle" },
          { key: "my_final", atol: "0.001", rtol: "0", unit: "1", desc: "Średnia <my> z MuMax3 Oracle" },
          { key: "mz_final", atol: "0.001", rtol: "0", unit: "1", desc: "Średnia <mz> z MuMax3 Oracle" },
        ]
      : [
          { key: "e_total_final", atol: "1e-24", rtol: "0.01", unit: "J", desc: "E_total z MuMax3 Oracle" },
          {
            key: dmiActive ? "e_exch_final" : "e_ex_final",
            atol: "1e-24",
            rtol: "0.01",
            unit: "J",
            desc: dmiActive ? "E_exch (+DMI) z MuMax3 Oracle" : "E_ex z MuMax3 Oracle",
          },
          { key: "e_demag_final", atol: "1e-24", rtol: "0.01", unit: "J", desc: "E_demag z MuMax3 Oracle" },
        ];
  const added: WizardCriterionDraft[] = [];
  for (const tpl of templates) {
    if (existing.has(tpl.key)) continue;
    added.push({
      id: allocateUniqueId(tpl.key, usedIds),
      mode: "oracle_mumax3",
      metricKey: tpl.key,
      expectedValue: "",
      atol: tpl.atol,
      rtol: tpl.rtol,
      unit: tpl.unit,
      description: tpl.desc,
    });
    existing.add(tpl.key);
  }
  return [...rows, ...added];
}

export function buildAssertionsFromWizardCriteria(
  criteria: readonly WizardCriterionDraft[],
  stepId: string,
  reservedIds: readonly string[] = [],
  sourceKind?: StudySourceKind,
): (NumericCloseAssertion | ParityCloseAssertion)[] {
  const used = new Set(reservedIds);
  return criteria.map((row, i) => {
    const issue = wizardCriterionIssue(row, sourceKind);
    if (issue) throw new Error(`Kryterium ${i + 1} (${row.id}): ${issue}`);
    const field = row.metricKey.trim();
    const assertionId = allocateUniqueId(row.id.trim() || field, used, row.sourceLine, i);
    if (row.mode === "oracle_mumax3") {
      return {
        assertion_id: assertionId,
        step_id: stepId,
        kind: "parity.close",
        actual: { artifact: "observables.json", field },
        baseline: { source: "oracle_mumax3", field },
        atol: Number(row.atol),
        rtol: Number(row.rtol),
        unit: row.unit.trim(),
        description: row.description?.trim() || `Parytet ${field} względem MuMax3 Oracle`,
      };
    }
    return {
      assertion_id: assertionId,
      step_id: stepId,
      kind: "numeric.close",
      actual: { artifact: "observables.json", field },
      reference: { field },
      expected_value: Number(row.expectedValue),
      atol: Number(row.atol),
      rtol: Number(row.rtol),
      unit: row.unit.trim(),
      ...row.catalogRule,
      ...(row.sourceLine != null ? { source_line: row.sourceLine } : {}),
      description: row.description?.trim() || `Oczekiwana wartość ${field} = ${row.expectedValue}`,
    };
  });
}

export function buildNumericAssertionsFromWizardCriteria(
  criteria: readonly WizardCriterionDraft[],
  stepId: string,
  reservedIds: readonly string[] = [],
): NumericCloseAssertion[] {
  return buildAssertionsFromWizardCriteria(
    criteria.map((c) => ({ ...c, mode: "fixed" as const })),
    stepId,
    reservedIds,
  ) as NumericCloseAssertion[];
}

export function buildNumericAssertionsFromMx3Expects(
  expects: readonly Mx3ExpectExpression[],
  stepId: string,
  reservedIds: readonly string[] = [],
): NumericCloseAssertion[] {
  return buildNumericAssertionsFromWizardCriteria(mx3ExpectsToWizardCriteria(expects), stepId, reservedIds);
}

/** Invalidated by source edits, version changes and unmounts, including A → B → A switches. */
export function createMx3TranslationScope() {
  let revision = 0;
  return {
    begin() {
      const current = ++revision;
      return () => revision === current;
    },
    invalidate() { revision += 1; },
  };
}

export interface RunDeviceSnapshot {
  readonly device?: SolverDevice | null;
  readonly confirmed_gpu_model?: string | null;
  readonly confirmed_gpu_uuid?: string | null;
  readonly allocated_gpu_uuid?: string | null;
  readonly gpu_model?: string | null;
  readonly vram_peak_bytes?: number | null;
  readonly requested_solver_spec?: { readonly device?: SolverDevice | null } | null;
  readonly resolved_solver_spec?: {
    readonly device?: SolverDevice | null;
    readonly gpu_model?: string | null;
    readonly gpu_name?: string | null;
  } | null;
}

export interface AttemptDeviceSnapshot {
  readonly device?: SolverDevice | null;
  readonly confirmed_gpu_model?: string | null;
  readonly confirmed_gpu_uuid?: string | null;
  readonly allocated_gpu_uuid?: string | null;
  readonly requested_solver_spec?: { readonly device?: SolverDevice | null } | null;
  readonly resolved_solver_spec?: {
    readonly device?: SolverDevice | null;
    readonly gpu_model?: string | null;
    readonly gpu_name?: string | null;
  } | null;
  readonly telemetry?: {
    readonly vram_peak_bytes?: number | null;
  } | null;
}

export function resolveEffectiveRunDevice(
  run: RunDeviceSnapshot | null | undefined,
  attempt?: AttemptDeviceSnapshot | null,
): { device: "cpu" | "gpu"; gpuLabel: string | null } {
  const resolvedSpec = attempt?.resolved_solver_spec ?? run?.resolved_solver_spec ?? null;
  const requestedSpec = attempt?.requested_solver_spec ?? run?.requested_solver_spec ?? null;
  const explicitDevice =
    resolvedSpec?.device ??
    attempt?.device ??
    run?.device ??
    requestedSpec?.device ??
    null;
  const vramPeakBytes = attempt?.telemetry?.vram_peak_bytes ?? run?.vram_peak_bytes ?? 0;
  const hasGpuEvidence = Boolean(
    attempt?.confirmed_gpu_model ||
      run?.confirmed_gpu_model ||
      attempt?.confirmed_gpu_uuid ||
      attempt?.allocated_gpu_uuid ||
      run?.confirmed_gpu_uuid ||
      run?.allocated_gpu_uuid,
  );
  const device: "cpu" | "gpu" =
    explicitDevice === "cpu" || explicitDevice === "gpu"
      ? explicitDevice
      : (vramPeakBytes ?? 0) > 0 || hasGpuEvidence
        ? "gpu"
        : "cpu";

  if (device === "cpu") {
    return { device: "cpu", gpuLabel: null };
  }

  for (const candidate of [
    attempt?.confirmed_gpu_model,
    run?.confirmed_gpu_model,
    resolvedSpec?.gpu_model,
    resolvedSpec?.gpu_name,
    run?.gpu_model,
  ]) {
    const trimmed = typeof candidate === "string" ? candidate.trim() : "";
    if (trimmed && !/^(?:GPU-|MIG-)/i.test(trimmed)) {
      return { device: "gpu", gpuLabel: trimmed };
    }
  }
  return { device: "gpu", gpuLabel: null };
}

export function resolveChannelDisplayDevice(ch: {
  readonly device?: SolverDevice | null;
  readonly requested_device?: SolverDevice | null;
  readonly gpu_model?: string | null;
  readonly gpu_uuid?: string | null;
  readonly vram_peak_bytes?: number | null;
}): { device: SolverDevice | null; gpuLabel: string | null } {
  if (ch.device === "cpu") {
    return { device: "cpu", gpuLabel: null };
  }
  if (ch.device === "gpu") {
    const resolved = resolveEffectiveRunDevice(
      {
        device: "gpu",
        confirmed_gpu_model: ch.gpu_model,
        confirmed_gpu_uuid: ch.gpu_uuid,
      },
      {
        telemetry: { vram_peak_bytes: ch.vram_peak_bytes },
        confirmed_gpu_model: ch.gpu_model,
        confirmed_gpu_uuid: ch.gpu_uuid,
      },
    );
    return { device: "gpu", gpuLabel: resolved.gpuLabel };
  }
  const hasConfirmedGpuIdentity = Boolean(ch.gpu_model?.trim() || ch.gpu_uuid?.trim());
  if (!hasConfirmedGpuIdentity) {
    return { device: null, gpuLabel: null };
  }
  const resolved = resolveEffectiveRunDevice(
    {
      device: null,
      resolved_solver_spec: ch.gpu_model ? { gpu_model: ch.gpu_model } : null,
      confirmed_gpu_model: ch.gpu_model,
      confirmed_gpu_uuid: ch.gpu_uuid,
    },
    {
      telemetry: { vram_peak_bytes: ch.vram_peak_bytes },
      confirmed_gpu_model: ch.gpu_model,
      confirmed_gpu_uuid: ch.gpu_uuid,
    },
  );
  return { device: resolved.device, gpuLabel: resolved.gpuLabel };
}

export function formatCheckoutGroupBadge(groupKey: string | null | undefined): string {
  const clean = (groupKey ?? "").trim().replace(/\.+$/, "");
  if (!clean) return "—";
  if (/^run:/i.test(clean)) {
    const runId = clean.replace(/^(?:run:)+/i, "").trim();
    if (!runId) return "—";
    return runId.length > 14 ? `${runId.slice(0, 14)}…` : runId;
  }
  return clean.slice(0, 8);
}
