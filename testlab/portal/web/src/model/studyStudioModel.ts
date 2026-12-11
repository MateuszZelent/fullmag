import type {
  CampaignDagNodeRecord,
  ComparisonCampaignRecord,
  LabRunRecord,
  ScenarioDetailRecord,
  ScenarioRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import type { ScenarioCardSubTab } from "../components/ScenarioCard";
import type { StudyLiveScriptDraft } from "./studyDefinitionDraft";

function isPhysicalStudyScenario(scenario: ScenarioRecord): boolean {
  if (scenario.mode !== "solver_headless") return false;
  return (
    scenario.execution_adapter === "fullmag_solver" ||
    scenario.execution_adapter === "mumax3_oracle" ||
    Boolean(scenario.source_kind) ||
    scenario.test_level === "physics_validation"
  );
}

export type StudyLeftToolId = "tree" | "files" | "campaigns" | "catalog";

export type StudyRightToolId = "details" | "revision" | "versions" | "contract" | "telemetry";

export type StudyDefinitionSectionMode = "all" | "scripts" | "oracle" | "criteria";

export type StudyNodeFocus =
  | { readonly kind: "source_mx3" }
  | { readonly kind: "script_base" }
  | { readonly kind: "script_fdm" }
  | { readonly kind: "script_fem" }
  | { readonly kind: "file"; readonly path: string }
  | { readonly kind: "oracle" }
  | { readonly kind: "criteria" }
  | { readonly kind: "variants" }
  | { readonly kind: "dag"; readonly nodeId?: string | null }
  | { readonly kind: "results"; readonly subView?: "trajectories" | "convergence" }
  | { readonly kind: "history" }
  | { readonly kind: "overview" }
  | { readonly kind: "assertions" }
  | { readonly kind: "yaml" };

export interface StudyTreeItem {
  readonly id: string;
  readonly label: string;
  readonly sublabel?: string;
  readonly badge?: string;
  readonly badgeTone?: "default" | "ok" | "warn" | "danger" | "solver" | "ui";
  readonly statusDot?: "ok" | "warn" | "danger" | "running" | "queued" | "muted";
  readonly dirty?: boolean;
  readonly focus: StudyNodeFocus;
  readonly icon:
    | "mx3"
    | "python"
    | "fdm"
    | "fem"
    | "file"
    | "oracle"
    | "criteria"
    | "variants"
    | "dag"
    | "dag-node"
    | "results"
    | "convergence"
    | "history"
    | "overview"
    | "assertions"
    | "yaml";
  readonly indent?: boolean;
}

export interface StudyTreeGroup {
  readonly id: string;
  readonly label: string;
  readonly items: readonly StudyTreeItem[];
}

export function formatPolishCount(
  count: number,
  forms: readonly [singular: string, few: string, many: string],
): string {
  const abs = Math.abs(Math.trunc(count));
  const mod10 = abs % 10;
  const mod100 = abs % 100;
  if (abs === 1) return `${count} ${forms[0]}`;
  if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) {
    return `${count} ${forms[1]}`;
  }
  return `${count} ${forms[2]}`;
}

/**
 * Normalizes worker IDs such as "runner-solver-runner-solver-orion" into
 * "runner-solver-orion" for cleaner UI display while keeping raw IDs in tooltips.
 */
export function formatWorkerDisplayName(workerId: string | null | undefined): string {
  if (!workerId) return "oczekuje";
  const trimmed = workerId.trim();
  if (!trimmed) return "oczekuje";
  return trimmed
    .replace(/^(runner-solver-)+/, "runner-solver-")
    .replace(/^(runner-ui-)+/, "runner-ui-");
}

/**
 * Formats an observable unit for inline display without appending a stray "1"
 * for dimensionless scalar ratios/magnetizations.
 */
export function formatObservableUnitSuffix(unit: string | null | undefined): string {
  const clean = (unit ?? "").trim();
  if (!clean || clean === "1") return "";
  return ` ${clean}`;
}

export function isSameStudyFocus(a: StudyNodeFocus, b: StudyNodeFocus): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "file" && b.kind === "file") return a.path === b.path;
  if (a.kind === "dag" && b.kind === "dag") {
    return (a.nodeId ?? null) === (b.nodeId ?? null);
  }
  if (a.kind === "results" && b.kind === "results") {
    return (a.subView ?? "trajectories") === (b.subView ?? "trajectories");
  }
  return true;
}

export function mapStudyFocusToSubTab(
  focus: StudyNodeFocus,
  isPhysical: boolean,
): ScenarioCardSubTab {
  switch (focus.kind) {
    case "source_mx3":
    case "script_base":
    case "script_fdm":
    case "script_fem":
    case "file":
    case "oracle":
    case "criteria":
      return "definition";
    case "variants":
      return isPhysical ? "variants" : "overview";
    case "dag":
      return isPhysical ? "dag" : "overview";
    case "results":
      return isPhysical ? "results" : "overview";
    case "history":
      return "history";
    case "assertions":
      return isPhysical ? "definition" : "assertions";
    case "yaml":
      return isPhysical ? "definition" : "yaml";
    case "overview":
    default:
      return isPhysical ? "definition" : "overview";
  }
}

export function defaultStudyFocusForSubTab(
  subTab: ScenarioCardSubTab,
  isPhysical: boolean,
  hasMx3: boolean,
): StudyNodeFocus {
  if (!isPhysical) {
    switch (subTab) {
      case "history":
        return { kind: "history" };
      case "definition":
        return { kind: "script_base" };
      case "assertions":
        return { kind: "assertions" };
      case "yaml":
        return { kind: "yaml" };
      default:
        return { kind: "overview" };
    }
  }
  switch (subTab) {
    case "variants":
      return { kind: "variants" };
    case "dag":
      return { kind: "dag", nodeId: null };
    case "results":
      return { kind: "results", subView: "trajectories" };
    case "history":
      return { kind: "history" };
    case "definition":
    default:
      return hasMx3 ? { kind: "source_mx3" } : { kind: "script_base" };
  }
}

export function studyFocusTitle(focus: StudyNodeFocus, entrypoint = "scenario.py"): string {
  switch (focus.kind) {
    case "source_mx3":
      return "MuMax3 (.mx3) ↔ Fullmag";
    case "script_base":
      return `Skrypt bazowy (${entrypoint})`;
    case "script_fdm":
      return "Wariant Fullmag FDM";
    case "script_fem":
      return "Wariant Fullmag FEM (automesh)";
    case "file":
      return focus.path;
    case "oracle":
      return "Wzorzec MuMax3 Oracle (OVF)";
    case "criteria":
      return "Kryteria i tolerancje";
    case "variants":
      return "Warianty FDM / FEM i kampania";
    case "dag":
      return focus.nodeId ? "Węzeł grafu kampanii" : "Graf sweepów i postęp";
    case "results":
      return focus.subView === "convergence"
        ? "Zbieżność (Δt / h)"
        : "Wyniki, przebiegi i parytet";
    case "history":
      return "Historia i regresje (A/B)";
    case "assertions":
      return "Kroki i asercje";
    case "yaml":
      return "Manifest testlab/v1 (YAML)";
    case "overview":
      return "Przegląd scenariusza";
  }
}

export function studyFocusToDefinitionSection(
  focus: StudyNodeFocus,
): StudyDefinitionSectionMode {
  switch (focus.kind) {
    case "oracle":
      return "oracle";
    case "criteria":
      return "criteria";
    case "source_mx3":
    case "script_base":
    case "script_fdm":
    case "script_fem":
    case "file":
      return "scripts";
    default:
      return "all";
  }
}

function dagNodeStatusDot(
  node: CampaignDagNodeRecord,
): "ok" | "warn" | "danger" | "running" | "queued" | "muted" {
  if (node.execution_status === "unsupported_combination" || node.status === "cancelled") {
    return "muted";
  }
  if (
    node.fidelity_status === "diverged" ||
    node.status === "failed" ||
    node.physics_verdict === "failed" ||
    node.physics_verdict === "blocked_by_fidelity"
  ) {
    return "danger";
  }
  if (node.status === "running") return "running";
  if (node.physics_verdict === "incomplete" || node.fidelity_status === "warning") {
    return "warn";
  }
  if (node.status === "completed" || node.physics_verdict === "passed") return "ok";
  return "queued";
}

export interface BuildStudyTreeParams {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly activeCampaign?: ComparisonCampaignRecord | null;
  readonly recentRuns?: readonly LabRunRecord[];
  readonly oracleStatus?: "ready" | "running" | "missing" | null;
}

export function buildStudyTreeGroups(params: BuildStudyTreeParams): readonly StudyTreeGroup[] {
  const { scenario, version, liveDraft, activeCampaign, recentRuns = [], oracleStatus } = params;
  const isPhysical = isPhysicalStudyScenario(scenario);
  const pkgFiles = version.package_files ?? [];
  const draftMatches = liveDraft?.versionId === version.version_id;
  const hasMx3 =
    version.source_kind === "mx3" ||
    pkgFiles.includes("reference.mx3") ||
    Boolean(draftMatches && liveDraft?.mx3Source && liveDraft.mx3Source.trim().length > 0);
  const dirtyFiles = draftMatches ? liveDraft?.dirtyFiles ?? {} : {};
  const assertionsCount = draftMatches
    ? liveDraft?.assertionRows.length ?? version.manifest.assertions.length
    : version.manifest.assertions.length;
  const assertionsDirty = Boolean(draftMatches && liveDraft?.assertionsDirty);
  const enabledVariants = (version.default_variants ?? []).filter((v) => v.enabled);
  const hasSavedFem = (version.default_variants ?? []).some(
    (v) => v.spec.discretization === "fem",
  );
  const hasSavedFdm = (version.default_variants ?? []).some(
    (v) => (v.spec.discretization ?? "fdm") === "fdm",
  );

  if (!isPhysical) {
    return [
      {
        id: "scenario-core",
        label: "Scenariusz",
        items: [
          {
            id: "overview",
            label: "Przegląd",
            sublabel: version.version_id,
            icon: "overview",
            focus: { kind: "overview" },
          },
          {
            id: "script_base",
            label: "Skrypty i pliki",
            sublabel: version.entrypoint,
            badge: pkgFiles.length > 0 ? String(pkgFiles.length) : undefined,
            icon: "python",
            focus: { kind: "script_base" },
          },
          {
            id: "assertions",
            label: "Kroki i asercje",
            badge: `${version.manifest.steps.length}/${version.manifest.assertions.length}`,
            icon: "assertions",
            focus: { kind: "assertions" },
          },
          {
            id: "yaml",
            label: "Manifest YAML",
            sublabel: "scenario.yaml",
            icon: "yaml",
            focus: { kind: "yaml" },
          },
        ],
      },
      {
        id: "scenario-runs",
        label: "Wyniki i historia",
        items: [
          {
            id: "history",
            label: "Historia i regresje",
            badge: recentRuns.length > 0 ? String(recentRuns.length) : undefined,
            icon: "history",
            focus: { kind: "history" },
          },
        ],
      },
    ];
  }

  const scriptItems: StudyTreeItem[] = [];
  if (hasMx3) {
    scriptItems.push({
      id: "source_mx3",
      label: "Skrypt MuMax3 (.mx3)",
      sublabel: "reference.mx3",
      badge: dirtyFiles["reference.mx3"] ? "zmien." : "MX3",
      badgeTone: dirtyFiles["reference.mx3"] ? "warn" : "solver",
      dirty: Boolean(dirtyFiles["reference.mx3"]),
      icon: "mx3",
      focus: { kind: "source_mx3" },
    });
  }
  scriptItems.push({
    id: "script_base",
    label: hasMx3 ? "Fullmag FDM (translacja)" : "Skrypt bazowy Fullmag",
    sublabel: version.entrypoint,
    badge: dirtyFiles[version.entrypoint] ? "zmien." : hasSavedFdm ? "FDM" : "PY",
    badgeTone: dirtyFiles[version.entrypoint] ? "warn" : "default",
    dirty: Boolean(dirtyFiles[version.entrypoint]),
    icon: hasMx3 ? "fdm" : "python",
    focus: hasMx3 ? { kind: "script_fdm" } : { kind: "script_base" },
  });
  if (version.entrypoint.endsWith(".py")) {
    scriptItems.push({
      id: "script_fem",
      label: "Alternatywa FEM (automesh)",
      sublabel: "variants/fem.py",
      badge: hasSavedFem ? "FEM" : "podgląd",
      badgeTone: "ui",
      icon: "fem",
      focus: { kind: "script_fem" },
    });
  }

  const refItems: StudyTreeItem[] = [];
  if (hasMx3) {
    const oracleBadge =
      oracleStatus === "running"
        ? "w toku"
        : oracleStatus === "ready"
          ? "OVF OK"
          : "kalibruj";
    const oracleTone =
      oracleStatus === "running"
        ? "warn"
        : oracleStatus === "ready"
          ? "ok"
          : "default";
    refItems.push({
      id: "oracle",
      label: "MuMax3 Oracle (OVF)",
      sublabel: "Wyznacz wartości końcowe",
      badge: oracleBadge,
      badgeTone: oracleTone,
      statusDot:
        oracleStatus === "running"
          ? "running"
          : oracleStatus === "ready"
            ? "ok"
            : "muted",
      icon: "oracle",
      focus: { kind: "oracle" },
    });
  }
  refItems.push({
    id: "criteria",
    label: "Kryteria i tolerancje",
    sublabel: "Wzorce, atol / rtol, dry-run",
    badge: String(assertionsCount),
    badgeTone: assertionsDirty ? "warn" : "default",
    dirty: assertionsDirty,
    icon: "criteria",
    focus: { kind: "criteria" },
  });

  const campaignNodeItems: StudyTreeItem[] = [];
  if (activeCampaign) {
    const runNodes = activeCampaign.nodes.filter(
      (n) => n.kind === "oracle" || n.kind === "variant_run",
    );
    for (const node of runNodes) {
      const dot = dagNodeStatusDot(node);
      campaignNodeItems.push({
        id: `dag-node-${node.node_id}`,
        label: node.title,
        sublabel:
          node.primary_metric_value !== null
            ? `${node.primary_metric_label} = ${node.primary_metric_value.toPrecision(4)}${formatObservableUnitSuffix(node.primary_metric_unit)}`
            : node.subtitle,
        statusDot: dot,
        icon: "dag-node",
        focus: { kind: "dag", nodeId: node.node_id },
        indent: true,
      });
    }
  }

  const exSummary = activeCampaign?.execution_summary;
  const dagBadge = exSummary
    ? `${exSummary.completed}/${exSummary.total}`
    : undefined;
  const dagTone =
    !exSummary
      ? "default"
      : exSummary.failed > 0
        ? "danger"
        : exSummary.running > 0 || exSummary.queued > 0
          ? "warn"
          : exSummary.completed > 0
            ? "ok"
            : "default";

  return [
    {
      id: "sources",
      label: "1. Źródło i alternatywy",
      items: scriptItems,
    },
    {
      id: "reference",
      label: "2. Wzorzec i kryteria",
      items: refItems,
    },
    {
      id: "variants",
      label: "3. Warianty i uruchomienie",
      items: [
        {
          id: "variants",
          label: "Macierz FDM / FEM & Sweep",
          sublabel:
            enabledVariants.length > 0
              ? `${formatPolishCount(enabledVariants.length, ["wariant", "warianty", "wariantów"])} aktyw.`
              : "Skonfiguruj i uruchom",
          badge: enabledVariants.length > 0 ? String(enabledVariants.length) : undefined,
          badgeTone: "solver",
          icon: "variants",
          focus: { kind: "variants" },
        },
      ],
    },
    {
      id: "measurements",
      label: "4. Pomiary i wyniki",
      items: [
        {
          id: "dag",
          label: "Graf i postęp kampanii",
          sublabel: activeCampaign ? activeCampaign.title : "Brak aktywnej kampanii",
          badge: dagBadge,
          badgeTone: dagTone,
          icon: "dag",
          focus: { kind: "dag", nodeId: null },
        },
        ...campaignNodeItems,
        {
          id: "results",
          label: "Przebiegi i parytet",
          sublabel: "Trajektorie, rezydua, tabela",
          icon: "results",
          focus: { kind: "results", subView: "trajectories" },
        },
        {
          id: "convergence",
          label: "Zbieżność (Δt / h)",
          sublabel: "Wykresy log-log i rząd p",
          icon: "convergence",
          focus: { kind: "results", subView: "convergence" },
        },
        {
          id: "history",
          label: "Historia i regresje (A/B)",
          badge: recentRuns.length > 0 ? String(recentRuns.length) : undefined,
          icon: "history",
          focus: { kind: "history" },
        },
      ],
    },
  ];
}
