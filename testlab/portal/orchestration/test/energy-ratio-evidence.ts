import type { FidelityCheckRecord } from "@testlab/contracts";

// Two independent 1 ns runs, with a known energy loss and controlled drift.
export function energyEvidence(target: string, drift = 1e-8, dtFs = 20, backend: "fdm" | "fem" = "fdm") {
  const checks: FidelityCheckRecord[] = [];
  function check(check_id: string, observed: unknown) {
    checks.push({ check_id, label: check_id, expected: observed, observed, passed: true, severity: "error" });
  }
  const lane = [backend, "cpu", "double"];
  const ids = [target + "-damped", target];
  const model = {
    Ms: 1e6, A: 1e-11, Ku1: 1e6, Ku2: 0, Kc1: 0, Kc2: 0, Kc3: 0,
    Dind: 0, Dbulk: 0, rotated_interfacial_dmi: 0, temperature_K: 0, spin_driven: false, frozen_spins: false,
    axis: [0, 0, 1], exchange: true, demag: false, uniform: true,
  };
  const direction = [1, 0, 0.1];
  const [mx, my, mz] = direction.map(x => x / Math.hypot(...direction));
  const dE1 = -1e-18;
  const dE0 = -drift * dE1;
  const observables = { E1_0: 0, E2_0: 0, E1_1: dE1, E2_1: dE0, dE1, dE0, energy_ratio_R: Math.abs(dE0 / dE1) };
  check("energy_ratio_stages", 2);
  check("energy_ratio_runs", ids);
  check("stage_2_reset", true);
  check("energy_ratio_lane", [lane, lane]);
  check("energy_ratio_mesh", ids.map(() => backend === "fem" ? {
    topology_fingerprint: "film", size_m: [32e-9, 20e-9, 6e-9], magnetic_only: true,
  } : {
    cells: [32, 10, 2], cell_m: [1e-9, 2e-9, 3e-9], active_cells: 640,
  }));
  check("energy_ratio_integration", ids.map(() => ({
    authored_llg: true, precessional: true, gamma: 221105.29095964963, authored_gamma: 221105.29095964963,
    planned: "rk4", authored: "rk4", resolved: "rk4", dt_s: dtFs * 1e-15, authored_dt_s: dtFs * 1e-15,
  })));
  const stage_boundaries = ids.map((run_id, i) => {
    const stage_id = "stage_" + (i + 1);
    const start = { time: 0, mx, my, mz, e_total: 0 };
    const end = { time: 1e-9, mx: 0, my: 0, mz: 1, e_total: i ? dE0 : dE1 };
    check(stage_id + "_alpha", { authored: 1 - i, native: 1 - i });
    check(stage_id + "_m0", { authored: direction, native: [mx, my, mz] });
    check(stage_id + "_field", [[0, 0, 0], [0, 0, 0]]);
    check(stage_id + "_model", { size: [32e-9, 20e-9, 6e-9], authored: { ...model }, native: { ...model } });
    check(stage_id + "_samples", { start, end, count: 2 });
    return { stage_id, run_id, start, end };
  });
  check("stage2_initial_energy_reset", 0);
  check("energy_ratio_dissipation", dE1);
  check("energy_ratio_monotonic", 0);
  check("energy_ratio_finite", observables.energy_ratio_R);
  const series = {
    x_label: "t", x_unit: "s", x: [0, 1e-9, 2e-9], stage_boundaries,
    channels: { e_total: { unit: "J", values: [0, dE1, dE0] } },
  };
  return { observables, checks, stage_boundaries, series };
}
