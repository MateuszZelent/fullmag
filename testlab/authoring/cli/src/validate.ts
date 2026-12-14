import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";

import {
  expectedEntrypointForMode,
  validateScenarioManifest,
  type ScenarioManifestV1,
  type ValidationIssue,
} from "@testlab/contracts";

const MAX_FMS_BYTES = 64 * 1024 * 1024; // 64 MiB (Spec §3.2.A, Ruling P3-R5)
const IGNORED_DIRECTORY_NAMES = new Set(["node_modules", "__pycache__", ".git"]);

export interface DirectoryValidationResult {
  readonly ok: boolean;
  readonly directory: string;
  readonly errors: readonly ValidationIssue[];
  readonly manifest?: ScenarioManifestV1;
  readonly manifest_yaml?: string;
  readonly entrypoint_filename?: string;
  readonly entrypoint_source?: string;
  readonly fixtures?: Record<string, string>;
  readonly package_files?: Record<string, string>;
  readonly package_sha256?: string;
}

function sha256Text(content: string): string {
  return createHash("sha256").update(content, "utf8").digest("hex");
}

function sha256Buffer(buf: Buffer): string {
  return createHash("sha256").update(buf).digest("hex");
}

function computePackageHash(manifestYaml: string, extraFiles: Record<string, string>): string {
  const hash = createHash("sha256");
  hash.update("scenario.yaml\0");
  hash.update(manifestYaml, "utf8");
  for (const key of Object.keys(extraFiles).sort()) {
    hash.update("\0");
    hash.update(key, "utf8");
    hash.update("\0");
    hash.update(extraFiles[key] ?? "", "utf8");
  }
  return hash.digest("hex");
}

/**
 * Normalizes a `.fms` file on disk (either raw binary bytes or `"base64:<payload>"` text)
 * into the canonical `"base64:<payload>"` package string (`Ruling P3-R5`).
 */
export function encodeDiskFmsBufferForPackage(rawBuf: Buffer, relPath: string): string {
  const prefix = rawBuf.subarray(0, 7).toString("utf8");
  if (prefix === "base64:") {
    const cleanB64 = rawBuf.subarray(7).toString("utf8").trim();
    const decoded = Buffer.from(cleanB64, "base64");
    if (decoded.byteLength > MAX_FMS_BYTES) {
      throw new Error(
        `AUTO_SEED_FMS_TOO_LARGE: '${relPath}' decoded size (${decoded.byteLength} B) exceeds 64 MiB.`,
      );
    }
    return `base64:${cleanB64}`;
  }
  if (rawBuf.byteLength > MAX_FMS_BYTES) {
    throw new Error(
      `AUTO_SEED_FMS_TOO_LARGE: '${relPath}' (${rawBuf.byteLength} B) exceeds 64 MiB.`,
    );
  }
  return `base64:${rawBuf.toString("base64")}`;
}

interface DiscoveredPackageFiles {
  readonly packageFiles: Record<string, string>;
  readonly fixtures: Record<string, string>;
  readonly rawDiskShaByRelPath: Record<string, string>;
}

function walkPackageDirectory(
  rootDir: string,
  errors: ValidationIssue[],
  currentDir = rootDir,
  realRoot = realpathSync(rootDir),
  acc: DiscoveredPackageFiles = {
    packageFiles: {},
    fixtures: {},
    rawDiskShaByRelPath: {},
  },
): DiscoveredPackageFiles {
  for (const entry of readdirSync(currentDir)) {
    if (entry.startsWith(".") || IGNORED_DIRECTORY_NAMES.has(entry)) {
      continue;
    }
    const full = path.join(currentDir, entry);
    const st = lstatSync(full, { throwIfNoEntry: false });
    if (!st) continue;
    const rel = path.relative(rootDir, full).replace(/\\/g, "/");
    if (st.isSymbolicLink()) {
      errors.push({
        field: rel,
        code: "SYMLINK_FORBIDDEN",
        message: `Dowiązanie symboliczne '${rel}' jest niedozwolone w pakiecie scenariusza.`,
      });
      continue;
    }
    const realFull = realpathSync(full);
    if (!realFull.startsWith(`${realRoot}${path.sep}`)) {
      errors.push({
        field: rel,
        code: "PACKAGE_FILE_OUTSIDE_ROOT",
        message: `Plik '${rel}' wykracza poza katalog pakietu.`,
      });
      continue;
    }
    if (st.isDirectory()) {
      walkPackageDirectory(rootDir, errors, full, realRoot, acc);
    } else if (st.isFile()) {
      if (rel === "scenario.yaml") continue;
      const rawBuf = readFileSync(realFull);
      acc.rawDiskShaByRelPath[rel] = sha256Buffer(rawBuf);
      let normalizedContent: string;
      if (rel.toLowerCase().endsWith(".fms")) {
        try {
          normalizedContent = encodeDiskFmsBufferForPackage(rawBuf, rel);
        } catch (err) {
          errors.push({
            field: rel,
            code: "AUTO_SEED_FMS_TOO_LARGE",
            message: err instanceof Error ? err.message : String(err),
          });
          continue;
        }
      } else {
        normalizedContent = rawBuf.toString("utf8");
      }
      acc.packageFiles[rel] = normalizedContent;
      if (rel.startsWith("fixtures/")) {
        acc.fixtures[rel] = normalizedContent;
      }
    }
  }
  return acc;
}

function matchesPlaywrightScenarioId(entrypointSource: string, scenarioId: string): boolean {
  const escaped = scenarioId.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // 1. Direct string or template literal: test("scenario_id", ...) or test("scenario_id: Title", ...)
  const directPattern = new RegExp(`\\btest\\s*\\(\\s*["'\`]${escaped}(?:["'\`]|:\\s)`);
  if (directPattern.test(entrypointSource)) {
    return true;
  }
  // 2. Deterministic compiler pattern: const SCENARIO_ID = "scenario_id"; ... test(`${SCENARIO_ID}...`, ...)
  const constPattern = new RegExp(`\\bconst\\s+SCENARIO_ID\\s*=\\s*["'\`]${escaped}["'\`]`);
  const templateCallPattern = /\btest\s*\(\s*`\$\{SCENARIO_ID\}(?:`|:)/;
  return constPattern.test(entrypointSource) && templateCallPattern.test(entrypointSource);
}

function checkPythonFileSyntax(
  filePath: string,
  relLabel: string,
  errors: ValidationIssue[],
): void {
  try {
    execFileSync(
      process.env.TESTLAB_PYTHON_BIN ?? "python3",
      [
        "-c",
        "import ast, sys; ast.parse(open(sys.argv[1], encoding='utf-8').read(), sys.argv[1])",
        filePath,
      ],
      { stdio: "pipe", timeout: 5000 },
    );
  } catch (pyErr) {
    const code = (pyErr as NodeJS.ErrnoException)?.code;
    if (code !== "ENOENT") {
      const stderr =
        (pyErr as { stderr?: Buffer })?.stderr?.toString("utf8").trim() ||
        (pyErr instanceof Error ? pyErr.message : String(pyErr));
      errors.push({
        field: relLabel === "scenario.py" ? "entrypoint" : relLabel,
        code: "PYTHON_SYNTAX_ERROR",
        message: `Błąd składni Pythona w ${relLabel}: ${stderr}`,
      });
    }
  }
}

export function validateScenarioDirectory(
  rawDirPath: string,
  options: { readonly checkPythonSyntax?: boolean; readonly allowDirNameMismatch?: boolean } = {},
): DirectoryValidationResult {
  const directory = path.resolve(rawDirPath);
  const errors: ValidationIssue[] = [];

  const dirStat = lstatSync(directory, { throwIfNoEntry: false });
  if (!dirStat || !dirStat.isDirectory()) {
    return {
      ok: false,
      directory,
      errors: [
        {
          field: "directory",
          code: "DIRECTORY_NOT_FOUND",
          message: `Katalog scenariusza '${directory}' nie istnieje.`,
        },
      ],
    };
  }

  const manifestPath = path.join(directory, "scenario.yaml");
  if (!existsSync(manifestPath)) {
    return {
      ok: false,
      directory,
      errors: [
        {
          field: "scenario.yaml",
          code: "MANIFEST_NOT_FOUND",
          message: "Brak wymaganego pliku scenario.yaml w katalogu scenariusza.",
        },
      ],
    };
  }

  const rawManifestText = readFileSync(manifestPath, "utf8");
  const manifestValidation = validateScenarioManifest(rawManifestText);
  errors.push(...manifestValidation.errors);

  const manifest = manifestValidation.manifest;
  const dirBaseName = path.basename(directory);
  if (manifest && !options.allowDirNameMismatch && dirBaseName !== manifest.scenario_id) {
    errors.push({
      field: "scenario_id",
      code: "DIRECTORY_NAME_MISMATCH",
      message: `Nazwa katalogu '${dirBaseName}' musi odpowiadać scenario_id '${manifest.scenario_id}'.`,
    });
  }

  const discovered = walkPackageDirectory(directory, errors);
  const { packageFiles, fixtures, rawDiskShaByRelPath } = discovered;

  let entrypointFilename: string | undefined;
  let entrypointSource: string | undefined;

  if (manifest) {
    entrypointFilename = expectedEntrypointForMode(manifest.mode);
    const topEntries = readdirSync(directory);
    const unexpectedEntrypoints = topEntries.filter(
      (name) =>
        name.startsWith("scenario.") &&
        name !== "scenario.yaml" &&
        name !== entrypointFilename,
    );
    for (const badFile of unexpectedEntrypoints) {
      errors.push({
        field: "entrypoint",
        code: "UNEXPECTED_ENTRYPOINT_EXTENSION",
        message: `Niewłaściwe rozszerzenie pliku '${badFile}' dla trybu '${manifest.mode}' (oczekiwano wyłącznie '${entrypointFilename}').`,
      });
    }

    const expectedPath = path.join(directory, entrypointFilename);
    if (!existsSync(expectedPath)) {
      errors.push({
        field: "entrypoint",
        code: "MISSING_ENTRYPOINT_FILE",
        message: `Brak wymaganego pliku wykonawczego '${entrypointFilename}' dla trybu '${manifest.mode}'.`,
      });
    } else {
      entrypointSource = packageFiles[entrypointFilename] ?? readFileSync(expectedPath, "utf8");
      if (entrypointSource.trim().length === 0) {
        errors.push({
          field: "entrypoint",
          code: "EMPTY_ENTRYPOINT_FILE",
          message: `Plik wykonawczy '${entrypointFilename}' nie może być pusty.`,
        });
      } else if (manifest.mode === "ui") {
        if (!matchesPlaywrightScenarioId(entrypointSource, manifest.scenario_id)) {
          errors.push({
            field: "entrypoint",
            code: "PLAYWRIGHT_TEST_NAME_MISMATCH",
            message: `Plik scenario.spec.ts musi definiować test('${manifest.scenario_id}', ...) zgodny ze scenario_id.`,
          });
        }
      } else if (manifest.mode === "solver_headless" && options.checkPythonSyntax !== false) {
        checkPythonFileSyntax(expectedPath, entrypointFilename, errors);
      }
    }

    // Validate optional v3/v4 solver files: reference.mx3, observables.py, variants/*.py
    if (packageFiles["reference.mx3"] !== undefined && packageFiles["reference.mx3"].trim().length === 0) {
      errors.push({
        field: "reference.mx3",
        code: "EMPTY_REFERENCE_MX3",
        message: "Plik reference.mx3 nie może być pusty.",
      });
    }
    if (manifest.mode === "solver_headless" && options.checkPythonSyntax !== false) {
      for (const rel of Object.keys(packageFiles).sort()) {
        if (rel === "observables.py" || (rel.startsWith("variants/") && rel.endsWith(".py"))) {
          checkPythonFileSyntax(path.join(directory, rel), rel, errors);
        }
      }
    }

    // Validate v4 ui_seed referenced package files exist on disk
    if (manifest.ui_seed) {
      if (manifest.ui_seed.kind === "python_script") {
        if (packageFiles[manifest.ui_seed.script_path] === undefined) {
          errors.push({
            field: "ui_seed.script_path",
            code: "MISSING_UI_SEED_FILE",
            message: `Brak pliku ui_seed '${manifest.ui_seed.script_path}' w katalogu scenariusza.`,
          });
        }
      } else if (manifest.ui_seed.kind === "fms_archive") {
        if (packageFiles[manifest.ui_seed.archive_path] === undefined) {
          errors.push({
            field: "ui_seed.archive_path",
            code: "MISSING_UI_SEED_FILE",
            message: `Brak archiwum ui_seed '${manifest.ui_seed.archive_path}' w katalogu scenariusza.`,
          });
        }
      }
      if (
        manifest.ui_seed.workspace_state_path &&
        packageFiles[manifest.ui_seed.workspace_state_path] === undefined
      ) {
        errors.push({
          field: "ui_seed.workspace_state_path",
          code: "MISSING_UI_SEED_WORKSPACE_FILE",
          message: `Brak pliku stanu workspace '${manifest.ui_seed.workspace_state_path}' w katalogu scenariusza.`,
        });
      }
    }

    // Verify all declared fixture inputs exist and match SHA-256
    for (const [idx, inp] of manifest.inputs.entries()) {
      const isFixture = inp.source === "fixture" || inp.path.startsWith("fixtures/");
      if (!isFixture) continue;
      const norm = inp.path.replace(/\\/g, "/");
      const key = norm.startsWith("fixtures/") ? norm : `fixtures/${norm}`;
      const content = packageFiles[key];
      if (content === undefined) {
        errors.push({
          field: `inputs[${idx}].path`,
          code: "MISSING_FIXTURE_FILE",
          message: `Brak pliku wejściowego '${key}' w katalogu scenariusza.`,
        });
      } else {
        const expectedSha = inp.sha256.toLowerCase();
        const encodedSha = sha256Text(content);
        const rawSha = rawDiskShaByRelPath[key];
        if (encodedSha !== expectedSha && rawSha !== expectedSha) {
          errors.push({
            field: `inputs[${idx}].sha256`,
            code: "FIXTURE_SHA256_MISMATCH",
            message: `Niezgodny skrót SHA-256 pliku '${key}' (manifest=${inp.sha256}, dysk=${rawSha ?? encodedSha}).`,
          });
        }
      }
    }
  }

  if (
    errors.length > 0 ||
    !manifest ||
    !manifestValidation.manifest_yaml ||
    !entrypointFilename ||
    !entrypointSource
  ) {
    return { ok: false, directory, errors };
  }

  const extraFiles: Record<string, string> = {
    ...packageFiles,
    [entrypointFilename]: entrypointSource,
  };
  const package_sha256 = computePackageHash(manifestValidation.manifest_yaml, extraFiles);

  return {
    ok: true,
    directory,
    errors: [],
    manifest,
    manifest_yaml: manifestValidation.manifest_yaml,
    entrypoint_filename: entrypointFilename,
    entrypoint_source: entrypointSource,
    fixtures,
    package_files: extraFiles,
    package_sha256,
  };
}
