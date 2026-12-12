import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { deflateRawSync } from "node:zlib";

import {
  isSafeRelativePath,
  type CatalogTier,
  type ReleaseQualificationReceiptV1,
} from "@testlab/contracts";
import {
  NotFoundError,
  ValidationError,
  type TestLabStore,
} from "@testlab/orchestration";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

export interface ExportGitBundleOptions {
  readonly version_id?: string | null;
  readonly target_tier?: "pr_gate" | "release_gate";
  readonly catalogFilePath?: string | null;
}

export interface ExportGitBundleResult {
  readonly scenario_id: string;
  readonly version_id: string;
  readonly package_sha256: string;
  readonly target_tier: "pr_gate" | "release_gate";
  readonly suggested_branch: string;
  readonly suggested_commit_message: string;
  readonly files: Record<string, string>;
}

export interface ZipFileEntry {
  readonly name: string;
  readonly content: Buffer | string;
}

const CRC32_TABLE: Uint32Array = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i += 1) {
    let c = i;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) !== 0 ? (0xedb88320 ^ (c >>> 1)) >>> 0 : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buf: Buffer): number {
  let crc = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    crc = (CRC32_TABLE[(crc ^ buf[i]!) & 0xff]! ^ (crc >>> 8)) >>> 0;
  }
  return (crc ^ 0xffffffff) >>> 0;
}

/**
 * Builds a standards-compliant Deflate ZIP archive with IEEE 802.3 CRC-32 checksums
 * using Node's built-in `node:zlib` (zero external dependencies).
 */
export function buildZipArchive(entries: readonly ZipFileEntry[]): Buffer {
  const localParts: Buffer[] = [];
  const centralParts: Buffer[] = [];
  let offset = 0;

  for (const entry of entries) {
    const cleanName = entry.name.replace(/^\/+/, "").replace(/\\/g, "/");
    const nameBuf = Buffer.from(cleanName, "utf8");
    const rawBuf = Buffer.isBuffer(entry.content)
      ? entry.content
      : Buffer.from(entry.content, "utf8");
    const compBuf = deflateRawSync(rawBuf);
    const checksum = crc32(rawBuf);

    const localHeader = Buffer.alloc(30 + nameBuf.length);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(20, 4); // version needed to extract (2.0)
    localHeader.writeUInt16LE(0x0800, 6); // UTF-8 filename flag
    localHeader.writeUInt16LE(8, 8); // method 8 = Deflate
    localHeader.writeUInt16LE(0, 10); // mod time
    localHeader.writeUInt16LE(0x21, 12); // mod date (1980-01-01)
    localHeader.writeUInt32LE(checksum, 14);
    localHeader.writeUInt32LE(compBuf.length, 18);
    localHeader.writeUInt32LE(rawBuf.length, 22);
    localHeader.writeUInt16LE(nameBuf.length, 26);
    localHeader.writeUInt16LE(0, 28);
    nameBuf.copy(localHeader, 30);

    const cdHeader = Buffer.alloc(46 + nameBuf.length);
    cdHeader.writeUInt32LE(0x02014b50, 0);
    cdHeader.writeUInt16LE(20, 4); // version made by
    cdHeader.writeUInt16LE(20, 6); // version needed
    cdHeader.writeUInt16LE(0x0800, 8); // UTF-8 filename flag
    cdHeader.writeUInt16LE(8, 10); // method 8 = Deflate
    cdHeader.writeUInt16LE(0, 12);
    cdHeader.writeUInt16LE(0x21, 14);
    cdHeader.writeUInt32LE(checksum, 16);
    cdHeader.writeUInt32LE(compBuf.length, 20);
    cdHeader.writeUInt32LE(rawBuf.length, 24);
    cdHeader.writeUInt16LE(nameBuf.length, 28);
    cdHeader.writeUInt16LE(0, 30);
    cdHeader.writeUInt16LE(0, 32);
    cdHeader.writeUInt16LE(0, 34);
    cdHeader.writeUInt16LE(0, 36);
    cdHeader.writeUInt32LE(0, 38);
    cdHeader.writeUInt32LE(offset, 42);
    nameBuf.copy(cdHeader, 46);

    localParts.push(localHeader, compBuf);
    centralParts.push(cdHeader);
    offset += localHeader.length + compBuf.length;
  }

  const centralDir = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralDir.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...localParts, centralDir, eocd]);
}

function resolveBaseCatalogDocument(explicitPath?: string | null): {
  schema_version: string;
  description: string;
  scenarios: Array<Record<string, unknown>>;
} {
  const candidates = [
    explicitPath ?? null,
    path.resolve(__dirname, "../../../catalog/repo-suites.json"),
    path.resolve(process.cwd(), "testlab/catalog/repo-suites.json"),
    path.resolve(process.cwd(), "catalog/repo-suites.json"),
  ].filter((p): p is string => Boolean(p && p.trim().length > 0));

  for (const candidate of candidates) {
    if (!existsSync(candidate)) continue;
    try {
      const parsed = JSON.parse(readFileSync(candidate, "utf8")) as {
        schema_version?: unknown;
        description?: unknown;
        scenarios?: unknown;
      };
      if (Array.isArray(parsed.scenarios)) {
        return {
          schema_version:
            typeof parsed.schema_version === "string"
              ? parsed.schema_version
              : "fullmagvalid/catalog-v1",
          description:
            typeof parsed.description === "string"
              ? parsed.description
              : "Trusted declarative catalog of Fullmag repository suites, CI gates, UI smokes, and physics validation benchmarks loaded by FullMagValid Hub.",
          scenarios: parsed.scenarios.filter(
            (item): item is Record<string, unknown> =>
              Boolean(item && typeof item === "object" && !Array.isArray(item)),
          ),
        };
      }
    } catch {
      continue;
    }
  }

  return {
    schema_version: "fullmagvalid/catalog-v1",
    description:
      "Trusted declarative catalog of Fullmag repository suites, CI gates, UI smokes, and physics validation benchmarks loaded by FullMagValid Hub.",
    scenarios: [],
  };
}

export function buildScenarioGitExportBundle(
  store: TestLabStore,
  scenarioId: string,
  options: ExportGitBundleOptions = {},
): ExportGitBundleResult {
  const trimmedId = typeof scenarioId === "string" ? scenarioId.trim() : "";
  if (
    !trimmedId ||
    trimmedId.includes("/") ||
    trimmedId.includes("\\") ||
    !isSafeRelativePath(trimmedId)
  ) {
    throw new ValidationError(`Nieprawidłowy identyfikator scenariusza '${scenarioId}'.`);
  }

  const rawTier: CatalogTier = options.target_tier ?? "pr_gate";
  if (rawTier !== "pr_gate" && rawTier !== "release_gate") {
    throw new ValidationError(
      `Eksport do katalogu Git wymaga target_tier równego 'pr_gate' albo 'release_gate' (otrzymano '${String(rawTier)}').`,
    );
  }

  const scenario = store.getScenario(trimmedId);
  if (!scenario) {
    throw new NotFoundError(`Nie znaleziono scenariusza '${trimmedId}'.`);
  }

  const requestedVersionId =
    typeof options.version_id === "string" && options.version_id.trim()
      ? options.version_id.trim()
      : (scenario.active_version_id ?? scenario.latest_version_id);
  const version = store.getVersion(requestedVersionId);
  if (!version || version.scenario_id !== scenario.scenario_id) {
    throw new NotFoundError(
      `Nie znaleziono wersji '${String(requestedVersionId)}' dla scenariusza '${scenario.scenario_id}'.`,
    );
  }

  const files: Record<string, string> = {};
  const scenarioDirPrefix = `testlab/adapters/fullmag-scenarios/${scenario.scenario_id}`;
  files[`${scenarioDirPrefix}/scenario.yaml`] = version.manifest_yaml.endsWith("\n")
    ? version.manifest_yaml
    : `${version.manifest_yaml}\n`;

  const pkgRelPaths = store.listVersionPackageFiles(version.version_id);
  for (const relPath of pkgRelPaths) {
    if (relPath === "scenario.yaml" || !isSafeRelativePath(relPath)) continue;
    const pkgFile = store.readVersionPackageFile(version.version_id, relPath);
    if (!pkgFile) continue;
    files[`${scenarioDirPrefix}/${pkgFile.relative_path}`] = pkgFile.content;
  }

  const purposes = Array.from(new Set([...(version.purposes ?? scenario.purposes), rawTier]));
  const watchPaths = Array.from(
    new Set([
      ...(version.watch_paths ?? scenario.watch_paths),
      `${scenarioDirPrefix}/**`,
    ]),
  );

  const catalogEntry: Record<string, unknown> = {
    scenario_id: scenario.scenario_id,
    title: scenario.title,
    goal: version.manifest.goal ?? scenario.goal,
    mode: version.mode,
    ...(version.mode === "ui" && version.ui_scope ? { ui_scope: version.ui_scope } : {}),
    target: version.target,
    profile: version.profile,
    timeout_s: version.timeout_s,
    test_level: version.test_level,
    purposes,
    catalog_tier: rawTier,
    product_area: version.product_area,
    evidence_tier: version.evidence_tier,
    execution_adapter: version.execution_adapter,
    ...(version.requested_lane ? { requested_lane: version.requested_lane } : {}),
    ...(version.repo_suite_key ? { repo_suite_key: version.repo_suite_key } : {}),
    ...(version.source_kind ? { source_kind: version.source_kind } : {}),
    ...(version.study_family ? { study_family: version.study_family } : {}),
    ...(version.default_variants && version.default_variants.length > 0
      ? { default_variants: version.default_variants }
      : {}),
    watch_paths: watchPaths,
    steps: version.manifest.steps,
    assertions: version.manifest.assertions,
  };

  const catalogDoc = resolveBaseCatalogDocument(options.catalogFilePath);
  const existingIdx = catalogDoc.scenarios.findIndex(
    (item) => item.scenario_id === scenario.scenario_id,
  );
  const nextScenarios = [...catalogDoc.scenarios];
  if (existingIdx >= 0) {
    nextScenarios[existingIdx] = {
      ...nextScenarios[existingIdx],
      ...catalogEntry,
    };
  } else {
    nextScenarios.push(catalogEntry);
  }

  files["testlab/catalog/repo-suites.json"] = `${JSON.stringify(
    {
      schema_version: catalogDoc.schema_version,
      description: catalogDoc.description,
      scenarios: nextScenarios,
    },
    null,
    2,
  )}\n`;

  return {
    scenario_id: scenario.scenario_id,
    version_id: version.version_id,
    package_sha256: version.package_sha256,
    target_tier: rawTier,
    suggested_branch: `fullmagvalid/promote-${scenario.scenario_id}-${rawTier.replace(/_/g, "-")}`,
    suggested_commit_message: `test(testlab): promote ${scenario.scenario_id} to ${rawTier} catalog`,
    files,
  };
}

export function buildReleaseQualificationDossierZip(
  receipt: ReleaseQualificationReceiptV1,
): Buffer {
  const entries: ZipFileEntry[] = [
    {
      name: "release-qualification-receipt.json",
      content: `${JSON.stringify(receipt, null, 2)}\n`,
    },
  ];

  const mdLines: string[] = [
    `# FullMagValid Release Qualification Dossier`,
    ``,
    `- **Receipt ID:** \`${receipt.receipt_id}\``,
    `- **Schema Version:** \`${receipt.schema_version}\``,
    `- **Git Commit:** \`${receipt.git_commit}\``,
    `- **Source Snapshot SHA-256:** \`${receipt.source_snapshot_sha256 ?? "n/a"}\``,
    `- **Qualified At (UTC):** \`${receipt.qualified_at}\``,
    `- **Hub Origin:** \`${receipt.hub_origin ?? "local"}\``,
    `- **Covered Solver Lanes:** ${receipt.covered_lanes.length > 0 ? receipt.covered_lanes.map((l) => `\`${l}\``).join(", ") : "unit / UI gates"}`,
    `- **Signature Algorithm:** \`${receipt.signature_algorithm}\``,
    ``,
    `## Qualified Release Gate Scenarios (${receipt.scenarios.length})`,
    ``,
    `| Scenario ID | Version | Verdict | Fidelity | Visual Hygiene | Covered Lanes | Run ID |`,
    `| :--- | :--- | :--- | :--- | :--- | :--- | :--- |`,
  ];

  for (const gate of receipt.scenarios) {
    mdLines.push(
      `| \`${gate.scenario_id}\` | \`${gate.version_id}\` | \`${gate.verdict}\` | \`${gate.fidelity_status ?? "n/a"}\` | \`${gate.visual_hygiene ?? "n/a"}\` | ${gate.covered_lanes.length > 0 ? gate.covered_lanes.join(", ") : "-"} | \`${gate.lab_run_id}\` |`,
    );
    entries.push({
      name: `scenarios/${gate.scenario_id}/gate-entry.json`,
      content: `${JSON.stringify(gate, null, 2)}\n`,
    });
  }
  mdLines.push(``);

  entries.push({
    name: "dossier-summary.md",
    content: mdLines.join("\n"),
  });

  return buildZipArchive(entries);
}
