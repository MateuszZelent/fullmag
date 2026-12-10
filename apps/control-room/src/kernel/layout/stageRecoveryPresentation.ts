export function stageDescription(id: string, kind?: string | null): string {
  const name = kind?.trim();
  if (!name) return id;
  const labels: Record<string, string> = {
    eigensolve: "Eigensolve",
    eigenmodes: "Eigensolve",
    relax: "Relax",
    relaxation: "Relax",
  };
  const label = labels[name.toLowerCase()] ?? name;
  return /^script-execution-[a-f0-9]{64}$/.test(id) ? label : [label, id].join(" · ");
}

export function stageRecoveryMessage(message: string): string {
  if (/\bsession_scoped_gpu_context_identity_unavailable\b/.test(message)) {
    return "Fullmag could not verify the GPU context for this session. Check GPU access before retrying this stage.";
  }
  if (/\bcudss_peak_memory_budget_exceeded\b/.test(message)) {
    return "cuDSS needs more GPU memory than the current budget allows. Check free VRAM and the GPU memory limit before retrying.";
  }
  return message;
}
