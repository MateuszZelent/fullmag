import {
  createHmac,
  createPrivateKey,
  createPublicKey,
  randomUUID,
  sign as cryptoSign,
  timingSafeEqual,
  verify as cryptoVerify,
} from "node:crypto";

import type {
  ExecutionLane,
  FidelityStatusKind,
  LabRunRecord,
  ReleaseQualificationGateEntry,
  ReleaseQualificationReceiptV1,
  ScenarioVersionRecord,
  StudyVariantConfigRecord,
  VisualHygieneVerdict,
} from "@testlab/contracts";

import { ValidationError } from "./errors.js";
import type { TestLabStore } from "./store.js";

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;
const ALL_FOUR_SOLVER_LANES: readonly ExecutionLane[] = [
  "fdm_cpu",
  "fdm_gpu",
  "fem_cpu",
  "fem_gpu",
];
const SHA256_HEX_RE = /^[0-9a-f]{64}$/i;
const HEX_RE = /^[0-9a-f]+$/i;

export interface ReleaseQualificationReceiptPayloadInput {
  readonly receipt_id?: string;
  readonly git_commit: string;
  readonly source_snapshot_sha256?: string | null;
  readonly qualified_at?: string;
  readonly hub_origin?: string | null;
  readonly covered_lanes?: readonly ExecutionLane[];
  readonly scenarios: readonly ReleaseQualificationGateEntry[];
  readonly key_id?: string | null;
}

export interface BlockedReleaseGateItem {
  readonly scenario_id: string;
  readonly version_id: string | null;
  readonly reason: string;
  readonly detail: string;
  readonly missing_lanes: readonly ExecutionLane[];
  readonly missing_variants?: readonly string[];
}

export interface ReleaseQualificationEvaluation {
  readonly ok: boolean;
  readonly git_commit: string;
  readonly covered_lanes: readonly ExecutionLane[];
  readonly scenarios: readonly ReleaseQualificationGateEntry[];
  readonly blocked_gates: readonly BlockedReleaseGateItem[];
}

/**
 * Produces deterministic compact UTF-8 JSON with lexicographically sorted keys,
 * byte-for-byte identical to Python `json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False)`.
 */
export function canonicalizeReleaseReceiptPayload(value: unknown): string {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map((item) => canonicalizeReleaseReceiptPayload(item)).join(",")}]`;
  }
  const rec = value as Record<string, unknown>;
  const keys = Object.keys(rec)
    .filter((k) => rec[k] !== undefined)
    .sort();
  const entries = keys.map(
    (k) => `${JSON.stringify(k)}:${canonicalizeReleaseReceiptPayload(rec[k])}`,
  );
  return `{${entries.join(",")}}`;
}

function isPemFormattedKey(raw: string): boolean {
  const trimmed = raw.trim();
  return trimmed.startsWith("-----BEGIN ") && trimmed.includes("-----END ");
}

function isPemPublicKeyOnly(raw: string): boolean {
  const trimmed = raw.trim();
  return trimmed.startsWith("-----BEGIN PUBLIC KEY-----");
}

function normalizeCommitSha(raw: string, fieldName = "git_commit"): string {
  const normalized = typeof raw === "string" ? raw.trim().toLowerCase() : "";
  if (!COMMIT_SHA_RE.test(normalized) || /^0{40}$/.test(normalized)) {
    throw new ValidationError(
      `Pole ${fieldName} musi być poprawnym niezerowym 40-znakowym skrótem SHA.`,
    );
  }
  return normalized;
}

function deduplicateLanes(lanes: readonly ExecutionLane[]): ExecutionLane[] {
  const seen = new Set<ExecutionLane>();
  const ordered: ExecutionLane[] = [];
  for (const canonical of ALL_FOUR_SOLVER_LANES) {
    if (lanes.includes(canonical)) {
      seen.add(canonical);
      ordered.push(canonical);
    }
  }
  for (const lane of lanes) {
    if (!seen.has(lane)) {
      seen.add(lane);
      ordered.push(lane);
    }
  }
  return ordered;
}

export function signReleaseQualificationReceipt(
  payload: ReleaseQualificationReceiptPayloadInput,
  signingSecretOrPrivateKeyPem: string,
): ReleaseQualificationReceiptV1 {
  const keyMaterial =
    typeof signingSecretOrPrivateKeyPem === "string"
      ? signingSecretOrPrivateKeyPem.trim()
      : "";
  if (!keyMaterial) {
    throw new ValidationError("Brak klucza podpisującego ReleaseQualificationReceipt.v1.");
  }

  const gitCommit = normalizeCommitSha(payload.git_commit);
  const rawSnapshot =
    typeof payload.source_snapshot_sha256 === "string" && payload.source_snapshot_sha256.trim()
      ? payload.source_snapshot_sha256.trim().toLowerCase()
      : null;
  if (rawSnapshot !== null && !SHA256_HEX_RE.test(rawSnapshot)) {
    throw new ValidationError(
      "Pole source_snapshot_sha256 musi być 64-znakowym skrótem SHA-256 lub null.",
    );
  }

  const scenarios: ReleaseQualificationGateEntry[] = payload.scenarios.map((entry) => ({
    scenario_id: entry.scenario_id,
    version_id: entry.version_id,
    package_sha256: entry.package_sha256,
    lab_run_id: entry.lab_run_id,
    attempt_id: entry.attempt_id ?? null,
    verdict: entry.verdict,
    fidelity_status: entry.fidelity_status ?? null,
    visual_hygiene: entry.visual_hygiene ?? null,
    covered_lanes: [...entry.covered_lanes],
    executed_commit_sha: entry.executed_commit_sha.trim().toLowerCase(),
  }));

  const coveredLanes = payload.covered_lanes
    ? deduplicateLanes(payload.covered_lanes)
    : deduplicateLanes(scenarios.flatMap((s) => s.covered_lanes));

  const useEd25519 = isPemFormattedKey(keyMaterial);
  const signatureAlgorithm: "hmac-sha256" | "ed25519" = useEd25519 ? "ed25519" : "hmac-sha256";

  const unsignedReceipt: Omit<ReleaseQualificationReceiptV1, "signature"> = {
    schema_version: "fullmagvalid/release-qualification-receipt-v1",
    receipt_id:
      typeof payload.receipt_id === "string" && payload.receipt_id.trim()
        ? payload.receipt_id.trim()
        : `rqr_${randomUUID().replace(/-/g, "").slice(0, 16)}`,
    git_commit: gitCommit,
    source_snapshot_sha256: rawSnapshot,
    qualified_at:
      typeof payload.qualified_at === "string" && payload.qualified_at.trim()
        ? payload.qualified_at.trim()
        : new Date().toISOString(),
    hub_origin:
      typeof payload.hub_origin === "string" && payload.hub_origin.trim()
        ? payload.hub_origin.trim()
        : null,
    covered_lanes: coveredLanes,
    scenarios,
    signature_algorithm: signatureAlgorithm,
    key_id:
      typeof payload.key_id === "string" && payload.key_id.trim()
        ? payload.key_id.trim()
        : null,
  };

  const canonicalBytes = Buffer.from(canonicalizeReleaseReceiptPayload(unsignedReceipt), "utf8");
  let signatureHex: string;

  if (useEd25519) {
    if (isPemPublicKeyOnly(keyMaterial)) {
      throw new ValidationError(
        "Do podpisania ReleaseQualificationReceipt.v1 w trybie ed25519 wymagany jest klucz prywatny PEM.",
      );
    }
    const privateKey = createPrivateKey(keyMaterial);
    if (privateKey.asymmetricKeyType !== "ed25519") {
      throw new ValidationError(
        `Niewspierany typ klucza asymetrycznego '${String(privateKey.asymmetricKeyType)}' (oczekiwano ed25519).`,
      );
    }
    signatureHex = cryptoSign(null, canonicalBytes, privateKey).toString("hex");
  } else {
    signatureHex = createHmac("sha256", keyMaterial).update(canonicalBytes).digest("hex");
  }

  return {
    ...unsignedReceipt,
    signature: signatureHex,
  };
}

export function verifyReleaseQualificationReceiptSignature(
  receipt: ReleaseQualificationReceiptV1,
  publicKeyOrSecret: string,
): boolean {
  try {
    if (!receipt || typeof receipt !== "object") return false;
    if (receipt.schema_version !== "fullmagvalid/release-qualification-receipt-v1") return false;
    if (typeof receipt.git_commit !== "string" || !COMMIT_SHA_RE.test(receipt.git_commit)) {
      return false;
    }
    if (/^0{40}$/.test(receipt.git_commit)) return false;
    if (
      typeof receipt.signature !== "string" ||
      receipt.signature.length === 0 ||
      receipt.signature.length % 2 !== 0 ||
      !HEX_RE.test(receipt.signature)
    ) {
      return false;
    }

    const keyMaterial = typeof publicKeyOrSecret === "string" ? publicKeyOrSecret.trim() : "";
    if (!keyMaterial) return false;

    const { signature, ...unsignedReceipt } = receipt;
    const canonicalBytes = Buffer.from(canonicalizeReleaseReceiptPayload(unsignedReceipt), "utf8");

    if (receipt.signature_algorithm === "ed25519") {
      if (!isPemFormattedKey(keyMaterial)) return false;
      const publicKey = createPublicKey(keyMaterial);
      if (publicKey.asymmetricKeyType !== "ed25519") return false;
      const sigBuf = Buffer.from(signature, "hex");
      return cryptoVerify(null, canonicalBytes, publicKey, sigBuf);
    }

    if (receipt.signature_algorithm === "hmac-sha256") {
      // Prevent algorithm-confusion attacks where an Ed25519 public PEM is reused as an HMAC secret.
      if (isPemFormattedKey(keyMaterial)) return false;
      const expectedHex = createHmac("sha256", keyMaterial).update(canonicalBytes).digest("hex");
      const actualBuf = Buffer.from(signature.toLowerCase(), "utf8");
      const expectedBuf = Buffer.from(expectedHex.toLowerCase(), "utf8");
      if (actualBuf.length !== expectedBuf.length) return false;
      return timingSafeEqual(actualBuf, expectedBuf);
    }

    return false;
  } catch {
    return false;
  }
}

function resolveVariantLane(variant: StudyVariantConfigRecord): ExecutionLane {
  const disc = variant.spec.discretization === "fem" ? "fem" : "fdm";
  const dev = variant.spec.device === "gpu" ? "gpu" : "cpu";
  return `${disc}_${dev}` as ExecutionLane;
}

function resolveEnabledFullmagVariants(version: ScenarioVersionRecord): StudyVariantConfigRecord[] {
  return (version.default_variants ?? []).filter(
    (v) => v.enabled !== false && v.spec?.engine !== "mumax3",
  );
}

function resolveRequiredSolverLanes(version: ScenarioVersionRecord): ExecutionLane[] {
  const enabledFullmagVariants = resolveEnabledFullmagVariants(version);
  if (enabledFullmagVariants.length > 0) {
    return deduplicateLanes(enabledFullmagVariants.map(resolveVariantLane));
  }
  if (
    version.requested_lane &&
    version.requested_lane !== "auto" &&
    (ALL_FOUR_SOLVER_LANES as readonly string[]).includes(version.requested_lane)
  ) {
    return [version.requested_lane];
  }
  return [...ALL_FOUR_SOLVER_LANES];
}

function resolveRunEffectiveLane(run: LabRunRecord): ExecutionLane | null {
  if (run.resolved_lane && run.resolved_lane !== "auto") {
    return run.resolved_lane;
  }
  if (run.resolved_solver_spec && run.resolved_solver_spec.engine !== "mumax3") {
    const disc = run.resolved_solver_spec.discretization === "fem" ? "fem" : "fdm";
    const dev = run.resolved_solver_spec.device === "gpu" ? "gpu" : "cpu";
    return `${disc}_${dev}` as ExecutionLane;
  }
  if (run.requested_lane && run.requested_lane !== "auto") {
    return run.requested_lane;
  }
  if (run.requested_solver_spec && run.requested_solver_spec.engine !== "mumax3") {
    const disc = run.requested_solver_spec.discretization === "fem" ? "fem" : "fdm";
    const dev = run.requested_solver_spec.device === "gpu" ? "gpu" : "cpu";
    return `${disc}_${dev}` as ExecutionLane;
  }
  return null;
}

function doesRunMatchRequiredVariant(
  run: LabRunRecord,
  variant: StudyVariantConfigRecord,
  sameLaneSiblings: readonly StudyVariantConfigRecord[],
): boolean {
  const expectedLane = resolveVariantLane(variant);
  if (resolveRunEffectiveLane(run) !== expectedLane) {
    return false;
  }

  const expectedVariantId = variant.variant_id?.trim() || variant.spec?.variant_id?.trim() || null;
  const runVariantId = run.requested_solver_spec?.variant_id?.trim() || null;
  if (runVariantId && expectedVariantId && runVariantId !== expectedVariantId) {
    return false;
  }

  const runPrecision =
    run.resolved_solver_spec?.precision ??
    run.requested_solver_spec?.precision ??
    run.precision ??
    null;
  if (variant.spec.precision && runPrecision && runPrecision !== variant.spec.precision) {
    return false;
  }

  const expectedFemDemag = variant.spec.fem_demag ?? null;
  const runFemDemag =
    run.resolved_solver_spec?.fem_demag ??
    run.requested_solver_spec?.fem_demag ??
    null;
  if (variant.spec.discretization === "fem" && expectedFemDemag && runFemDemag && runFemDemag !== expectedFemDemag) {
    return false;
  }

  // When multiple enabled variants share the same lane (e.g. fdm-gpu-fp64 + fdm-gpu-fp32
  // or fem-cpu-robin + fem-cpu-fk), require explicit variant_id or distinguishing spec fields
  // so a single untagged lane run can never satisfy multiple distinct variants.
  if (sameLaneSiblings.length > 1 && !(runVariantId && expectedVariantId && runVariantId === expectedVariantId)) {
    const siblingsDifferInPrecision = sameLaneSiblings.some(
      (other) => other !== variant && other.spec.precision !== variant.spec.precision,
    );
    if (siblingsDifferInPrecision && !runPrecision) {
      return false;
    }
    const siblingsDifferInFemDemag = sameLaneSiblings.some(
      (other) => other !== variant && (other.spec.fem_demag ?? null) !== expectedFemDemag,
    );
    if (siblingsDifferInFemDemag && !runFemDemag) {
      return false;
    }
    const hasSpecEquivalentSibling = sameLaneSiblings.some(
      (other) =>
        other !== variant &&
        other.spec.precision === variant.spec.precision &&
        (other.spec.fem_demag ?? null) === expectedFemDemag,
    );
    if (hasSpecEquivalentSibling) {
      return false;
    }
  }

  return true;
}

/**
 * A study with a declared sweep qualifies on its finest declared point. Coarser points skip
 * the `finest_only` limits, so accepting one would release a study whose finest point failed.
 */
function isQualifyingSweepPoint(run: LabRunRecord, version: ScenarioVersionRecord): boolean {
  const sweep = version.manifest.default_sweep;
  if (!sweep) return true;
  const spec = run.requested_solver_spec;
  return (
    spec?.sweep_param_name === sweep.param_name &&
    spec.sweep_param_numeric === sweep.points[sweep.points.length - 1]!.value
  );
}

function scenarioRequiresVisualGuardian(version: ScenarioVersionRecord): boolean {
  const policy = version.ui_guardian_policy;
  if (!policy) return false;
  return (
    policy.quick_on_every_stage === true ||
    (Array.isArray(policy.full_matrix_stages) && policy.full_matrix_stages.length > 0)
  );
}

function isVisualHygieneAcceptable(
  hygiene: VisualHygieneVerdict | null | undefined,
  options?: {
    readonly failOnWarning?: boolean;
    readonly requiresGuardian?: boolean;
  },
): boolean {
  if (hygiene === "failed") return false;
  if (hygiene === "warning") {
    return options?.failOnWarning !== true;
  }
  if (hygiene === "clean") return true;
  if (hygiene === "not_applicable" || hygiene === null || hygiene === undefined) {
    return options?.requiresGuardian !== true;
  }
  return false;
}

export function evaluateReleaseQualification(
  store: TestLabStore,
  options: { readonly gitCommit: string },
): ReleaseQualificationEvaluation {
  const gitCommit = normalizeCommitSha(options.gitCommit);

  const allScenarios = store
    .listScenarios({ include_archived: false })
    .filter((sc) => !sc.archived_at && sc.status !== "archived" && sc.catalog_tier === "release_gate");

  if (allScenarios.length === 0) {
    return {
      ok: false,
      git_commit: gitCommit,
      covered_lanes: [],
      scenarios: [],
      blocked_gates: [
        {
          scenario_id: "*",
          version_id: null,
          reason: "NO_RELEASE_GATE_SCENARIOS",
          detail: "Brak aktywnych scenariuszy z catalog_tier = 'release_gate' w katalogu Huba.",
          missing_lanes: [],
        },
      ],
    };
  }

  const gateEntries: ReleaseQualificationGateEntry[] = [];
  const blockedGates: BlockedReleaseGateItem[] = [];

  for (const scenario of allScenarios) {
    const versionId = scenario.active_version_id ?? scenario.latest_version_id;
    const version = store.getVersion(versionId);
    if (!version) {
      blockedGates.push({
        scenario_id: scenario.scenario_id,
        version_id: versionId ?? null,
        reason: "MISSING_SCENARIO_VERSION",
        detail: `Brak wersji '${String(versionId)}' dla scenariusza '${scenario.scenario_id}'.`,
        missing_lanes: [],
      });
      continue;
    }

    const candidateRuns = store
      .listCompletedRunsForScenarioCommit(scenario.scenario_id, gitCommit)
      .filter(
        (run) =>
          run.version_id === version.version_id &&
          run.solver_engine !== "mumax3" &&
          isQualifyingSweepPoint(run, version) &&
          !run.target_dirty &&
          run.executed_worktree_state !== "dirty" &&
          !run.commit_mismatch &&
          (run.executed_commit_sha ?? run.target_commit)?.toLowerCase() === gitCommit,
      );

    if (version.mode === "ui") {
      const latest = candidateRuns[0];
      if (!latest) {
        blockedGates.push({
          scenario_id: scenario.scenario_id,
          version_id: version.version_id,
          reason: "MISSING_CLEAN_RUN_ON_COMMIT",
          detail: `Brak czystego ukończonego przebiegu UI na commicie ${gitCommit.slice(0, 12)}.`,
          missing_lanes: [],
        });
        continue;
      }
      if (latest.verdict !== "passed") {
        blockedGates.push({
          scenario_id: scenario.scenario_id,
          version_id: version.version_id,
          reason: "VERDICT_NOT_PASSED",
          detail: `Ostatni przebieg UI '${latest.lab_run_id}' zakończył się werdyktem '${String(latest.verdict)}'.`,
          missing_lanes: [],
        });
        continue;
      }
      const latestAttempt = latest.attempts[latest.attempts.length - 1] ?? null;
      const effectiveHygiene = latest.visual_hygiene ?? latestAttempt?.visual_hygiene ?? null;
      const failOnWarning = version.ui_guardian_policy?.fail_on_warning === true;
      const requiresGuardian = scenarioRequiresVisualGuardian(version);
      if (!isVisualHygieneAcceptable(effectiveHygiene, { failOnWarning, requiresGuardian })) {
        const reason =
          effectiveHygiene === "failed"
            ? "VISUAL_HYGIENE_FAILED"
            : effectiveHygiene === "warning"
              ? "VISUAL_HYGIENE_WARNING_ESCALATED"
              : "VISUAL_HYGIENE_MISSING";
        const detail =
          reason === "VISUAL_HYGIENE_MISSING"
            ? `Scenariusz wymaga polityki GuardianSuite, ale przebieg UI '${latest.lab_run_id}' zwrócił visual_hygiene = '${String(effectiveHygiene)}'.`
            : `Strażnik jakości wizualnej UI zgłosił visual_hygiene = '${String(effectiveHygiene)}'.`;
        blockedGates.push({
          scenario_id: scenario.scenario_id,
          version_id: version.version_id,
          reason,
          detail,
          missing_lanes: [],
        });
        continue;
      }
      const lane = resolveRunEffectiveLane(latest);
      gateEntries.push({
        scenario_id: scenario.scenario_id,
        version_id: version.version_id,
        package_sha256: version.package_sha256,
        lab_run_id: latest.lab_run_id,
        attempt_id: latestAttempt?.attempt_id ?? null,
        verdict: "passed",
        fidelity_status: latest.fidelity_status ?? null,
        visual_hygiene: effectiveHygiene ?? "not_applicable",
        covered_lanes: lane ? [lane] : [],
        executed_commit_sha: gitCommit,
      });
      continue;
    }

    if (version.target === "fullmag-solver") {
      const enabledVariants = resolveEnabledFullmagVariants(version);
      const requiredLanes = resolveRequiredSolverLanes(version);
      const requiresStrictFidelity =
        version.source_kind === "mx3" || enabledVariants.length > 1 || requiredLanes.length > 1;
      const missingLanesRaw: ExecutionLane[] = [];
      const missingVariants: string[] = [];
      const badReasons: string[] = [];
      const winningRuns: LabRunRecord[] = [];

      if (enabledVariants.length > 0) {
        const variantsByLane = new Map<ExecutionLane, StudyVariantConfigRecord[]>();
        for (const variant of enabledVariants) {
          const lane = resolveVariantLane(variant);
          const group = variantsByLane.get(lane) ?? [];
          group.push(variant);
          variantsByLane.set(lane, group);
        }

        for (const variant of enabledVariants) {
          const reqLane = resolveVariantLane(variant);
          const variantLabel = variant.variant_id?.trim() || variant.spec?.variant_id?.trim() || reqLane;
          const sameLaneSiblings = variantsByLane.get(reqLane) ?? [variant];
          const variantRun = candidateRuns.find((r) =>
            doesRunMatchRequiredVariant(r, variant, sameLaneSiblings),
          );
          if (!variantRun) {
            missingLanesRaw.push(reqLane);
            missingVariants.push(variantLabel);
            continue;
          }
          if (variantRun.verdict !== "passed") {
            missingLanesRaw.push(reqLane);
            missingVariants.push(variantLabel);
            badReasons.push(`${variantLabel}(${reqLane}):verdict=${String(variantRun.verdict)}`);
            continue;
          }
          const fid: FidelityStatusKind | null = variantRun.fidelity_status ?? null;
          const fidelityOk = requiresStrictFidelity
            ? fid === "verified"
            : fid === "verified" || fid === "not_applicable" || fid === null;
          if (!fidelityOk) {
            missingLanesRaw.push(reqLane);
            missingVariants.push(variantLabel);
            badReasons.push(`${variantLabel}(${reqLane}):fidelity_status=${String(fid)}`);
            continue;
          }
          winningRuns.push(variantRun);
        }
      } else {
        for (const reqLane of requiredLanes) {
          const laneRun = candidateRuns.find((r) => resolveRunEffectiveLane(r) === reqLane);
          if (!laneRun) {
            missingLanesRaw.push(reqLane);
            continue;
          }
          if (laneRun.verdict !== "passed") {
            missingLanesRaw.push(reqLane);
            badReasons.push(`${reqLane}:verdict=${String(laneRun.verdict)}`);
            continue;
          }
          const fid: FidelityStatusKind | null = laneRun.fidelity_status ?? null;
          const fidelityOk = requiresStrictFidelity
            ? fid === "verified"
            : fid === "verified" || fid === "not_applicable" || fid === null;
          if (!fidelityOk) {
            missingLanesRaw.push(reqLane);
            badReasons.push(`${reqLane}:fidelity_status=${String(fid)}`);
            continue;
          }
          winningRuns.push(laneRun);
        }
      }

      const missingLanes = deduplicateLanes(missingLanesRaw);
      if (missingLanes.length > 0 || missingVariants.length > 0 || winningRuns.length === 0) {
        blockedGates.push({
          scenario_id: scenario.scenario_id,
          version_id: version.version_id,
          reason:
            badReasons.length > 0
              ? "SOLVER_LANE_VERDICT_OR_FIDELITY_FAILED"
              : "MISSING_REQUIRED_SOLVER_LANES",
          detail:
            badReasons.length > 0
              ? `Niezaliczone warianty/tory solvera: ${badReasons.join(", ")}.`
              : missingVariants.length > 0
                ? `Brak kwalifikacji dla wymaganych wariantów solvera: ${missingVariants.join(", ")}.`
                : `Brak kwalifikacji na wymaganych torach solvera: ${missingLanes.join(", ")}.`,
          missing_lanes: missingLanes,
          ...(missingVariants.length > 0 ? { missing_variants: missingVariants } : {}),
        });
        continue;
      }

      const primaryRun = winningRuns[0]!;
      const latestAttempt = primaryRun.attempts[primaryRun.attempts.length - 1] ?? null;
      gateEntries.push({
        scenario_id: scenario.scenario_id,
        version_id: version.version_id,
        package_sha256: version.package_sha256,
        lab_run_id: primaryRun.lab_run_id,
        attempt_id: latestAttempt?.attempt_id ?? null,
        verdict: "passed",
        fidelity_status: requiresStrictFidelity
          ? "verified"
          : (primaryRun.fidelity_status ?? "not_applicable"),
        visual_hygiene: "not_applicable",
        covered_lanes: requiredLanes,
        executed_commit_sha: gitCommit,
      });
      continue;
    }

    // Unit / external CI / repository command gates (e.g. target = 'fullmag-repo-unit' or 'github-actions')
    const latest = candidateRuns[0];
    if (!latest) {
      blockedGates.push({
        scenario_id: scenario.scenario_id,
        version_id: version.version_id,
        reason: "MISSING_CLEAN_RUN_ON_COMMIT",
        detail: `Brak czystego przebiegu kwalifikacyjnego dla '${scenario.scenario_id}' na commicie ${gitCommit.slice(0, 12)}.`,
        missing_lanes: [],
      });
      continue;
    }
    if (latest.verdict !== "passed") {
      blockedGates.push({
        scenario_id: scenario.scenario_id,
        version_id: version.version_id,
        reason: "VERDICT_NOT_PASSED",
        detail: `Ostatni przebieg '${latest.lab_run_id}' ma werdykt '${String(latest.verdict)}'.`,
        missing_lanes: [],
      });
      continue;
    }
    const latestAttempt = latest.attempts[latest.attempts.length - 1] ?? null;
    const lane = resolveRunEffectiveLane(latest);
    gateEntries.push({
      scenario_id: scenario.scenario_id,
      version_id: version.version_id,
      package_sha256: version.package_sha256,
      lab_run_id: latest.lab_run_id,
      attempt_id: latestAttempt?.attempt_id ?? null,
      verdict: "passed",
      fidelity_status: latest.fidelity_status ?? null,
      visual_hygiene: latest.visual_hygiene ?? null,
      covered_lanes: lane ? [lane] : [],
      executed_commit_sha: gitCommit,
    });
  }

  return {
    ok: blockedGates.length === 0,
    git_commit: gitCommit,
    covered_lanes: deduplicateLanes(gateEntries.flatMap((g) => g.covered_lanes)),
    scenarios: gateEntries,
    blocked_gates: blockedGates,
  };
}
