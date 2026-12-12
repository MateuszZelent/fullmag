import { createHash } from "node:crypto";

import type {
  ScenarioVersionDiffRecord,
  ScenarioVersionRecord,
  VersionDiffLine,
} from "@testlab/contracts";

function computeLineDiff(beforeText: string, afterText: string): VersionDiffLine[] {
  const a = beforeText ? beforeText.split(/\r?\n/) : [];
  const b = afterText ? afterText.split(/\r?\n/) : [];
  const m = a.length;
  const n = b.length;

  // Classic DP LCS bounded cleanly for scenario manifests & scripts.
  const dp: number[][] = Array.from({ length: m + 1 }, () => new Array<number>(n + 1).fill(0));
  for (let i = m - 1; i >= 0; i -= 1) {
    for (let j = n - 1; j >= 0; j -= 1) {
      if (a[i] === b[j]) {
        dp[i]![j] = dp[i + 1]![j + 1]! + 1;
      } else {
        dp[i]![j] = Math.max(dp[i + 1]![j]!, dp[i]![j + 1]!);
      }
    }
  }

  const lines: VersionDiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (a[i] === b[j]) {
      lines.push({ type: "context", line: a[i]! });
      i += 1;
      j += 1;
    } else if (dp[i + 1]![j]! >= dp[i]![j + 1]!) {
      lines.push({ type: "remove", line: a[i]! });
      i += 1;
    } else {
      lines.push({ type: "add", line: b[j]! });
      j += 1;
    }
  }
  while (i < m) {
    lines.push({ type: "remove", line: a[i]! });
    i += 1;
  }
  while (j < n) {
    lines.push({ type: "add", line: b[j]! });
    j += 1;
  }
  return lines;
}

export function buildScenarioVersionDiff(params: {
  readonly target: ScenarioVersionRecord;
  readonly targetEntrypointSource: string;
  readonly base: ScenarioVersionRecord | null;
  readonly baseEntrypointSource: string;
}): ScenarioVersionDiffRecord {
  const { target, base } = params;

  const metadataChanges: Array<{ field: string; before: unknown; after: unknown }> = [];
  if (base) {
    const fields: Array<[string, unknown, unknown]> = [
      ["title", base.manifest.title, target.manifest.title],
      ["goal", base.goal, target.goal],
      ["ui_scope", base.ui_scope, target.ui_scope],
      ["target", base.target, target.target],
      ["profile", base.profile, target.profile],
      ["timeout_s", base.timeout_s, target.timeout_s],
    ];
    for (const [field, before, after] of fields) {
      if (before !== after) {
        metadataChanges.push({ field, before, after });
      }
    }
  }

  const baseSteps = new Map((base?.manifest.steps ?? []).map((s) => [s.step_id, s.action]));
  const targetSteps = new Map(target.manifest.steps.map((s) => [s.step_id, s.action]));
  const stepsAdded: string[] = [];
  const stepsRemoved: string[] = [];
  const stepsModified: string[] = [];

  for (const [id, action] of targetSteps) {
    if (!baseSteps.has(id)) {
      stepsAdded.push(id);
    } else if (baseSteps.get(id) !== action) {
      stepsModified.push(id);
    }
  }
  for (const id of baseSteps.keys()) {
    if (!targetSteps.has(id)) {
      stepsRemoved.push(id);
    }
  }

  const baseAssertions = new Map(
    (base?.manifest.assertions ?? []).map((a) => [a.assertion_id, JSON.stringify(a)]),
  );
  const targetAssertions = new Map(
    target.manifest.assertions.map((a) => [a.assertion_id, JSON.stringify(a)]),
  );
  const assertionsAdded: string[] = [];
  const assertionsRemoved: string[] = [];
  const assertionsModified: string[] = [];

  for (const [id, serialized] of targetAssertions) {
    if (!baseAssertions.has(id)) {
      assertionsAdded.push(id);
    } else if (baseAssertions.get(id) !== serialized) {
      assertionsModified.push(id);
    }
  }
  for (const id of baseAssertions.keys()) {
    if (!targetAssertions.has(id)) {
      assertionsRemoved.push(id);
    }
  }

  const criteriaChanged =
    base !== null &&
    (assertionsAdded.length > 0 ||
      assertionsRemoved.length > 0 ||
      assertionsModified.length > 0 ||
      base.ui_scope !== target.ui_scope);

  return {
    scenario_id: target.scenario_id,
    target_version_id: target.version_id,
    base_version_id: base?.version_id ?? null,
    criteria_changed: criteriaChanged,
    metadata_changes: metadataChanges,
    steps_summary: {
      added: stepsAdded,
      removed: stepsRemoved,
      modified: stepsModified,
    },
    assertions_summary: {
      added: assertionsAdded,
      removed: assertionsRemoved,
      modified: assertionsModified,
    },
    yaml_diff: computeLineDiff(base?.manifest_yaml ?? "", target.manifest_yaml),
    entrypoint_diff: computeLineDiff(params.baseEntrypointSource, params.targetEntrypointSource),
  };
}

export function computeCriteriaDiffHash(diff: ScenarioVersionDiffRecord): string {
  const canonical = JSON.stringify({
    scenario_id: diff.scenario_id,
    base_version_id: diff.base_version_id,
    target_version_id: diff.target_version_id,
    criteria_changed: diff.criteria_changed,
    assertions_summary: {
      added: [...diff.assertions_summary.added].sort(),
      removed: [...diff.assertions_summary.removed].sort(),
      modified: [...diff.assertions_summary.modified].sort(),
    },
    yaml_diff: diff.yaml_diff,
  });
  return createHash("sha256").update(canonical, "utf8").digest("hex");
}
