import type {
  EvidenceTier,
  ExecutionLane,
  ProductArea,
  QualificationStatus,
  RegressionMatrixRow,
  ProvisionerCheckoutInfo,
  ScenarioFreshnessRecord,
  ScenarioFreshnessStatus,
  ScenarioHistoryItem,
  ScenarioRecord,
  TargetRefKind,
  TestLevel,
  Verdict,
} from "@testlab/contracts";

export const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;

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

export function buildGitHubOAuthStartHref(returnToPathAndQuery: string): string {
  const trimmed = returnToPathAndQuery.trim();
  if (!trimmed || trimmed === "/" || !trimmed.startsWith("/") || trimmed.startsWith("//")) {
    return "/api/auth/github/start";
  }
  return `/api/auth/github/start?return_to=${encodeURIComponent(trimmed)}`;
}

export interface ParseNumericDraftOptions {
  readonly min?: number;
  readonly max?: number;
  readonly integer?: boolean;
}

export function parseNumericDraft(
  raw: string,
  options?: ParseNumericDraftOptions,
): number | null {
  const normalized = raw.trim().replace(",", ".");
  if (!normalized) return null;
  const parsed = Number(normalized);
  if (!Number.isFinite(parsed)) return null;
  if (options?.integer && !Number.isInteger(parsed)) return null;
  if (options?.min !== undefined && parsed < options.min) return null;
  if (options?.max !== undefined && parsed > options.max) return null;
  return parsed;
}

export interface TargetRevisionSelection {
  readonly kind: TargetRefKind;
  readonly refName: string;
  readonly commitSha: string;
  readonly nodeId: string;
  readonly checkoutId: string;
  readonly requestedLane: ExecutionLane | "";
  readonly forceRerun: boolean;
}

export function createDefaultTargetRevision(): TargetRevisionSelection {
  return {
    kind: "latest_remote_master",
    refName: "master",
    commitSha: "",
    nodeId: "",
    checkoutId: "master",
    requestedLane: "",
    forceRerun: false,
  };
}

export function isValidCommitSha(value: string): boolean {
  return COMMIT_SHA_RE.test(value.trim());
}

export interface TargetRevisionApiFields {
  readonly target_ref_kind: TargetRefKind;
  readonly target_ref: string | null;
  readonly target_commit: string | null;
  readonly target_checkout: string | null;
  readonly target_node_id: string | null;
  readonly target_dirty: boolean;
  readonly requested_lane: ExecutionLane | null;
  readonly force_rerun: boolean;
}

export function qualificationLabel(status: QualificationStatus): string {
  switch (status) {
    case "qualified":
      return "Zakwalifikowana";
    case "pending_verification":
      return "Do weryfikacji";
    case "rejected":
      return "Odrzucona";
    default:
      return "Szkic";
  }
}

export function formatCompactRevisionLabel(
  rev: TargetRevisionSelection | undefined,
  masterSha?: string | null,
): string {
  if (!rev || rev.kind === "latest_remote_master") {
    const sha = masterSha?.slice(0, 8);
    return sha ? `origin/master@${sha}` : "origin/master";
  }
  if (rev.kind === "branch") {
    return rev.refName.trim() || "Brak gałęzi";
  }
  if (rev.kind === "commit_sha") {
    return rev.commitSha ? `SHA ${rev.commitSha.trim().slice(0, 8)}` : "SHA (brak)";
  }
  return [rev.nodeId, rev.checkoutId].filter(Boolean).join(" · ") || "Kopia robocza";
}

export function targetRevisionIssue(selection: TargetRevisionSelection, checkouts: readonly ProvisionerCheckoutInfo[]) {
  if (selection.kind === "commit_sha" && !isValidCommitSha(selection.commitSha)) {
    return "Wskaż pełny identyfikator commita (40 znaków).";
  }
  if (selection.kind === "branch" && !selection.refName.trim()) {
    return "Wpisz nazwę gałęzi albo wybierz ją z listy.";
  }
  if (selection.kind === "worktree" && !checkouts.some(c =>
    c.checkout_id === selection.checkoutId && (c.node_id ?? "") === selection.nodeId)) {
    return "Wybrana kopia robocza jest niedostępna. Sprawdź stację i źródła w ustawieniach celu.";
  }
  return null;
}

export function buildTargetRevisionPayload(
  selection: TargetRevisionSelection,
  checkouts: readonly ProvisionerCheckoutInfo[] = [],
): TargetRevisionApiFields {
  const lane: ExecutionLane | null = selection.requestedLane || null;
  if (selection.kind === "latest_remote_master") {
    return {
      target_ref_kind: "latest_remote_master",
      target_ref: "master",
      target_commit: null,
      target_checkout: "master",
      target_node_id: null,
      target_dirty: false,
      requested_lane: lane,
      force_rerun: selection.forceRerun,
    };
  }
  if (selection.kind === "branch") {
    const trimmedRef = selection.refName.trim() || "master";
    return {
      target_ref_kind: "branch",
      target_ref: trimmedRef,
      target_commit: null,
      target_checkout: trimmedRef,
      target_node_id: null,
      target_dirty: false,
      requested_lane: lane,
      force_rerun: selection.forceRerun,
    };
  }
  if (selection.kind === "commit_sha") {
    const sha = selection.commitSha.trim().toLowerCase();
    return {
      target_ref_kind: "commit_sha",
      target_ref: null,
      target_commit: sha || null,
      target_checkout: null,
      target_node_id: null,
      target_dirty: false,
      requested_lane: lane,
      force_rerun: selection.forceRerun,
    };
  }

  // worktree mode pinned to specific workstation node_id + checkout_id
  const matchedCheckout = checkouts.find(
    (c) =>
      c.checkout_id === selection.checkoutId &&
      (c.node_id ?? "") === selection.nodeId,
  );
  return {
    target_ref_kind: "worktree",
    target_ref: matchedCheckout?.branch ?? null,
    target_commit: matchedCheckout?.commit_sha ?? null,
    target_checkout: selection.checkoutId || matchedCheckout?.checkout_id || "master",
    target_node_id: selection.nodeId || matchedCheckout?.node_id || null,
    target_dirty: Boolean(matchedCheckout?.dirty),
    requested_lane: lane,
    force_rerun: selection.forceRerun,
  };
}

export interface FreshnessVisualMeta {
  readonly status: ScenarioFreshnessStatus;
  readonly label: string;
  readonly shortLabel: string;
  readonly tone: "ok" | "warn" | "danger" | "muted";
  readonly urgent: boolean;
}

export function getFreshnessVisualMeta(
  freshness: ScenarioFreshnessRecord | null | undefined,
): FreshnessVisualMeta {
  const status: ScenarioFreshnessStatus = freshness?.status ?? "never_run";
  switch (status) {
    case "current":
      return {
        status,
        label: "Aktualny",
        shortLabel: "Aktualny",
        tone: "ok",
        urgent: false,
      };
    case "stale_unrelated": {
      const behind = freshness?.commits_behind;
      return {
        status,
        label:
          behind !== null && behind !== undefined && behind > 0
            ? `Poza obszarem (+${behind})`
            : "Poza obszarem",
        shortLabel:
          behind !== null && behind !== undefined && behind > 0 ? `Poza · +${behind}` : "Poza obszarem",
        tone: "warn",
        urgent: false,
      };
    }
    case "needs_rerun": {
      const count = freshness?.impacting_files.length ?? 0;
      return {
        status,
        label:
          count > 0
            ? `Wymaga powtórzenia (${formatPolishCount(count, ["plik", "pliki", "plików"])})`
            : freshness?.scenario_version_changed
              ? "Wymaga powtórzenia (nowa wersja)"
              : "Wymaga powtórzenia",
        shortLabel: "Wymaga powtórzenia",
        tone: "danger",
        urgent: true,
      };
    }
    case "unknown":
      return {
        status,
        label: "Brak diffu",
        shortLabel: "Brak diffu",
        tone: "muted",
        urgent: false,
      };
    case "never_run":
    default:
      return {
        status: "never_run",
        label: "Nieprzetestowany",
        shortLabel: "Brak testu",
        tone: "muted",
        urgent: false,
      };
  }
}

export interface FreshnessSummaryCounts {
  readonly total: number;
  readonly current: number;
  readonly stale_unrelated: number;
  readonly needs_rerun: number;
  readonly never_run: number;
  readonly unknown: number;
}

export function summarizeFreshnessCounts(
  scenarios: readonly ScenarioRecord[],
): FreshnessSummaryCounts {
  let current = 0;
  let stale_unrelated = 0;
  let needs_rerun = 0;
  let never_run = 0;
  let unknown = 0;

  for (const sc of scenarios) {
    const status = sc.freshness?.status ?? "never_run";
    if (status === "current") current += 1;
    else if (status === "stale_unrelated") stale_unrelated += 1;
    else if (status === "needs_rerun") needs_rerun += 1;
    else if (status === "unknown") unknown += 1;
    else never_run += 1;
  }

  return {
    total: scenarios.length,
    current,
    stale_unrelated,
    needs_rerun,
    never_run,
    unknown,
  };
}

export function matrixSummaryFromCatalog(counts: FreshnessSummaryCounts | null) {
  return counts && {
    total_scenarios: counts.total,
    current_count: counts.current,
    needs_rerun_count: counts.needs_rerun,
    stale_unrelated_count: counts.stale_unrelated,
    never_run_count: counts.never_run,
    unknown_count: counts.unknown,
  };
}

export function selectMatrixReruns(rows: readonly RegressionMatrixRow[], includeNeverRun: boolean): string[] {
  return rows
    .filter(row => row.freshness?.status === "needs_rerun" ||
      (includeNeverRun && row.freshness?.status === "never_run"))
    .map(row => row.scenario_id);
}

export interface ScenarioV2Filter {
  readonly mode?: "solver_headless" | "ui" | "all";
  readonly q?: string;
  readonly testLevel?: TestLevel | "";
  readonly productArea?: ProductArea | "";
  readonly purpose?: string;
  readonly onlyImpacted?: boolean;
}

export function normalizeSearch(text: string) {
  return text.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "").replaceAll("ł", "l").trim();
}

export function searchTerms(query: string) {
  const tokens = normalizeSearch(query).split(/\s+/).filter(Boolean);
  return (fields: string) => {
    if (!tokens.length) return true;
    const value = normalizeSearch(fields);
    return tokens.every(token => value.includes(token));
  };
}

export function filterScenariosV2(
  scenarios: readonly ScenarioRecord[],
  filter: ScenarioV2Filter,
): ScenarioRecord[] {
  const matches = searchTerms(filter.q ?? "");
  return scenarios.filter((s) => {
    if (filter.mode && filter.mode !== "all" && s.mode !== filter.mode) return false;
    if (filter.testLevel && s.test_level !== filter.testLevel) return false;
    if (filter.productArea && s.product_area !== filter.productArea) return false;
    if (filter.purpose && !(s.purposes ?? []).includes(filter.purpose)) return false;
    if (filter.onlyImpacted && s.freshness?.status !== "needs_rerun") return false;
    return matches([s.scenario_id, s.title, s.goal, s.product_area, productAreaLabel(s.product_area),
      s.test_level, testLevelLabel(s.test_level), s.study_family, s.source_kind].join(" "));
  });
}

export type HistorySortKey =
  | "created_at"
  | "commit"
  | "lane"
  | "version"
  | "source"
  | "verdict"
  | "duration_ms";

export type SortDirection = "asc" | "desc";

const VERDICT_ORDER: Record<string, number> = {
  failed: 1,
  infra_error: 2,
  timed_out: 3,
  incomplete: 4,
  cancelled: 5,
  passed: 6,
  pending: 7,
};

const plCollator = new Intl.Collator("pl", { numeric: true, sensitivity: "base" });

function parseUtcMs(iso: string | null | undefined): number {
  if (!iso) return 0;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : 0;
}

export function sortScenarioHistory(
  items: readonly ScenarioHistoryItem[],
  sortKey: HistorySortKey,
  direction: SortDirection,
): ScenarioHistoryItem[] {
  const factor = direction === "asc" ? 1 : -1;
  return [...items].sort((a, b) => {
    let cmp = 0;
    switch (sortKey) {
      case "created_at":
        cmp = parseUtcMs(a.created_at) - parseUtcMs(b.created_at);
        break;
      case "commit":
        cmp = plCollator.compare(
          a.executed_commit_sha ?? a.requested_commit_sha ?? "",
          b.executed_commit_sha ?? b.requested_commit_sha ?? "",
        );
        break;
      case "lane":
        cmp = plCollator.compare(
          a.resolved_lane ?? a.requested_lane ?? a.environment_id,
          b.resolved_lane ?? b.requested_lane ?? b.environment_id,
        );
        break;
      case "version":
        cmp = plCollator.compare(a.version_id, b.version_id);
        break;
      case "source":
        cmp = plCollator.compare(
          a.external_source ?? a.trigger_source,
          b.external_source ?? b.trigger_source,
        );
        break;
      case "verdict":
        cmp =
          (VERDICT_ORDER[a.verdict ?? "pending"] ?? 99) -
          (VERDICT_ORDER[b.verdict ?? "pending"] ?? 99);
        break;
      case "duration_ms":
        cmp = (a.duration_ms ?? -1) - (b.duration_ms ?? -1);
        break;
    }
    if (cmp !== 0) return cmp * factor;
    return (parseUtcMs(a.created_at) - parseUtcMs(b.created_at)) * factor;
  });
}

export function testLevelLabel(level: TestLevel | string | null | undefined): string {
  switch (level) {
    case "unit":
      return "Jednostkowy";
    case "contract":
      return "Kontraktowy";
    case "integration":
      return "Integracyjny";
    case "physics_validation":
      return "Fizyka";
    case "ui_e2e":
      return "UI E2E";
    case "performance":
      return "Wydajność";
    default:
      return String(level ?? "—");
  }
}

export function productAreaLabel(area: ProductArea | string | null | undefined): string {
  switch (area) {
    case "fdm":
      return "FDM";
    case "fem":
      return "FEM";
    case "mesh":
      return "Siatki";
    case "control_room":
      return "Control Room";
    case "api":
      return "API / OpenAPI";
    case "python_dsl":
      return "Python DSL";
    case "storage_build":
      return "Storage & Build";
    case "docs_contracts":
      return "Kontrakty";
    case "other":
    default:
      return "Ogólny";
  }
}

export function purposeLabel(purpose: string): string {
  switch (purpose) {
    case "smoke":
      return "Smoke";
    case "pr_gate":
      return "Brama PR";
    case "regression":
      return "Regresja";
    case "scientific_qualification":
      return "Kwalifikacja naukowa";
    case "release_gate":
      return "Brama wydania";
    default:
      return purpose;
  }
}

export function evidenceTierLabel(tier: EvidenceTier | string | null | undefined): string {
  switch (tier) {
    case "source_unit":
      return "Dowód: SHA + przypadki";
    case "runtime_api":
      return "Dowód: build-identity API";
    case "runtime_solver":
      return "Dowód: solver ID + tor CPU/GPU";
    case "legacy_compat":
      return "Tryb zgodności (neutralny)";
    default:
      return String(tier ?? "—");
  }
}

export function laneLabel(lane: ExecutionLane | string | null | undefined): string {
  switch (lane) {
    case "fdm_cpu":
      return "FDM CPU";
    case "fdm_gpu":
      return "FDM GPU";
    case "fem_cpu":
      return "FEM CPU";
    case "fem_gpu":
      return "FEM GPU";
    case "auto":
      return "Auto";
    default:
      return "—";
  }
}

export function verdictLabelPl(verdict: Verdict | null | undefined, status?: string): string {
  switch (verdict) {
    case "passed":
      return "Zaliczony";
    case "failed":
      return "Niezaliczony";
    case "incomplete":
      return "Niekompletny";
    case "timed_out":
      return "Przekroczono czas";
    case "infra_error":
      return "Błąd środowiska";
    case "cancelled":
      return "Anulowano";
    default:
      if (status === "running") return "W trakcie";
      if (status === "queued") return "W kolejce";
      return "Oczekuje";
  }
}

export function shortSha(sha: string | null | undefined): string {
  if (!sha) return "—";
  return sha.slice(0, 8);
}

export function formatUtcDateTime(iso: string | null | undefined): string {
  if (!iso) return "—";
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return iso;
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())} UTC`;
}

export function formatAgeHours(hours: number | null | undefined): string {
  if (hours === null || hours === undefined || !Number.isFinite(hours)) return "—";
  if (hours < 1) return `${Math.max(1, Math.round(hours * 60))} min`;
  if (hours < 48) return `${hours.toFixed(1)} h`;
  const days = hours / 24;
  return `${days.toFixed(1)} dni`;
}

export function formatDurationMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const sec = ms / 1000;
  if (sec < 60) return `${sec.toFixed(1)} s`;
  const mins = Math.floor(sec / 60);
  const rem = Math.round(sec % 60);
  return `${mins}m ${String(rem).padStart(2, "0")}s`;
}
