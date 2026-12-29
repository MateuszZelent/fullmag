import { describe, expect, it } from "vitest";

import { stageDescription, stageRecoveryMessage } from "./stageRecoveryPresentation";

describe("stage recovery presentation", () => {
  it("distinguishes a failed Poisson rollback from a setup change", () => {
    const changed = "Poisson demag operator dependencies changed; setup must be rebuilt before apply";
    const failed = stageRecoveryMessage(
      "Stage relax failed: projected-gradient BB relaxation failed to restore previous state after direct trial energy-difference failure: " +
      "upload_magnetization: H_eff refresh failed: Poisson demag operator is unavailable after dependency invalidation; original error: " + changed,
    );
    expect(failed).toContain("Poisson");
    expect(failed).toContain("could not restore the previous state");
    expect(failed).toContain("verified saved state");
    expect(failed).toContain("FMR");
    expect(stageRecoveryMessage(changed)).toContain("needs a new setup");
    expect(stageRecoveryMessage(changed)).not.toContain("could not restore");
    expect(stageRecoveryMessage("unknown Poisson error")).toBe("unknown Poisson error");
  });

  it.each([
    "dependencies changed", "is unavailable after dependency invalidation", "lifecycle is incomplete",
  ])("keeps the CPU rollback warning when the Poisson operator %s", (reason) => {
    const cause = "Poisson demag operator " + reason + "; setup must be rebuilt";
    const failed = stageRecoveryMessage(
      "nonlinear-CG relaxation failed to restore state after exhausted Armijo line search: " +
      "upload_magnetization: H_eff refresh failed: " + cause,
    );
    expect(failed).toContain("could not restore the previous state");
    expect(failed).toContain("FMR");
    expect(stageRecoveryMessage(cause)).not.toContain("could not restore");
  });

  it("explains Armijo failures without asserting mesh defects or convergence", () => {
    const message = stageRecoveryMessage(
      "RunError: projected-gradient BB relaxation failed Armijo line search after 20 backtracks; previous state restored; " +
      "armijo_device=cpu accepted_step=22 armijo_reason=non_descent renormalized_nodes=13454 current_torque_apm=2.771026e-2 torque_tolerance_apm=3.0e-3",
    );
    expect(message).toContain("PG-BB (CPU)");
    expect(message).toContain("after 20 reductions");
    expect(message).toContain("after normalization");
    expect(message).toContain("Rounding may");
    expect(message).toContain("step was 22");
    expect(message).toContain("0.02771 A/m");
    expect(message).toContain("0.003 A/m");
    expect(message).toContain("Equilibrium is unconfirmed");
    expect(message).not.toContain("mesh");
  });

  it("distinguishes rejected trials from halvings when PG-BB tried a second direction", () => {
    const message = stageRecoveryMessage(
      "projected-gradient BB relaxation failed Armijo line search after 40 backtracks; previous state restored; " +
      "armijo_device=cpu accepted_step=55 armijo_reason=non_descent raw_gradient_restart=1 rejected_attempts=42",
    );
    expect(message).toContain("after 40 reductions");
    expect(message).toContain("42 trials");
    expect(message).toContain("unpreconditioned gradient");
    expect(message).toContain("step was 55");
    expect(message).toContain("Equilibrium is unconfirmed");
    expect(stageRecoveryMessage("GPU nonlinear-CG failed Armijo line search after 40 backtracks; rejected_attempts=42"))
      .not.toContain("unpreconditioned gradient");
  });

  it("keeps a restored but unconverged state distinct from an equilibrium for FMR", () => {
    const message = stageRecoveryMessage(
      "projected-gradient BB relaxation failed Armijo line search after 40 backtracks; previous state restored; " +
      "armijo_device=cpu accepted_step=177 armijo_reason=non_descent raw_gradient_restart=1 " +
      "rejected_attempts=42 current_torque_apm=0.20456350234731094 torque_tolerance_apm=0.003",
    );
    expect(message).toContain("step was 177");
    expect(message).toContain("0.20456 A/m");
    expect(message).toContain("0.003 A/m");
    expect(message).toContain("restored the previous state");
    expect(message).toContain("Do not use this state as the equilibrium for FMR");
    expect(stageRecoveryMessage("session store writer is busy")).not.toContain("FMR");
  });

  it("distinguishes unchanged trials, energy bounds and unsuccessful rollback", () => {
    const gpu = "GPU nonlinear-CG failed Armijo line search after 90 backtracks; ";
    expect(stageRecoveryMessage(gpu + "armijo_reason=uncertain")).toContain("overlaps");
    expect(stageRecoveryMessage(gpu + "armijo_reason=insufficient")).toContain("missed");
    expect(stageRecoveryMessage(gpu + "armijo_reason=nonfinite")).toContain("invalid numerical");
    const skipped = stageRecoveryMessage(gpu + "armijo_reason=unchanged armijo_increment_rhs_j=1e-32");
    expect(skipped).toContain("NCG (GPU)");
    expect(skipped).toContain("unchanged");
    expect(stageRecoveryMessage(gpu + "accepted_step=0")).toContain("No step was accepted");
    expect(stageRecoveryMessage(gpu + "armijo_reason=zero_threshold")).toContain("rounded to zero");
    expect(skipped).not.toContain("after normalization");
    const failed = stageRecoveryMessage("GPU nonlinear-CG failed to restore previous device state after exhausted Armijo line search; original error: " + gpu);
    expect(failed).toContain("could not restore");
    expect(failed).not.toContain("restored the previous state");
    expect(stageRecoveryMessage("nonlinear-CG relaxation failed to restore state after exhausted Armijo line search: bad state")).toContain("could not restore");
    const other = "accepted Armijo proof is invalid";
    expect(stageRecoveryMessage(other)).toBe(other);
  });

  it("handles old records without guessing the accepted step or blaming normalization", () => {
    const legacy = stageRecoveryMessage(
      "nonlinear-CG relaxation failed Armijo line search after 90 backtracks; previous state restored; " +
      "armijo_increment_rhs_j=5.48388005146785543e-35 current_torque_apm=nan torque_tolerance_apm=3e-3",
    );
    expect(legacy).toContain("after normalization");
    expect(legacy).toContain("restored the previous state");
    expect(legacy).not.toMatch(/Rounding may|step was|NaN|A\/m|CPU|GPU/);
  });

  it("distinguishes session contention at launch from a failed numerical step", () => {
    const failure = "timed out waiting for current inventory during accepted worker launch (store_writer_busy_observations=3579): session store writer is busy";
    expect(stageRecoveryMessage(failure)).toContain("session store stayed busy");
    expect(stageRecoveryMessage(failure.replace("3579", "0"))).toContain("timed out");
  });

  it("identifies the affected store without blaming the last observed writer", () => {
    const busy = "session store writer is busy: root=`/host-ledger/ledger`, conflict=native descriptor, " +
      "observed_owner_pid=22885, observed_owner_released=true: session store writer is busy";
    const launch = "timed out waiting for current inventory during accepted worker launch " +
      "(store_writer_busy_observations=5044, transient_gpu_inventory_observations=0, expired_sample_observations=0): ";
    const message = stageRecoveryMessage(launch + busy);
    expect(message).toContain("Worker startup timed out");
    expect(message).toContain("resource ledger");
    expect(message).toContain("5044 times");
    expect(message).toContain("solver did not start");
    expect(message).not.toMatch(/22885|session store|GPU memory|Armijo/);
    const session = busy.replace("/host-ledger/ledger", "/state/runs/docker-all/session-store");
    expect(stageRecoveryMessage(launch + session)).toContain("session store stayed busy");
    const zero = launch.replace("5044", "0") + busy;
    expect(stageRecoveryMessage(zero)).toEqual(zero);
    expect(stageRecoveryMessage(busy)).toEqual(busy);
  });

  it("reports a preparation timeout before a worker can start, without assuming a retry count", () => {
    const reason = "FEM preparer exited with code 1\npreparation launch validation deadline elapsed: " +
      "open host resource ledger for accepted FEM preparation: session store writer is busy";
    const message = stageRecoveryMessage(reason);
    expect(message).toContain("FEM preparation timed out");
    expect(message).toContain("resource ledger");
    expect(message).toContain("solver did not start");
    expect(message).not.toMatch(/observed|\d|Worker startup/);
    const other = reason.replace("session store writer is busy", "invalid lease");
    expect(stageRecoveryMessage(other)).toBe(other);
  });

  it("distinguishes a missing GPU identity from a memory budget failure", () => {
    const message = stageRecoveryMessage(
      "k0_poisson_airbox_gpu_attestation_unavailable; native solve error: session_scoped_gpu_context_identity_unavailable",
    );
    expect(message).toContain("GPU context");
    expect(message).not.toContain("memory");
    expect(stageRecoveryMessage("cudss_peak_memory_budget_exceeded")).toContain("VRAM");
  });

  it("explains native crashes without diagnosing an unproven out-of-memory event", () => {
    expect(stageRecoveryMessage("signal: 9 (SIGKILL)")).toContain("was killed");
    expect(stageRecoveryMessage("exit status: 137")).toContain("code 137");
    expect(stageRecoveryMessage("signal: 11 (SIGSEGV)")).toContain("invalid memory access");
    expect(stageRecoveryMessage("signal: 6 (SIGABRT)")).toContain("aborted");
    expect(stageRecoveryMessage("signal: 9 (SIGKILL)")).not.toContain("out of memory");
    expect(stageDescription("script-execution-" + "b".repeat(64), "time_evolution")).toBe("Time evolution");
  });

  it("preserves unfamiliar messages and operator-provided labels", () => {
    const reason = "The solver stopped after a numerical error.";
    expect(stageRecoveryMessage(reason)).toBe(reason);
    expect(stageDescription("relax-equilibrium", "relax")).toBe("Relax · relax-equilibrium");
    expect(stageDescription("custom stage", null)).toBe("custom stage");
  });

  it("keeps generated identifiers out of the main label without losing the stage kind", () => {
    const id = "script-execution-" + "a".repeat(64);
    expect(stageDescription(id, "eigenmodes")).toBe("Eigensolve");
    expect(stageDescription(id, null)).toBe(id);
    expect(stageDescription("script-execution-demo", "relax")).toBe("Relax · script-execution-demo");
  });
});
