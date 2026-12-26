export function stageDescription(id: string, kind?: string | null): string {
  const name = kind?.trim();
  if (!name) return id;
  const labels: Record<string, string> = {
    eigensolve: "Eigensolve",
    eigenmodes: "Eigensolve",
    time_evolution: "Time evolution",
    relax: "Relax",
    relaxation: "Relax",
  };
  const label = labels[name.toLowerCase()] ?? name;
  return /^script-execution-[a-f0-9]{64}$/.test(id) ? label : [label, id].join(" · ");
}

function armijoRecoveryMessage(message: string): string | null {
  const match = /\bfailed Armijo line search after (\d+) backtracks\b/i.exec(message);
  if (/failed to restore (?:previous device )?state after exhausted Armijo line search/i.test(message) ||
    (match && /\bfailed to restore\b/i.test(message.slice(0, match.index)))) {
    return "Relaxation stopped during the Armijo line search. The solver could not restore the previous state. Check Technical details before restarting from a verified saved state.";
  }
  if (!match) return null;
  const diagnostic = message.slice(match.index);
  const fields = new Map(Array.from(
    diagnostic.matchAll(/\b([a-z_]+)=([^\s;,]+)/g),
    ([, key, value]) => [key ?? "", value ?? ""] as const,
  ));
  const step = fields.get("accepted_step");
  const solver = /\b(GPU )?(projected-gradient BB|nonlinear-CG)(?: relaxation)? $/i.exec(
    message.slice(0, match.index),
  );
  const method = solver ? (solver[2]?.toLowerCase() === "nonlinear-cg" ? "NCG" : "PG-BB") : "Relaxation";
  const device = solver?.[1] ? "GPU" : fields.get("armijo_device") === "cpu" ? "CPU" : "";
  const parts = [
    `${method}${device ? ` (${device})` : ""} stopped after ${match[1]} reductions of the trial step. The solver could not confirm a sufficient decrease in energy.`,
  ];
  if (method === "PG-BB" && device === "CPU" && fields.get("raw_gradient_restart") === "1") {
    const attempts = fields.get("rejected_attempts");
    parts.push("The solver also tried the unpreconditioned gradient.");
    if (attempts && /^[1-9]\d*$/.test(attempts)) {
      parts.push(`It rejected ${attempts} trials across both directions.`);
    }
  }
  const reason = fields.get("armijo_reason");
  if (reason === "unchanged") {
    parts.push("The last trial left every active magnetic vector unchanged at the working precision.");
  } else if (reason === "uncertain") {
    parts.push("The initial energy estimate overlaps the required decrease within its numerical error.");
  } else if (reason === "zero_threshold") {
    parts.push("The required energy change was zero or rounded to zero at the working precision.");
  } else if (reason === "insufficient") {
    parts.push("The measured energy change missed the Armijo threshold.");
  } else if (reason === "nonfinite") {
    parts.push("The last energy check returned invalid numerical values.");
  } else if (reason === "non_descent" ||
    (!reason && Number(fields.get("armijo_increment_rhs_j")) > 0)) {
    parts.push("The recorded change in magnetization does not predict an energy decrease after normalization.");
    if (Number(fields.get("renormalized_nodes")) > 0) {
      parts.push("Renormalizing the starting vectors alone changes some of their stored values. Rounding may limit further progress.");
    }
  }
  if (step === "0") parts.push("No step was accepted before this stop.");
  else if (step && /^\d+$/.test(step)) parts.push(`Last accepted step was ${step}.`);
  const torque = Number(fields.get("current_torque_apm"));
  const limit = Number(fields.get("torque_tolerance_apm"));
  if (Number.isFinite(torque) && torque >= 0 && Number.isFinite(limit) && limit > 0) {
    parts.push(`Maximum torque ${Number(torque.toPrecision(5))} A/m. Target ${Number(limit.toPrecision(5))} A/m.`);
  }
  if (/\bprevious (?:device )?state restored\b/i.test(diagnostic)) {
    parts.push("The solver restored the previous state.");
  }
  parts.push("Equilibrium is unconfirmed. Do not use this state as the equilibrium for FMR. Review the torque history and field accuracy before retrying.");
  return parts.join(" ");
}

function launchContentionMessage(message: string): string | null {
  const preparation = message.includes("preparation launch validation deadline elapsed");
  const count = /\bstore_writer_busy_observations=([1-9]\d*)\b/.exec(message)?.[1];
  const worker = count && message.includes("timed out waiting for current inventory during accepted worker launch");
  if (!(preparation || worker) || !/session store writer is busy/i.test(message)) return null;

  // The host ledger and the session store share the same writer error type.
  // The observed owner may already have released its lock by the time we read it.
  const ledger = /\bhost resource ledger\b|\broot=`[^\n`]*[\\/]host-ledger[\\/]ledger`/i.test(message);
  const reason = ledger ? "The last check found the resource ledger busy." : "The session store stayed busy.";
  const phase = preparation ? "FEM preparation" : "Worker startup";
  const observations = worker ? ` Fullmag observed a busy store ${count} ${count === "1" ? "time" : "times"}.` : "";
  return `${phase} timed out during launch validation. ${reason}${observations} The solver did not start. Wait for writes to finish before retrying this stage.`;
}

export function stageRecoveryMessage(message: string): string {
  if (/Poisson demag operator (?:dependencies changed|is unavailable after dependency invalidation|lifecycle is incomplete)/i.test(message)) {
    if (/failed to restore (?:the )?(?:previous )?(?:device )?state\b/i.test(message)) {
      return "Relaxation stopped because the Poisson solver for the demagnetizing field lost its setup. Fullmag could not restore the previous state. Restart from a verified saved state. Do not use this result as the equilibrium for FMR.";
    }
    return "The Poisson solver for the demagnetizing field needs a new setup. Review the technical details and restart the stage from a verified saved state.";
  }
  const armijo = armijoRecoveryMessage(message);
  if (armijo) return armijo;
  const contention = launchContentionMessage(message);
  if (contention) return contention;
  if (/\bsession_scoped_gpu_context_identity_unavailable\b/.test(message)) {
    return "Fullmag could not verify the GPU context for this session. Check GPU access before retrying this stage.";
  }
  if (/\bcudss_peak_memory_budget_exceeded\b/.test(message)) {
    return "cuDSS needs more GPU memory than the current budget allows. Check free VRAM and the GPU memory limit before retrying.";
  }
  if (/\bSIGKILL\b/.test(message)) {
    return "The solver process was killed by the system or another process. Check the available memory and resource limits before continuing.";
  }
  if (/\bexit (?:code|status):? 137\b/i.test(message)) {
    return "The solver exited with code 137. Check available memory and the process logs before continuing.";
  }
  if (/\bSIGSEGV\b/.test(message)) {
    return "The solver stopped after an invalid memory access. The study is paused. Review the technical details before retrying.";
  }
  if (/\bSIGABRT\b/.test(message)) {
    return "The solver aborted the calculation. Review the solver message in Technical details before retrying.";
  }
  return message;
}
