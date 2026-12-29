import type { ExecutionProfile } from "@/kernel/api/apiTypes";
import { executionAvailabilityFor, type ExecutionAvailability } from "../model/executionAvailability";
import { newProfileDraft, type ExecutionProfileDraft } from "../model/executionProfileDraft";

export function newExecutionProfileDraft(
  source: ExecutionProfile | undefined,
  executionAvailability?: ExecutionAvailability,
): ExecutionProfileDraft {
  const nextDraft = newProfileDraft(source);
  if (!source) {
    const availability = executionAvailabilityFor(
      executionAvailability,
      nextDraft.profile.defaults.backend,
    );
    if (!availability.gpu.enabled && availability.cpu.enabled) {
      nextDraft.profile = {
        ...nextDraft.profile,
        defaults: { ...nextDraft.profile.defaults, device: "cpu" },
      };
    }
  }
  return nextDraft;
}

// A numeric suggestion is useful only for an existing, numerically versioned profile.
// The catalogue revision remains authoritative when the host publishes it.
export function suggestedProfileVersion(source: ExecutionProfile, catalog: readonly ExecutionProfile[]): string {
  const numeric = /^(0|[1-9]\d*)$/;
  if (!numeric.test(source.version)) return "";
  let latest = Number(source.version);
  for (const profile of catalog) {
    if (profile.profile_id === source.profile_id && numeric.test(profile.version)) {
      latest = Math.max(latest, Number(profile.version));
    }
  }
  return Number.isSafeInteger(latest + 1) ? String(latest + 1) : "";
}
