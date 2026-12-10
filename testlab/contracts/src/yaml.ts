import type { ScenarioAssertion, ScenarioInputRef, ScenarioManifestV1, UiLocator } from "./types.js";

function quoteYamlScalar(value: string): string {
  if (
    value === "" ||
    /^[\s]|[\s]$/.test(value) ||
    /[:#\[\]{}&*!|>'"%@`,?]/.test(value) ||
    /^[-?]($|\s)/.test(value) ||
    /^(true|false|null|yes|no|on|off|~|[+-]?(\.inf|\.nan)|[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?|0[xXoObB][0-9a-fA-F_]+)$/i.test(
      value,
    ) ||
    value.includes("\n") ||
    value.includes("\r")
  ) {
    return JSON.stringify(value);
  }
  return value;
}

function formatLocatorInline(locator: UiLocator): string {
  if ("test_id" in locator) {
    return `{ test_id: ${quoteYamlScalar(locator.test_id)} }`;
  }
  if (locator.name !== undefined && locator.name !== "") {
    return `{ role: ${quoteYamlScalar(locator.role)}, name: ${quoteYamlScalar(locator.name)} }`;
  }
  return `{ role: ${quoteYamlScalar(locator.role)} }`;
}

function serializeInput(input: ScenarioInputRef): string[] {
  const lines: string[] = [];
  if (input.input_id) {
    lines.push(`  - input_id: ${quoteYamlScalar(input.input_id)}`);
    lines.push(`    path: ${quoteYamlScalar(input.path)}`);
  } else {
    lines.push(`  - path: ${quoteYamlScalar(input.path)}`);
  }
  lines.push(`    sha256: ${quoteYamlScalar(input.sha256)}`);
  if (input.source) {
    lines.push(`    source: ${quoteYamlScalar(input.source)}`);
  }
  if (input.description) {
    lines.push(`    description: ${quoteYamlScalar(input.description)}`);
  }
  return lines;
}

function serializeAssertion(assertion: ScenarioAssertion): string[] {
  const lines: string[] = [
    `  - assertion_id: ${quoteYamlScalar(assertion.assertion_id)}`,
    `    step_id: ${quoteYamlScalar(assertion.step_id)}`,
    `    kind: ${assertion.kind}`,
  ];

  switch (assertion.kind) {
    case "ui.visible":
      lines.push(`    locator: ${formatLocatorInline(assertion.locator)}`);
      lines.push(`    expected: ${assertion.expected ? "true" : "false"}`);
      break;
    case "ui.text":
      lines.push(`    locator: ${formatLocatorInline(assertion.locator)}`);
      lines.push(`    expected: ${quoteYamlScalar(assertion.expected)}`);
      break;
    case "ui.value":
      lines.push(`    locator: ${formatLocatorInline(assertion.locator)}`);
      lines.push(
        `    expected: ${
          typeof assertion.expected === "number"
            ? String(assertion.expected)
            : JSON.stringify(assertion.expected)
        }`,
      );
      break;
    case "solver.completed":
      if (assertion.expected_profile) {
        lines.push(`    expected_profile: ${quoteYamlScalar(assertion.expected_profile)}`);
      }
      break;
    case "numeric.close":
      lines.push(`    actual:`);
      lines.push(`      artifact: ${quoteYamlScalar(assertion.actual.artifact)}`);
      lines.push(`      field: ${quoteYamlScalar(assertion.actual.field)}`);
      lines.push(`    reference:`);
      if (assertion.reference.sha256) {
        lines.push(`      sha256: ${quoteYamlScalar(assertion.reference.sha256)}`);
      }
      lines.push(`      field: ${quoteYamlScalar(assertion.reference.field)}`);
      if (assertion.reference.source) {
        lines.push(`      source: ${quoteYamlScalar(assertion.reference.source)}`);
      }
      if (assertion.reference.oracle_run_id) {
        lines.push(`      oracle_run_id: ${quoteYamlScalar(assertion.reference.oracle_run_id)}`);
      }
      if (assertion.reference.oracle_artifact_path) {
        lines.push(
          `      oracle_artifact_path: ${quoteYamlScalar(assertion.reference.oracle_artifact_path)}`,
        );
      }
      if (assertion.reference.oracle_artifact_sha256) {
        lines.push(
          `      oracle_artifact_sha256: ${quoteYamlScalar(assertion.reference.oracle_artifact_sha256)}`,
        );
      }
      if (assertion.expected_value !== undefined && assertion.expected_value !== null) {
        lines.push(`    expected_value: ${assertion.expected_value}`);
      }
      if (assertion.norm) {
        lines.push(`    norm: ${assertion.norm}`);
      }
      if (assertion.source_line !== undefined && assertion.source_line !== null) {
        lines.push(`    source_line: ${assertion.source_line}`);
      }
      lines.push(`    unit: ${quoteYamlScalar(assertion.unit)}`);
      lines.push(`    atol: ${assertion.atol}`);
      lines.push(`    rtol: ${assertion.rtol}`);
      break;
    case "parity.close":
      lines.push(`    actual:`);
      lines.push(`      artifact: ${quoteYamlScalar(assertion.actual.artifact)}`);
      lines.push(`      field: ${quoteYamlScalar(assertion.actual.field)}`);
      lines.push(`    baseline:`);
      lines.push(`      source: ${assertion.baseline.source}`);
      if (assertion.baseline.variant_id) {
        lines.push(`      variant_id: ${quoteYamlScalar(assertion.baseline.variant_id)}`);
      }
      lines.push(`      field: ${quoteYamlScalar(assertion.baseline.field)}`);
      if (assertion.norm) {
        lines.push(`    norm: ${assertion.norm}`);
      }
      if (assertion.source_line !== undefined && assertion.source_line !== null) {
        lines.push(`    source_line: ${assertion.source_line}`);
      }
      lines.push(`    unit: ${quoteYamlScalar(assertion.unit)}`);
      lines.push(`    atol: ${assertion.atol}`);
      lines.push(`    rtol: ${assertion.rtol}`);
      break;
  }

  if (assertion.description) {
    lines.push(`    description: ${quoteYamlScalar(assertion.description)}`);
  }

  return lines;
}

/**
 * Serializes a validated ScenarioManifestV1 into canonical `testlab/v1` YAML.
 * Omits `ui_scope` completely for `solver_headless` as required by the specification.
 */
export function canonicalizeScenarioYaml(manifest: ScenarioManifestV1): string {
  const lines: string[] = [
    `schema_version: ${manifest.schema_version}`,
    `scenario_id: ${quoteYamlScalar(manifest.scenario_id)}`,
    `title: ${quoteYamlScalar(manifest.title)}`,
  ];

  if (manifest.goal && manifest.goal.trim().length > 0) {
    lines.push(`goal: ${quoteYamlScalar(manifest.goal.trim())}`);
  }

  lines.push(`mode: ${manifest.mode}`);
  if (manifest.mode === "ui" && manifest.ui_scope) {
    lines.push(`ui_scope: ${manifest.ui_scope}`);
  }
  lines.push(`entrypoint: ${manifest.entrypoint}`);
  lines.push(`target: ${quoteYamlScalar(manifest.target)}`);
  lines.push(`profile: ${quoteYamlScalar(manifest.profile)}`);
  lines.push(`timeout_s: ${manifest.timeout_s}`);

  if (manifest.inputs.length === 0) {
    lines.push("inputs: []");
  } else {
    lines.push("inputs:");
    for (const input of manifest.inputs) {
      lines.push(...serializeInput(input));
    }
  }

  lines.push("steps:");
  for (const step of manifest.steps) {
    lines.push(`  - step_id: ${quoteYamlScalar(step.step_id)}`);
    lines.push(`    action: ${quoteYamlScalar(step.action)}`);
  }

  lines.push("assertions:");
  for (const assertion of manifest.assertions) {
    lines.push(...serializeAssertion(assertion));
  }

  return `${lines.join("\n")}\n`;
}
