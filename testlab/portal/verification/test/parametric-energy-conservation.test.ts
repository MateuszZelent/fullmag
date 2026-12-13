import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  ENERGY_RATIO_CERTIFICATE,
  evaluateParametricEnergyConservation,
  PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE,
  verifyEnergyRatio,
  type EnergyConservationSpec,
  type StageEnergyBoundary,
} from "../dist/index.js";

describe("evaluateParametricEnergyConservation", () => {
  it("accepts single-stage autonomous alpha=0 conservation across all 4 lanes and arbitrary geometry with demag, DMI, cubic anisotropy, and static Zeeman", () => {
    for (const [discretization, device] of [
      ["fdm", "cpu"],
      ["fdm", "gpu"],
      ["fdm_multilayer", "gpu"],
      ["fem", "cpu"],
      ["fem", "gpu"],
    ] as const) {
      const spec: EnergyConservationSpec = {
        max_relative_drift: 1e-6,
        ms_max_a_per_m: 800e3,
        v_mag_m3: 64e-24,
        discretization,
        device,
        precision: "double",
      };
      const stages: readonly StageEnergyBoundary[] = [
        {
          stage_id: "stage_cons",
          run_id: `run-${discretization}-${device}`,
          discretization,
          device,
          precision: "double",
          sample_count: 50,
          start: { time: 0, e_total: 2.400000e-18, mx: 0.6, my: 0.8, mz: 0.0 },
          end: { time: 1e-9, e_total: 2.400001e-18, mx: -0.6, my: 0.8, mz: 0.0 },
          model: {
            alpha: 0,
            temperature_K: 0,
            time_dependent_drive: false,
            spin_driven: false,
            precessional: true,
            terms: [
              "exchange",
              "uniaxial_anisotropy",
              "cubic_anisotropy",
              "demag",
              "dmi",
              "rotated_dmi",
              "static_zeeman",
            ],
          },
        },
      ];
      const res = evaluateParametricEnergyConservation(spec, stages);
      assert.equal(
        res.passed,
        true,
        `Expected pass for ${discretization}/${device}, got reason=${String(res.reason)}`,
      );
      assert.equal(res.reason, null);
      assert.equal(res.check.check_id, PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE);
      assert.equal(res.check.passed, true);
      assert.ok(res.energy_drift_rel !== null && res.energy_drift_rel < 1e-6);
    }
  });

  it("handles zero initial energy safely via magnetostatic scale 0.5 * mu0 * Ms_max^2 * V_mag and rejects drift exceedance or non-autonomous drives", () => {
    const zeroInit = evaluateParametricEnergyConservation(
      { max_relative_drift: 1e-6, ms_max_a_per_m: 800e3, v_mag_m3: 64e-24 },
      [
        {
          stage_id: "s1",
          start: { time: 0, e_total: 0 },
          end: { time: 5e-10, e_total: 1e-24 },
          model: { alpha: 0, temperature_K: 0, time_dependent_drive: false, spin_driven: false },
        },
      ],
    );
    assert.equal(zeroInit.passed, true);
    assert.ok(zeroInit.energy_drift_rel !== null && Number.isFinite(zeroInit.energy_drift_rel));

    const tooMuchDrift = evaluateParametricEnergyConservation(
      { max_relative_drift: 1e-6, ms_max_a_per_m: 800e3, v_mag_m3: 64e-24 },
      [
        {
          stage_id: "s1",
          start: { time: 0, e_total: 2.4e-18 },
          end: { time: 5e-10, e_total: 5.0e-17 },
          model: { alpha: 0, temperature_K: 0, time_dependent_drive: false, spin_driven: false },
        },
      ],
    );
    assert.equal(tooMuchDrift.passed, false);
    assert.equal(tooMuchDrift.reason, "relative_drift_exceeded");

    for (const [override, expectedReason] of [
      [{ alpha: 0.05 }, "non_zero_damping"],
      [{ temperature_K: 300 }, "thermal_noise_active"],
      [{ time_dependent_drive: true }, "time_dependent_drive_active"],
      [{ spin_driven: true }, "spin_torque_active"],
    ] as const) {
      const bad = evaluateParametricEnergyConservation(
        { max_relative_drift: 1e-3, ms_max_a_per_m: 800e3, v_mag_m3: 64e-24 },
        [
          {
            stage_id: "s1",
            start: { time: 0, e_total: 2.4e-18 },
            end: { time: 5e-10, e_total: 2.4e-18 },
            model: {
              alpha: 0,
              temperature_K: 0,
              time_dependent_drive: false,
              spin_driven: false,
              ...override,
            },
          },
        ],
      );
      assert.equal(bad.passed, false);
      assert.equal(bad.reason, expectedReason);
    }
  });

  it("supports backward-compatible two-stage energy_ratio_R on arbitrary FEM/FDM geometry without 32x20x6 nm restriction", () => {
    const stages: readonly StageEnergyBoundary[] = [
      {
        stage_id: "damped_ref",
        run_id: "run-fem-damped",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        start: { time: 0, e_total: 1.0e-18 },
        end: { time: 1e-9, e_total: -3.0e-18 },
        e_total_samples: [1.0e-18, -1.5e-18, -3.0e-18],
        model: { alpha: 0.5, temperature_K: 0, time_dependent_drive: false, spin_driven: false },
      },
      {
        stage_id: "undamped_test",
        run_id: "run-fem-undamped",
        discretization: "fem",
        device: "gpu",
        precision: "double",
        start: { time: 0, e_total: 1.0e-18 },
        end: { time: 1e-9, e_total: 1.000004e-18 },
        model: { alpha: 0, temperature_K: 0, time_dependent_drive: false, spin_driven: false },
      },
    ];
    const spec: EnergyConservationSpec = {
      require_damped_reference_stage: true,
      max_energy_ratio_R: 1e-5,
      ms_max_a_per_m: 1.2e6,
      v_mag_m3: 250e-24,
      discretization: "fem",
      device: "gpu",
      precision: "double",
    };
    const twoStage = evaluateParametricEnergyConservation(spec, stages);
    assert.equal(twoStage.passed, true);
    assert.ok(
      twoStage.energy_ratio_R !== null && Math.abs(twoStage.energy_ratio_R - 1e-6) < 1e-12,
    );

    // Also delegates cleanly through verifyEnergyRatio when energyConservationSpec is provided
    const cert = verifyEnergyRatio({
      target: "run-fem-undamped",
      resolved: { engine: "fullmag", discretization: "fem", device: "gpu", precision: "double" },
      requestedIntegrator: "rk4",
      requestedStepSeconds: null,
      checks: [],
      observables: { energy_ratio_R: twoStage.energy_ratio_R },
      series: null,
      energyConservationSpec: spec,
      parametricStages: stages,
    });
    assert.equal(cert.check_id, ENERGY_RATIO_CERTIFICATE);
    assert.equal(cert.passed, true);

    const nonDissipative = evaluateParametricEnergyConservation(
      {
        require_damped_reference_stage: true,
        max_energy_ratio_R: 1e-5,
        ms_max_a_per_m: 1.2e6,
        v_mag_m3: 250e-24,
      },
      [
        {
          stage_id: "damped_ref",
          run_id: "run-1",
          start: { time: 0, e_total: 1.0e-18 },
          end: { time: 1e-9, e_total: 1.5e-18 },
          model: { alpha: 0.5, temperature_K: 0, time_dependent_drive: false, spin_driven: false },
        },
        {
          stage_id: "undamped_test",
          run_id: "run-2",
          start: { time: 0, e_total: 1.0e-18 },
          end: { time: 1e-9, e_total: 1.0e-18 },
          model: { alpha: 0, temperature_K: 0, time_dependent_drive: false, spin_driven: false },
        },
      ],
    );
    assert.equal(nonDissipative.passed, false);
    assert.equal(nonDissipative.reason, "damped_stage_no_dissipation");
  });

  it("fails closed with missing_stage_model when stage.model is omitted and verifies series.stage_boundaries end-to-end via verifyEnergyRatio", () => {
    const missingModel = evaluateParametricEnergyConservation(
      { max_relative_drift: 1e-5, ms_max_a_per_m: 800e3, v_mag_m3: 64e-24 },
      [
        {
          stage_id: "unmodeled_stage",
          start: { time: 0, e_total: 2.4e-18 },
          end: { time: 1e-9, e_total: 2.4e-18 },
        },
      ],
    );
    assert.equal(missingModel.passed, false);
    assert.equal(missingModel.reason, "missing_stage_model");

    const missingModelViaVerify = verifyEnergyRatio({
      target: "run-unmodeled",
      resolved: { engine: "fullmag", discretization: "fem", device: "cpu", precision: "double" },
      requestedIntegrator: "rk4",
      requestedStepSeconds: null,
      checks: [],
      observables: {},
      series: {
        x_label: "t",
        x_unit: "s",
        x: [0, 1e-9],
        stage_boundaries: [
          {
            stage_id: "unmodeled_stage",
            run_id: "run-unmodeled",
            start: { time: 0, e_total: 2.4e-18 },
            end: { time: 1e-9, e_total: 2.4e-18 },
          },
        ],
      },
      energyConservationSpec: { max_relative_drift: 1e-5 },
    });
    assert.equal(missingModelViaVerify.passed, false);
    assert.equal(missingModelViaVerify.observed, "missing_stage_model");

    // End-to-end series.stage_boundaries consumption (without parametricStages) for [damped_prep, undamped] with max_relative_drift only
    const seriesOnlyCert = verifyEnergyRatio({
      target: "run-fem-2",
      resolved: { engine: "fullmag", discretization: "fem", device: "gpu", precision: "double" },
      requestedIntegrator: "rk4",
      requestedStepSeconds: null,
      checks: [],
      observables: { energy_drift_rel: 4.166666e-7 },
      series: {
        x_label: "t",
        x_unit: "s",
        x: [0, 1e-9, 2e-9],
        stage_boundaries: [
          {
            stage_id: "damped_prep",
            run_id: "run-fem-1",
            discretization: "fem",
            device: "gpu",
            precision: "double",
            sample_count: 20,
            start: { time: 0, e_total: 3.0e-18 },
            end: { time: 1e-9, e_total: 2.4e-18 },
            e_total_samples: [3.0e-18, 2.6e-18, 2.4e-18],
            model: {
              alpha: 0.5,
              temperature_K: 0,
              time_dependent_drive: false,
              spin_driven: false,
              precessional: true,
              ms_max_a_per_m: 800e3,
              v_mag_m3: 64e-24,
            },
          },
          {
            stage_id: "undamped_main",
            run_id: "run-fem-2",
            discretization: "fem",
            device: "gpu",
            precision: "double",
            sample_count: 20,
            start: { time: 0, e_total: 2.400000e-18 },
            end: { time: 1e-9, e_total: 2.400001e-18 },
            e_total_samples: [2.400000e-18, 2.4000005e-18, 2.400001e-18],
            model: {
              alpha: 0,
              temperature_K: 0,
              time_dependent_drive: false,
              spin_driven: false,
              precessional: true,
              ms_max_a_per_m: 800e3,
              v_mag_m3: 64e-24,
            },
          },
        ],
      },
      energyConservationSpec: { max_relative_drift: 1e-5 },
    });
    assert.equal(seriesOnlyCert.check_id, ENERGY_RATIO_CERTIFICATE);
    assert.equal(seriesOnlyCert.passed, true);
  });
});
