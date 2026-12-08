import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  expectedEntrypointForMode,
  isSafeRelativePath,
  isScenarioMode,
  type DeclarativeCatalogEntry,
  type StudySourceKind,
} from "@testlab/contracts";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const MAX_PACKAGE_FILE_BYTES = 2 * 1024 * 1024;
const IGNORED_DIRECTORY_NAMES = new Set([".git", "__pycache__", "node_modules", ".pytest_cache"]);
const FORBIDDEN_OBJECT_KEYS = new Set(["__proto__", "constructor", "prototype"]);

export interface LoadDeclarativeCatalogOptions {
  /**
   * Optional explicit root directory containing `<scenario_id>/` scenario packages.
   * When omitted, automatically resolves `../adapters/fullmag-scenarios` relative to
   * `catalogFile`, falling back to standard testlab layout locations.
   */
  readonly scenariosDir?: string | null;
}

function isSafeScenarioDirName(scenarioId: string): boolean {
  return (
    typeof scenarioId === "string" &&
    scenarioId.length > 0 &&
    !scenarioId.includes("/") &&
    !scenarioId.includes("\\") &&
    isSafeRelativePath(scenarioId)
  );
}

function resolveScenariosRootDir(
  catalogFile: string,
  explicitScenariosDir?: string | null,
): string | null {
  const candidates = [
    explicitScenariosDir,
    path.resolve(path.dirname(catalogFile), "../adapters/fullmag-scenarios"),
    path.resolve(__dirname, "../../../adapters/fullmag-scenarios"),
    path.resolve(process.cwd(), "adapters/fullmag-scenarios"),
  ].filter((p): p is string => typeof p === "string" && p.trim().length > 0);

  for (const candidate of candidates) {
    if (!existsSync(candidate)) continue;
    try {
      const stat = lstatSync(candidate);
      if (stat.isDirectory()) {
        return realpathSync(candidate);
      }
    } catch {
      continue;
    }
  }
  return null;
}

function collectSafePackageFilesFromDir(scenarioDir: string): Record<string, string> {
  const realRoot = realpathSync(scenarioDir);
  const collected: Record<string, string> = {};

  const walk = (currentDir: string): void => {
    const entries = readdirSync(currentDir).sort();
    for (const entryName of entries) {
      if (IGNORED_DIRECTORY_NAMES.has(entryName)) continue;
      if (entryName.startsWith(".")) continue;

      const fullPath = path.join(currentDir, entryName);
      let lst;
      try {
        lst = lstatSync(fullPath);
      } catch {
        continue;
      }

      // Never follow symlinks when ingesting scenario packages.
      if (lst.isSymbolicLink()) continue;

      if (lst.isDirectory()) {
        walk(fullPath);
        continue;
      }

      if (!lst.isFile()) continue;
      if (lst.size > MAX_PACKAGE_FILE_BYTES) continue;

      const relPath = path.relative(realRoot, fullPath).replace(/\\/g, "/");
      if (!isSafeRelativePath(relPath)) continue;

      // Verify resolved real path remains strictly confined to scenarioDir.
      let realFilePath: string;
      try {
        realFilePath = realpathSync(fullPath);
      } catch {
        continue;
      }
      if (!realFilePath.startsWith(`${realRoot}${path.sep}`)) continue;

      // Canonical scenario.yaml is generated from the validated manifest by TestLabStore.
      if (relPath === "scenario.yaml" || FORBIDDEN_OBJECT_KEYS.has(relPath)) continue;

      collected[relPath] = readFileSync(realFilePath, "utf8");
    }
  };

  walk(realRoot);
  return collected;
}

/**
 * Universally hydrates a single declarative catalog entry with any package files
 * present under `<scenariosDir>/<scenario_id>/` (e.g. `reference.mx3`, `scenario.py`,
 * `variants/*.py`, `fixtures/*`), sets `entrypoint_source` from the scenario entrypoint
 * file when present, and preserves `source_kind`, `study_family`, and `default_variants`.
 */
export function hydrateCatalogEntryFromDirectory(
  entry: DeclarativeCatalogEntry,
  scenariosDir: string | null,
): DeclarativeCatalogEntry {
  let diskFiles: Record<string, string> = {};

  if (scenariosDir && isSafeScenarioDirName(entry.scenario_id)) {
    const realScenariosRoot = realpathSync(scenariosDir);
    const candidateDir = path.resolve(realScenariosRoot, entry.scenario_id);
    if (candidateDir.startsWith(`${realScenariosRoot}${path.sep}`) && existsSync(candidateDir)) {
      try {
        const st = lstatSync(candidateDir);
        if (st.isDirectory() && !st.isSymbolicLink()) {
          const realCandidateDir = realpathSync(candidateDir);
          if (realCandidateDir.startsWith(`${realScenariosRoot}${path.sep}`)) {
            diskFiles = collectSafePackageFilesFromDir(realCandidateDir);
          }
        }
      } catch {
        diskFiles = {};
      }
    }
  }

  const inlineFiles: Record<string, string> = {};
  if (entry.package_files && typeof entry.package_files === "object" && !Array.isArray(entry.package_files)) {
    for (const [rawKey, rawVal] of Object.entries(entry.package_files)) {
      if (typeof rawVal !== "string") continue;
      if (!isSafeRelativePath(rawKey)) continue;
      if (rawKey === "scenario.yaml" || FORBIDDEN_OBJECT_KEYS.has(rawKey)) continue;
      inlineFiles[rawKey] = rawVal;
    }
  }

  const mergedPackageFiles: Record<string, string> = {
    ...diskFiles,
    ...inlineFiles,
  };

  const entrypointFilename = isScenarioMode(entry.mode)
    ? expectedEntrypointForMode(entry.mode)
    : "scenario.py";

  const explicitEntrypointSource =
    typeof entry.entrypoint_source === "string" && entry.entrypoint_source.trim().length > 0
      ? entry.entrypoint_source
      : undefined;

  const diskEntrypointSource =
    typeof mergedPackageFiles[entrypointFilename] === "string" &&
    mergedPackageFiles[entrypointFilename]!.trim().length > 0
      ? mergedPackageFiles[entrypointFilename]
      : undefined;

  const resolvedEntrypointSource = explicitEntrypointSource ?? diskEntrypointSource;

  const sourceKind: StudySourceKind | null | undefined =
    entry.source_kind === "mx3" || entry.source_kind === "fullmag_python"
      ? entry.source_kind
      : entry.source_kind === null
        ? null
        : undefined;

  const studyFamily: string | null | undefined =
    typeof entry.study_family === "string" && entry.study_family.trim().length > 0
      ? entry.study_family.trim()
      : entry.study_family === null
        ? null
        : undefined;

  const defaultVariants = Array.isArray(entry.default_variants)
    ? entry.default_variants
    : undefined;

  return {
    ...entry,
    ...(resolvedEntrypointSource !== undefined
      ? { entrypoint_source: resolvedEntrypointSource }
      : {}),
    ...(Object.keys(mergedPackageFiles).length > 0
      ? { package_files: mergedPackageFiles }
      : {}),
    ...(sourceKind !== undefined ? { source_kind: sourceKind } : {}),
    ...(studyFamily !== undefined ? { study_family: studyFamily } : {}),
    ...(defaultVariants !== undefined ? { default_variants: defaultVariants } : {}),
  };
}

/**
 * Loads `repo-suites.json` (or any compatible declarative catalog JSON) and universally
 * attaches matching package files from `testlab/adapters/fullmag-scenarios/<scenario_id>/`.
 */
export function loadDeclarativeCatalogFromFile(
  catalogFile: string,
  options: LoadDeclarativeCatalogOptions = {},
): DeclarativeCatalogEntry[] {
  const parsed = JSON.parse(readFileSync(catalogFile, "utf8")) as {
    scenarios?: DeclarativeCatalogEntry[];
  };
  if (!Array.isArray(parsed.scenarios)) {
    return [];
  }
  const scenariosDir = resolveScenariosRootDir(catalogFile, options.scenariosDir);
  return parsed.scenarios.map((entry) => hydrateCatalogEntryFromDirectory(entry, scenariosDir));
}
