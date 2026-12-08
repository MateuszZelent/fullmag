import type {
  CampaignDagEdgeRecord,
  CampaignDagNodeRecord,
  ExecutionStatusKind,
  FidelityStatusKind,
  PhysicsVerdictKind,
  ScenarioRecord,
  SolverEngineKind,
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
      label: "FEM GPU FP64 (Poisson-Robin + Airbox)",
      enabled: false,
      spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        fem_airbox: {
          padding_factor: 3.0,
          boundary: "poisson_robin",
          hmax_nm: 8.0,
          hmin_nm: 2.0,
          growth_rate: 1.35,
        },
        integrator: "rk4",
      },
    },
    {
      variant_id: "fem-cpu-robin",
      label: "FEM CPU FP64 (Poisson-Robin + Airbox)",
      enabled: false,
      spec: {
        engine: "fullmag",
        discretization: "fem",
        device: "cpu",
        precision: "double",
        execution_mode: "strict",
        fem_demag: "poisson_robin",
        fem_airbox: {
          padding_factor: 3.0,
          boundary: "poisson_robin",
          hmax_nm: 8.0,
          hmin_nm: 2.0,
          growth_rate: 1.35,
        },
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
  const NODE_W = 196;
  const NODE_H = 74;
  const COL_GAP = 64;
  const ROW_GAP = 26;
  const PAD_X = 28;
  const PAD_Y = 28;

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
