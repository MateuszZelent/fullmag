import type {
  CommitDiffRecord,
  ProductArea,
  ScenarioFreshnessRecord,
  ScenarioFreshnessStatus,
  Verdict,
} from "@testlab/contracts";

/**
 * Default repository watch-path globs per Fullmag product area.
 * Aligned with `.github/ci-required-paths.json` and Fullmag workspace layout.
 */
export const DEFAULT_WATCH_PATHS_BY_AREA: Record<ProductArea, readonly string[]> = {
  fdm: [
    "crates/fullmag-fdm-*/**",
    "crates/fullmag-engine/**",
    "crates/fullmag-plan/**",
    "crates/fullmag-ir/**",
    "crates/fullmag-runner/**",
    "crates/fullmag-session/**",
    "crates/fullmag-build-info/**",
    "backends/fdm/**",
    "packages/fullmag-py/**",
    "Cargo.toml",
    "Cargo.lock",
  ],
  fem: [
    "crates/fullmag-fem-*/**",
    "crates/fullmag-engine/**",
    "crates/fullmag-plan/**",
    "crates/fullmag-ir/**",
    "crates/fullmag-runner/**",
    "crates/fullmag-session/**",
    "crates/fullmag-build-info/**",
    "backends/fem/**",
    "packages/fullmag-py/**",
    "Cargo.toml",
    "Cargo.lock",
  ],
  mesh: [
    "crates/fullmag-mesh*/**",
    "crates/fullmag-ir/**",
    "crates/fullmag-plan/**",
    "packages/fullmag-py/src/fullmag/meshing/**",
    "backends/fem/**",
    "Cargo.toml",
    "Cargo.lock",
  ],
  control_room: [
    "apps/control-room/**",
    "crates/fullmag-api/**",
    "crates/fullmag-cli/**",
    "crates/fullmag-session/**",
    "crates/fullmag-build-info/**",
    "pnpm-lock.yaml",
    "package.json",
  ],
  api: [
    "crates/fullmag-api/**",
    "crates/fullmag-session/**",
    "crates/fullmag-ir/**",
    "crates/fullmag-plan/**",
    "crates/fullmag-build-info/**",
    "Cargo.toml",
    "Cargo.lock",
  ],
  python_dsl: [
    "packages/fullmag-py/**",
    "crates/fullmag-ir/**",
    "crates/fullmag-plan/**",
  ],
  storage_build: [
    "scripts/fullmag_storage.py",
    "scripts/docker_dev.py",
    "scripts/docker_build_control.py",
    "scripts/docker_volume_dev.py",
    "scripts/setup_docker.py",
    "scripts/worktree_lifecycle.py",
    "scripts/clean-control-room-next.mjs",
    "scripts/ci/**",
    "scripts/test_fullmag_storage.py",
    "scripts/test_windows_storage_preflight.py",
    "scripts/test_docker_*.py",
    "scripts/test_worktree_lifecycle.py",
    "docker/**",
    "justfile",
    ".github/workflows/contract-guard.yml",
    ".github/ci-required-paths.json",
  ],
  docs_contracts: [
    "docs/**",
    "public_docs/**",
    "scripts/check_public_doc*",
    "scripts/public_docs_*",
    "scripts/test_public_docs_*",
    ".github/workflows/documentation*.yml",
  ],
  other: [
    "crates/**",
    "backends/**",
    "apps/**",
    "packages/**",
    "scripts/**",
  ],
};

function normalizeRepoPath(raw: string): string {
  return raw.replace(/\\/g, "/").replace(/^\/+/, "").replace(/\/+$/, "");
}

function escapeRegexChar(ch: string): string {
  return ch.replace(/[.+^${}()|[\]\\]/g, "\\$&");
}

/**
 * Matches a repository-relative file path against a gitignore/GitHub-style glob pattern
 * supporting `**` (any depth including zero directories), `*` (single segment), and `?`.
 */
export function matchesGlobPattern(filePath: string, pattern: string): boolean {
  const pathNorm = normalizeRepoPath(filePath);
  const patNorm = normalizeRepoPath(pattern);
  if (!pathNorm || !patNorm) return false;

  let regexStr = "^";
  let i = 0;
  while (i < patNorm.length) {
    const ch = patNorm[i]!;
    if (ch === "*") {
      if (patNorm[i + 1] === "*") {
        // `/**/` matches zero or more directories; trailing `/**` matches anything below; leading `**/` matches any prefix.
        if (patNorm[i + 2] === "/") {
          regexStr += "(?:.+/)?";
          i += 3;
        } else {
          regexStr += ".*";
          i += 2;
        }
      } else {
        regexStr += "[^/]*";
        i += 1;
      }
    } else if (ch === "?") {
      regexStr += "[^/]";
      i += 1;
    } else {
      regexStr += escapeRegexChar(ch);
      i += 1;
    }
  }
  regexStr += "$";

  return new RegExp(regexStr).test(pathNorm);
}

export function resolveEffectiveWatchPaths(
  productArea: ProductArea,
  customWatchPaths: readonly string[] | null | undefined,
): readonly string[] {
  const cleaned = (customWatchPaths ?? [])
    .map((p) => p.trim())
    .filter((p) => p.length > 0);
  if (cleaned.length > 0) {
    return cleaned;
  }
  return DEFAULT_WATCH_PATHS_BY_AREA[productArea] ?? DEFAULT_WATCH_PATHS_BY_AREA.other;
}

export function findImpactingFiles(
  changedFiles: readonly string[],
  watchPaths: readonly string[],
): string[] {
  const impacted: string[] = [];
  for (const file of changedFiles) {
    if (watchPaths.some((pat) => matchesGlobPattern(file, pat))) {
      impacted.push(file);
    }
  }
  return impacted;
}

export interface EvaluateFreshnessInput {
  readonly scenario_id: string;
  readonly product_area: ProductArea;
  readonly watch_paths?: readonly string[] | null;
  readonly active_version_id: string | null;
  readonly ref_name: string;
  readonly remote_head_sha: string | null;
  readonly remote_head_date: string | null;
  readonly last_verified_run: {
    readonly lab_run_id: string;
    readonly verdict: Verdict | null;
    readonly executed_commit_sha: string | null;
    readonly version_id: string;
    readonly created_at: string;
  } | null;
  readonly commit_diff: CommitDiffRecord | null;
  readonly now_ms?: number;
}

export function evaluateScenarioFreshness(input: EvaluateFreshnessInput): ScenarioFreshnessRecord {
  const watchPaths = resolveEffectiveWatchPaths(input.product_area, input.watch_paths);
  const nowMs = input.now_ms ?? Date.now();

  const lastRun = input.last_verified_run;
  const lastAtMs = lastRun ? Date.parse(lastRun.created_at) : NaN;
  const ageHours =
    Number.isFinite(lastAtMs) ? Math.max(0, Math.round(((nowMs - lastAtMs) / 3_600_000) * 10) / 10) : null;

  const baseFields = {
    scenario_id: input.scenario_id,
    ref_name: input.ref_name,
    remote_head_sha: input.remote_head_sha,
    remote_head_date: input.remote_head_date,
    last_verified_run_id: lastRun?.lab_run_id ?? null,
    last_verified_verdict: lastRun?.verdict ?? null,
    last_verified_sha: lastRun?.executed_commit_sha ?? null,
    last_verified_at: lastRun?.created_at ?? null,
    last_verified_version_id: lastRun?.version_id ?? null,
    active_version_id: input.active_version_id,
    age_hours: ageHours,
    watch_paths: watchPaths,
  };

  if (!lastRun || !lastRun.executed_commit_sha) {
    return {
      ...baseFields,
      status: "never_run",
      scenario_version_changed: false,
      commits_behind: null,
      impacting_files: [],
      unrelated_files_count: 0,
      reason: `Brak czystego, zweryfikowanego uruchomienia dla gałęzi ${input.ref_name}.`,
    };
  }

  const versionChanged =
    Boolean(input.active_version_id) && lastRun.version_id !== input.active_version_id;
  if (versionChanged) {
    return {
      ...baseFields,
      status: "needs_rerun",
      scenario_version_changed: true,
      commits_behind: input.commit_diff?.ahead_by ?? null,
      impacting_files: [],
      unrelated_files_count: 0,
      reason: `Definicja scenariusza zmieniła się (${lastRun.version_id} → ${input.active_version_id}). Wymaga bezpośredniego powtórzenia.`,
    };
  }

  if (!input.remote_head_sha) {
    return {
      ...baseFields,
      status: "unknown",
      scenario_version_changed: false,
      commits_behind: null,
      impacting_files: [],
      unrelated_files_count: 0,
      reason: `Brak zsynchronizowanego remote HEAD dla ${input.ref_name} — uruchom synchronizację remote.`,
    };
  }

  const lastSha = lastRun.executed_commit_sha.trim().toLowerCase();
  const headSha = input.remote_head_sha.trim().toLowerCase();
  if (lastSha === headSha) {
    return {
      ...baseFields,
      status: "current",
      scenario_version_changed: false,
      commits_behind: 0,
      impacting_files: [],
      unrelated_files_count: 0,
      reason: `Aktualny — zweryfikowany na bieżącym ${input.ref_name} (${headSha.slice(0, 8)}).`,
    };
  }

  const diff = input.commit_diff;
  if (!diff || diff.status === "unknown") {
    return {
      ...baseFields,
      status: "unknown",
      scenario_version_changed: false,
      commits_behind: diff ? diff.ahead_by : null,
      impacting_files: [],
      unrelated_files_count: 0,
      reason: `Remote ${input.ref_name} (${headSha.slice(0, 8)}) różni się od testowanego ${lastSha.slice(0, 8)}, lecz brak listy zmienionych plików.`,
    };
  }

  const impactingFiles = findImpactingFiles(diff.changed_files, watchPaths);
  const unrelatedCount = Math.max(0, diff.changed_files.length - impactingFiles.length);
  const commitsBehind = diff.ahead_by > 0 ? diff.ahead_by : diff.status === "diverged" ? diff.ahead_by : 0;

  if (impactingFiles.length > 0) {
    const sample = impactingFiles.slice(0, 3).join(", ");
    const suffix = impactingFiles.length > 3 ? ` (+${impactingFiles.length - 3} więcej)` : "";
    const status: ScenarioFreshnessStatus = "needs_rerun";
    return {
      ...baseFields,
      status,
      scenario_version_changed: false,
      commits_behind: commitsBehind,
      impacting_files: impactingFiles,
      unrelated_files_count: unrelatedCount,
      reason: `Wymaga powtórzenia: zmieniono ${impactingFiles.length} plik(ów) bezpośrednio objętych testem (${sample}${suffix}).`,
    };
  }

  return {
    ...baseFields,
    status: "stale_unrelated",
    scenario_version_changed: false,
    commits_behind: commitsBehind,
    impacting_files: [],
    unrelated_files_count: unrelatedCount,
    reason: `${commitsBehind > 0 ? `${commitsBehind} commit(ów) za HEAD` : "Nowszy HEAD"}, ale żadna ze zmian (${unrelatedCount} plików) nie dotyczy obszaru tego testu.`,
  };
}
