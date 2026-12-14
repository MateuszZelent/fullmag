import type { CampaignDagNodeRecord, SolverDevice } from "@testlab/contracts";

export function formatCommitOrRunKey(key: string | null | undefined): string {
  const value = key?.trim();
  if (!value) return "—";
  if (!value.startsWith("run:")) return value.replace(/\.+$/, "").slice(0, 8) || "—";
  const id = value.replace(/^(?:run:)+/, "").replace(/^run_/, "");
  return id ? `Próba ${id.slice(0, 8)}` : "—";
}

/** A sweep can run the same named variant with multiple step sizes. */
export function distinguishSeriesLabels<T extends { readonly label: string; readonly run_id: string }>(
  channels: readonly T[],
) {
  const counts = new Map<string, number>();
  for (const { label } of channels) counts.set(label, (counts.get(label) ?? 0) + 1);
  return channels.map(channel => counts.get(channel.label) === 1 ? channel : {
    ...channel, label: `${channel.label} · ${formatCommitOrRunKey(`run:${channel.run_id}`)}`,
  });
}

/** Entries are ordered oldest first. Prefer a reference older than the selected result. */
export function comparisonPair(keys: readonly string[], a: string, b: string): [string, string] {
  const requestedA = keys.includes(a) ? a : "";
  const result = keys.includes(b) ? b : keys.findLast(k => k !== requestedA) ?? keys.at(-1) ?? "";
  const reference = requestedA && requestedA !== result ? requestedA :
    keys[keys.indexOf(result) - 1] ?? keys.find(k => k !== result) ?? "";
  return [reference, result];
}

/** Select real data positions, including both ends whenever their labels fit. */
export function axisTickIndices(count: number, width: number, spacing: number): number[] {
  if (count < 1) return [];
  if (count === 1 || width < spacing) return [count - 1];
  const stride = Math.max(1, Math.ceil((count - 1) * spacing / width));
  const intervals = Math.max(1, Math.floor((count - 1) / stride));
  return Array.from({ length: intervals + 1 }, (_, i) => Math.round(i * (count - 1) / intervals));
}

export function convergenceMetricLabel(metric: string | null | undefined): string {
  const field = metric?.trim().replace(/^(?:errors?|err|błąd)(?:[_\s.-]+|$)/i, "");
  return field ? `Błąd ${field}` : "Błąd";
}

export function describeDevice(
  actual: SolverDevice | null | undefined,
  requested: SolverDevice | null | undefined,
  gpuModel?: string | null,
) {
  return {
    label: actual === "cpu" ? "CPU" : actual === "gpu"
      ? gpuModel ? `GPU · ${gpuModel}` : "GPU"
      : "Brak potwierdzenia",
    intent: requested && requested !== actual ? `Żądano ${requested.toUpperCase()}` : null,
  };
}

export function isFailedNode(node: Partial<CampaignDagNodeRecord>): boolean {
  return node.status === "failed" || node.verdict === "failed" || node.fidelity_status === "diverged" ||
    node.physics_verdict === "failed" || node.physics_verdict === "blocked_by_fidelity" ||
    node.execution_status === "failed" || node.execution_status === "infra_error" ||
    node.execution_status === "timed_out";
}

export function nearestDagNode(
  nodes: readonly { readonly x: number; readonly y: number }[], current: number, key: string,
): number {
  const origin = nodes[current];
  if (!origin) return current;
  if (key === "Home") return 0;
  if (key === "End") return nodes.length - 1;
  const horizontal = key === "ArrowLeft" || key === "ArrowRight";
  if (!horizontal && key !== "ArrowUp" && key !== "ArrowDown") return current;
  const sign = key === "ArrowRight" || key === "ArrowDown" ? 1 : -1;
  let best = current;
  let distance = Infinity;
  for (const [index, node] of nodes.entries()) {
    const dx = node.x - origin.x;
    const dy = node.y - origin.y;
    const forward = sign * (horizontal ? dx : dy);
    if (forward <= 0) continue;
    const score = forward + 2 * Math.abs(horizontal ? dy : dx);
    if (score < distance) {
      best = index;
      distance = score;
    }
  }
  return best;
}
