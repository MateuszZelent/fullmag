import YAML from "yaml";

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
    `    step_id: ${quoteYamlScalar(assertion.step_id ?? "solve")}`,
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
        lines.push(
          `    expected_value: ${
            Array.isArray(assertion.expected_value)
              ? `[${assertion.expected_value.join(", ")}]`
              : assertion.expected_value
          }`,
        );
      }
      if (assertion.norm) {
        lines.push(`    norm: ${assertion.norm}`);
      }
      if (assertion.tolerance_profile) {
        lines.push(`    tolerance_profile: ${assertion.tolerance_profile}`);
      }
      if (assertion.apply_on_sweep) {
        lines.push(`    apply_on_sweep: ${assertion.apply_on_sweep}`);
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
      if (assertion.tolerance_profile) {
        lines.push(`    tolerance_profile: ${assertion.tolerance_profile}`);
      }
      if (assertion.apply_on_sweep) {
        lines.push(`    apply_on_sweep: ${assertion.apply_on_sweep}`);
      }
      if (assertion.source_line !== undefined && assertion.source_line !== null) {
        lines.push(`    source_line: ${assertion.source_line}`);
      }
      lines.push(`    unit: ${quoteYamlScalar(assertion.unit)}`);
      lines.push(`    atol: ${assertion.atol}`);
      lines.push(`    rtol: ${assertion.rtol}`);
      break;
    case "series.close":
      lines.push(`    metric: ${quoteYamlScalar(assertion.metric)}`);
      lines.push(`    unit: ${quoteYamlScalar(assertion.unit)}`);
      if (assertion.artifact) {
        lines.push(`    artifact: ${quoteYamlScalar(assertion.artifact)}`);
      }
      lines.push(`    baseline_source: ${assertion.baseline_source}`);
      if (assertion.baseline_variant_id) {
        lines.push(`    baseline_variant_id: ${quoteYamlScalar(assertion.baseline_variant_id)}`);
      }
      lines.push(`    max_rel_l2: ${assertion.max_rel_l2}`);
      lines.push(`    max_linf: ${assertion.max_linf}`);
      if (assertion.max_lag_s !== undefined && assertion.max_lag_s !== null) {
        lines.push(`    max_lag_s: ${assertion.max_lag_s}`);
      }
      if (assertion.max_switch_time_err_s !== undefined && assertion.max_switch_time_err_s !== null) {
        lines.push(`    max_switch_time_err_s: ${assertion.max_switch_time_err_s}`);
      }
      if (assertion.min_domain_coverage !== undefined && assertion.min_domain_coverage !== null) {
        lines.push(`    min_domain_coverage: ${assertion.min_domain_coverage}`);
      }
      if (assertion.tolerance_profile) {
        lines.push(`    tolerance_profile: ${assertion.tolerance_profile}`);
      }
      if (assertion.apply_on_sweep) {
        lines.push(`    apply_on_sweep: ${assertion.apply_on_sweep}`);
      }
      break;
    case "field3d.close":
      lines.push(`    quantity: ${quoteYamlScalar(assertion.quantity)}`);
      lines.push(`    baseline_source: ${assertion.baseline_source}`);
      if (assertion.baseline_variant_id) {
        lines.push(`    baseline_variant_id: ${quoteYamlScalar(assertion.baseline_variant_id)}`);
      }
      if (assertion.artifact) {
        lines.push(`    artifact: ${quoteYamlScalar(assertion.artifact)}`);
      }
      if (assertion.stage_id) {
        lines.push(`    stage_id: ${quoteYamlScalar(assertion.stage_id)}`);
      }
      lines.push(`    invariance: ${assertion.invariance}`);
      if (assertion.max_rel_l2_global !== undefined && assertion.max_rel_l2_global !== null) {
        lines.push(`    max_rel_l2_global: ${assertion.max_rel_l2_global}`);
      }
      if (assertion.max_linf_global !== undefined && assertion.max_linf_global !== null) {
        lines.push(`    max_linf_global: ${assertion.max_linf_global}`);
      }
      if (assertion.max_rel_l2_interior !== undefined && assertion.max_rel_l2_interior !== null) {
        lines.push(`    max_rel_l2_interior: ${assertion.max_rel_l2_interior}`);
      }
      if (assertion.max_linf_interior !== undefined && assertion.max_linf_interior !== null) {
        lines.push(`    max_linf_interior: ${assertion.max_linf_interior}`);
      }
      if (assertion.max_core_shift_nm !== undefined && assertion.max_core_shift_nm !== null) {
        lines.push(`    max_core_shift_nm: ${assertion.max_core_shift_nm}`);
      }
      if (assertion.max_skyrmion_charge_err !== undefined && assertion.max_skyrmion_charge_err !== null) {
        lines.push(`    max_skyrmion_charge_err: ${assertion.max_skyrmion_charge_err}`);
      }
      if (assertion.max_unit_norm_defect !== undefined && assertion.max_unit_norm_defect !== null) {
        lines.push(`    max_unit_norm_defect: ${assertion.max_unit_norm_defect}`);
      }
      if (assertion.min_volume_overlap_ratio !== undefined && assertion.min_volume_overlap_ratio !== null) {
        lines.push(`    min_volume_overlap_ratio: ${assertion.min_volume_overlap_ratio}`);
      }
      if (assertion.interior_margin_cells !== undefined && assertion.interior_margin_cells !== null) {
        lines.push(`    interior_margin_cells: ${assertion.interior_margin_cells}`);
      }
      if (assertion.retain_raw_field_archive) {
        lines.push(`    retain_raw_field_archive: ${assertion.retain_raw_field_archive}`);
      }
      if (assertion.tolerance_profile) {
        lines.push(`    tolerance_profile: ${assertion.tolerance_profile}`);
      }
      if (assertion.apply_on_sweep) {
        lines.push(`    apply_on_sweep: ${assertion.apply_on_sweep}`);
      }
      break;
    case "convergence.order":
      lines.push(`    metric: ${quoteYamlScalar(assertion.metric)}`);
      if (assertion.artifact) {
        lines.push(`    artifact: ${quoteYamlScalar(assertion.artifact)}`);
      }
      lines.push(`    min_order_p: ${assertion.min_order_p}`);
      if (assertion.min_r2 !== undefined) {
        lines.push(`    min_r2: ${assertion.min_r2}`);
      }
      if (assertion.require_monotonic_tail !== undefined) {
        lines.push(`    require_monotonic_tail: ${assertion.require_monotonic_tail ? "true" : "false"}`);
      }
      if (assertion.noise_floor !== undefined && assertion.noise_floor !== null) {
        lines.push(`    noise_floor: ${assertion.noise_floor}`);
      }
      if (assertion.max_finest_error !== undefined && assertion.max_finest_error !== null) {
        lines.push(`    max_finest_error: ${assertion.max_finest_error}`);
      }
      if (assertion.max_gci_fine !== undefined && assertion.max_gci_fine !== null) {
        lines.push(`    max_gci_fine: ${assertion.max_gci_fine}`);
      }
      break;
    case "spectrum.peaks":
      lines.push(`    artifact: ${quoteYamlScalar(assertion.artifact)}`);
      if (assertion.expected_peaks_ghz && assertion.expected_peaks_ghz.length > 0) {
        lines.push(`    expected_peaks_ghz: [${assertion.expected_peaks_ghz.join(", ")}]`);
      }
      if (assertion.baseline_source) {
        lines.push(`    baseline_source: ${assertion.baseline_source}`);
      }
      if (assertion.baseline_variant_id) {
        lines.push(`    baseline_variant_id: ${quoteYamlScalar(assertion.baseline_variant_id)}`);
      }
      if (assertion.dispersion_relation) {
        lines.push(`    dispersion_relation: ${assertion.dispersion_relation}`);
      }
      lines.push(`    max_freq_err_ghz: ${assertion.max_freq_err_ghz}`);
      if (assertion.max_fwhm_rel_err !== undefined && assertion.max_fwhm_rel_err !== null) {
        lines.push(`    max_fwhm_rel_err: ${assertion.max_fwhm_rel_err}`);
      }
      if (assertion.max_damping_rel_err !== undefined && assertion.max_damping_rel_err !== null) {
        lines.push(`    max_damping_rel_err: ${assertion.max_damping_rel_err}`);
      }
      if (assertion.apply_on_sweep) {
        lines.push(`    apply_on_sweep: ${assertion.apply_on_sweep}`);
      }
      break;
    case "hysteresis.metrics":
      lines.push(`    artifact: ${quoteYamlScalar(assertion.artifact)}`);
      if (assertion.baseline_source) {
        lines.push(`    baseline_source: ${assertion.baseline_source}`);
      }
      if (assertion.hc_expected_t !== undefined && assertion.hc_expected_t !== null) {
        lines.push(`    hc_expected_t: ${assertion.hc_expected_t}`);
      }
      if (assertion.hc_atol_t !== undefined && assertion.hc_atol_t !== null) {
        lines.push(`    hc_atol_t: ${assertion.hc_atol_t}`);
      }
      if (assertion.mr_expected !== undefined && assertion.mr_expected !== null) {
        lines.push(`    mr_expected: ${assertion.mr_expected}`);
      }
      if (assertion.mr_atol !== undefined && assertion.mr_atol !== null) {
        lines.push(`    mr_atol: ${assertion.mr_atol}`);
      }
      if (assertion.ms_sat_expected !== undefined && assertion.ms_sat_expected !== null) {
        lines.push(`    ms_sat_expected: ${assertion.ms_sat_expected}`);
      }
      if (assertion.ms_sat_atol !== undefined && assertion.ms_sat_atol !== null) {
        lines.push(`    ms_sat_atol: ${assertion.ms_sat_atol}`);
      }
      if (assertion.loop_area_expected !== undefined && assertion.loop_area_expected !== null) {
        lines.push(`    loop_area_expected: ${assertion.loop_area_expected}`);
      }
      if (assertion.loop_area_rtol !== undefined && assertion.loop_area_rtol !== null) {
        lines.push(`    loop_area_rtol: ${assertion.loop_area_rtol}`);
      }
      if (assertion.heb_expected_t !== undefined && assertion.heb_expected_t !== null) {
        lines.push(`    heb_expected_t: ${assertion.heb_expected_t}`);
      }
      if (assertion.heb_atol_t !== undefined && assertion.heb_atol_t !== null) {
        lines.push(`    heb_atol_t: ${assertion.heb_atol_t}`);
      }
      if (assertion.max_branch_asymmetry !== undefined && assertion.max_branch_asymmetry !== null) {
        lines.push(`    max_branch_asymmetry: ${assertion.max_branch_asymmetry}`);
      }
      if (assertion.apply_on_sweep) {
        lines.push(`    apply_on_sweep: ${assertion.apply_on_sweep}`);
      }
      break;
    case "stochastic.ensemble":
      lines.push(`    artifact: ${quoteYamlScalar(assertion.artifact)}`);
      lines.push(`    confidence_level: ${assertion.confidence_level}`);
      if (assertion.max_ks_stat !== undefined && assertion.max_ks_stat !== null) {
        lines.push(`    max_ks_stat: ${assertion.max_ks_stat}`);
      }
      if (assertion.mean_expected !== undefined && assertion.mean_expected !== null) {
        lines.push(`    mean_expected: ${assertion.mean_expected}`);
      }
      if (assertion.mean_atol !== undefined && assertion.mean_atol !== null) {
        lines.push(`    mean_atol: ${assertion.mean_atol}`);
      }
      if (assertion.variance_expected !== undefined && assertion.variance_expected !== null) {
        lines.push(`    variance_expected: ${assertion.variance_expected}`);
      }
      if (assertion.variance_rtol !== undefined && assertion.variance_rtol !== null) {
        lines.push(`    variance_rtol: ${assertion.variance_rtol}`);
      }
      if (assertion.min_samples !== undefined && assertion.min_samples !== null) {
        lines.push(`    min_samples: ${assertion.min_samples}`);
      }
      break;
    case "perf.regression":
      if (assertion.ms_per_step_max_ratio !== undefined && assertion.ms_per_step_max_ratio !== null) {
        lines.push(`    ms_per_step_max_ratio: ${assertion.ms_per_step_max_ratio}`);
      }
      if (assertion.vram_max_ratio !== undefined && assertion.vram_max_ratio !== null) {
        lines.push(`    vram_max_ratio: ${assertion.vram_max_ratio}`);
      }
      if (assertion.max_ms_per_step !== undefined && assertion.max_ms_per_step !== null) {
        lines.push(`    max_ms_per_step: ${assertion.max_ms_per_step}`);
      }
      if (assertion.max_vram_bytes !== undefined && assertion.max_vram_bytes !== null) {
        lines.push(`    max_vram_bytes: ${assertion.max_vram_bytes}`);
      }
      if (assertion.require_same_gpu_uuid !== undefined) {
        lines.push(`    require_same_gpu_uuid: ${assertion.require_same_gpu_uuid ? "true" : "false"}`);
      }
      break;
  }

  if ("discretization_limits" in assertion && assertion.discretization_limits) {
    lines.push(`    discretization_limits: ${JSON.stringify(assertion.discretization_limits)}`);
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

  if (manifest.webgl_profile !== undefined) {
    lines.push(`webgl_profile: ${manifest.webgl_profile}`);
  }
  if (manifest.ui_seed !== undefined) {
    lines.push(YAML.stringify({ ui_seed: manifest.ui_seed }, { lineWidth: 0 }).trimEnd());
  }
  if (manifest.ui_guardian_policy !== undefined) {
    lines.push(
      YAML.stringify({ ui_guardian_policy: manifest.ui_guardian_policy }, { lineWidth: 0 }).trimEnd(),
    );
  }
  if (manifest.functional_verdict !== undefined) {
    lines.push(`functional_verdict: ${manifest.functional_verdict}`);
  }
  if (manifest.visual_hygiene !== undefined) {
    lines.push(`visual_hygiene: ${manifest.visual_hygiene}`);
  }

  if (manifest.inputs.length === 0) {
    lines.push("inputs: []");
  } else {
    lines.push("inputs:");
    for (const input of manifest.inputs) {
      lines.push(...serializeInput(input));
    }
  }

  if (manifest.default_sweep) {
    lines.push(`default_sweep: ${JSON.stringify(manifest.default_sweep)}`);
  }

  lines.push("steps:");
  for (const step of manifest.steps) {
    lines.push(`  - step_id: ${quoteYamlScalar(step.step_id)}`);
    lines.push(`    action: ${quoteYamlScalar(step.action)}`);
  }

  if (manifest.assertions.length === 0) {
    lines.push("assertions: []");
  } else {
    lines.push("assertions:");
    for (const assertion of manifest.assertions) {
      lines.push(...serializeAssertion(assertion));
    }
  }

  if (manifest.ui_stages !== undefined) {
    lines.push(YAML.stringify({ ui_stages: manifest.ui_stages }, { lineWidth: 0 }).trimEnd());
  }

  return `${lines.join("\n")}\n`;
}
