import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";

import YAML from "yaml";

import {
  expectedEntrypointForMode,
  validateScenarioDraftInput,
  type ScenarioDraftInput,
  type ScenarioManifestV1,
  type ValidationIssue,
} from "@testlab/contracts";

export interface DirectoryValidationResult {
  readonly ok: boolean;
  readonly directory: string;
  readonly errors: readonly ValidationIssue[];
  readonly manifest?: ScenarioManifestV1;
  readonly manifest_yaml?: string;
  readonly entrypoint_filename?: string;
  readonly entrypoint_source?: string;
  readonly fixtures?: Record<string, string>;
  readonly package_sha256?: string;
}

function sha256Text(content: string): string {
  return createHash("sha256").update(content, "utf8").digest("hex");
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

function walkFixtures(fixturesRoot: string, currentDir = fixturesRoot): Record<string, string> {
  if (!existsSync(fixturesRoot)) return {};
  const result: Record<string, string> = {};
  for (const entry of readdirSync(currentDir)) {
    const full = path.join(currentDir, entry);
    const st = statSync(full);
    if (st.isDirectory()) {
      Object.assign(result, walkFixtures(fixturesRoot, full));
    } else if (st.isFile()) {
      const rel = `fixtures/${path.relative(fixturesRoot, full).replace(/\\/g, "/")}`;
      result[rel] = readFileSync(full, "utf8");
    }
  }
  return result;
}

export function validateScenarioDirectory(
  rawDirPath: string,
  options: { readonly checkPythonSyntax?: boolean; readonly allowDirNameMismatch?: boolean } = {},
): DirectoryValidationResult {
  const directory = path.resolve(rawDirPath);
  const errors: ValidationIssue[] = [];

  if (!existsSync(directory) || !statSync(directory).isDirectory()) {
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

  let parsedRaw: unknown;
  try {
    parsedRaw = YAML.parse(readFileSync(manifestPath, "utf8"));
  } catch (err) {
    return {
      ok: false,
      directory,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_YAML",
          message: `Błąd parsowania YAML: ${err instanceof Error ? err.message : String(err)}`,
        },
      ],
    };
  }

  if (!parsedRaw || typeof parsedRaw !== "object" || Array.isArray(parsedRaw)) {
    return {
      ok: false,
      directory,
      errors: [
        {
          field: "scenario.yaml",
          code: "INVALID_MANIFEST_ROOT",
          message: "Plik scenario.yaml musi zawierać obiekt mapujący pola testlab/v1.",
        },
      ],
    };
  }

  const rawObj = parsedRaw as Record<string, unknown>;
  if (rawObj.schema_version !== "testlab/v1") {
    errors.push({
      field: "schema_version",
      code: "UNSUPPORTED_SCHEMA_VERSION",
      message: "Manifest musi deklarować schema_version: testlab/v1.",
    });
  }

  const draftInput: ScenarioDraftInput = {
    scenario_id: String(rawObj.scenario_id ?? ""),
    title: String(rawObj.title ?? ""),
    goal:
      typeof rawObj.goal === "string" && rawObj.goal.trim().length > 0
        ? rawObj.goal
        : String(rawObj.title ?? ""),
    mode: rawObj.mode,
    ui_scope: rawObj.ui_scope,
    entrypoint: rawObj.entrypoint,
    target: typeof rawObj.target === "string" ? rawObj.target : undefined,
    profile: typeof rawObj.profile === "string" ? rawObj.profile : undefined,
    timeout_s: typeof rawObj.timeout_s === "number" ? rawObj.timeout_s : undefined,
    inputs: Array.isArray(rawObj.inputs) ? (rawObj.inputs as ScenarioDraftInput["inputs"]) : [],
    steps: Array.isArray(rawObj.steps) ? (rawObj.steps as ScenarioDraftInput["steps"]) : [],
    assertions: Array.isArray(rawObj.assertions)
      ? (rawObj.assertions as ScenarioDraftInput["assertions"])
      : [],
  };

  const draftValidation = validateScenarioDraftInput(draftInput);
  errors.push(...draftValidation.errors);

  const manifest = draftValidation.manifest;
  const dirBaseName = path.basename(directory);
  if (manifest && !options.allowDirNameMismatch && dirBaseName !== manifest.scenario_id) {
    errors.push({
      field: "scenario_id",
      code: "DIRECTORY_NAME_MISMATCH",
      message: `Nazwa katalogu '${dirBaseName}' musi odpowiadać scenario_id '${manifest.scenario_id}'.`,
    });
  }

  let entrypointFilename: string | undefined;
  let entrypointSource: string | undefined;
  const fixtures = walkFixtures(path.join(directory, "fixtures"));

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
      entrypointSource = readFileSync(expectedPath, "utf8");
      if (entrypointSource.trim().length === 0) {
        errors.push({
          field: "entrypoint",
          code: "EMPTY_ENTRYPOINT_FILE",
          message: `Plik wykonawczy '${entrypointFilename}' nie może być pusty.`,
        });
      } else if (manifest.mode === "ui") {
        // Verify Playwright test title matches scenario_id exactly (Section 4 contract).
        const singleTestPattern = new RegExp(
          `\\btest\\s*\\(\\s*["'\`]${manifest.scenario_id.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}["'\`]`,
        );
        if (!singleTestPattern.test(entrypointSource)) {
          errors.push({
            field: "entrypoint",
            code: "PLAYWRIGHT_TEST_NAME_MISMATCH",
            message: `Plik scenario.spec.ts musi definiować test('${manifest.scenario_id}', ...) zgodny ze scenario_id.`,
          });
        }
      } else if (manifest.mode === "solver_headless" && options.checkPythonSyntax !== false) {
        try {
          execFileSync(
            process.env.TESTLAB_PYTHON_BIN ?? "python3",
            ["-c", "import ast, sys; ast.parse(open(sys.argv[1], encoding='utf-8').read(), sys.argv[1])", expectedPath],
            { stdio: "pipe", timeout: 5000 },
          );
        } catch (pyErr) {
          const code = (pyErr as NodeJS.ErrnoException)?.code;
          if (code !== "ENOENT") {
            const stderr =
              (pyErr as { stderr?: Buffer })?.stderr?.toString("utf8").trim() ||
              (pyErr instanceof Error ? pyErr.message : String(pyErr));
            errors.push({
              field: "entrypoint",
              code: "PYTHON_SYNTAX_ERROR",
              message: `Błąd składni Pythona w scenario.py: ${stderr}`,
            });
          }
        }
      }
    }

    // Verify all declared fixture inputs exist and match SHA-256
    for (const [idx, inp] of manifest.inputs.entries()) {
      const isFixture = inp.source === "fixture" || inp.path.startsWith("fixtures/");
      if (!isFixture) continue;
      const norm = inp.path.replace(/\\/g, "/");
      const key = norm.startsWith("fixtures/") ? norm : `fixtures/${norm}`;
      const content = fixtures[key];
      if (content === undefined) {
        errors.push({
          field: `inputs[${idx}].path`,
          code: "MISSING_FIXTURE_FILE",
          message: `Brak pliku wejściowego '${key}' w katalogu scenariusza.`,
        });
      } else {
        const computed = sha256Text(content);
        if (computed !== inp.sha256.toLowerCase()) {
          errors.push({
            field: `inputs[${idx}].sha256`,
            code: "FIXTURE_SHA256_MISMATCH",
            message: `Niezgodny skrót SHA-256 pliku '${key}' (manifest=${inp.sha256}, dysk=${computed}).`,
          });
        }
      }
    }
  }

  if (errors.length > 0 || !manifest || !draftValidation.manifest_yaml || !entrypointFilename || !entrypointSource) {
    return { ok: false, directory, errors };
  }

  const extraFiles: Record<string, string> = {
    [entrypointFilename]: entrypointSource,
    ...fixtures,
  };
  const package_sha256 = computePackageHash(draftValidation.manifest_yaml, extraFiles);

  return {
    ok: true,
    directory,
    errors: [],
    manifest,
    manifest_yaml: draftValidation.manifest_yaml,
    entrypoint_filename: entrypointFilename,
    entrypoint_source: entrypointSource,
    fixtures,
    package_sha256,
  };
}
