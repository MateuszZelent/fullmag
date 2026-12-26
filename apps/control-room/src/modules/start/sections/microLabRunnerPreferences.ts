import type { MicroLabPoolPartition } from "@/kernel/api/apiTypes";
import {
  PCSS_DEFAULT_MEMORY_GB,
  PCSS_DEFAULT_NUM_CPUS,
  PCSS_MINIMUM_MEMORY_GB,
  PCSS_MINIMUM_NUM_CPUS,
} from "@/shared/compute/pcssResourceLimits";
import type { Catalog } from "./microLabActivity";

export interface RunnerPreferences {
  readonly project: number | null;
  readonly partition: MicroLabPoolPartition | null;
  readonly name: string;
  readonly cpus: number;
  readonly memoryGb: number;
  readonly timeLimit: string;
  readonly idleSeconds: number;
}

const key = (userId: number) => `fullmag.microlab.runner.v1.${userId}`;

export function availableRunnerPartitions(catalog: Catalog | null): MicroLabPoolPartition[] {
  if (!catalog?.partitions) return [];
  return catalog.partitions.filter(
    (partition): partition is MicroLabPoolPartition =>
      partition === "standard" || partition === "proxima-cpu" || partition === "proxima",
  );
}

export function defaultRunnerPreferences(catalog: Catalog | null): RunnerPreferences {
  const partitions = availableRunnerPartitions(catalog);
  const partition = partitions.includes("standard")
    ? "standard"
    : partitions.includes("proxima-cpu")
      ? "proxima-cpu"
      : partitions[0] ?? null;
  return {
    project: catalog?.projects.length === 1 ? catalog.projects[0]!.id : null,
    partition,
    name: "Fullmag shared runner",
    cpus: PCSS_DEFAULT_NUM_CPUS,
    memoryGb: PCSS_DEFAULT_MEMORY_GB,
    timeLimit: "04:00:00",
    idleSeconds: 1800,
  };
}

// A shared link can prefill resources only. Project, credentials, idle release,
// and the decision to reserve always stay with the signed-in user.
export function runnerPreset(hash: string, catalog: Catalog | null) {
  const prefix = "#shared-runner?";
  if (!hash.startsWith(prefix)) return null;
  const params = new URLSearchParams(hash.slice(prefix.length));
  if (params.size !== 4) return null;
  const partition = availableRunnerPartitions(catalog).find(value => value === params.get("partition"));
  const number = (key: string) => {
    const value = params.get(key);
    return value && /^[1-9]\d{0,3}$/.test(value) ? Number(value) : 0;
  };
  const cpus = number("cpus");
  const memoryGb = number("memory");
  const hours = number("hours");
  if (!partition || cpus < PCSS_MINIMUM_NUM_CPUS || cpus > 128 ||
    memoryGb < PCSS_MINIMUM_MEMORY_GB || memoryGb > 1024 || hours < 1 || hours > 168) return null;
  return { partition, cpus, memoryGb, timeLimit: `${String(hours).padStart(2, "0")}:00:00` };
}

function parse(value: unknown, catalog: Catalog | null): RunnerPreferences | null {
  if (!value || typeof value !== "object") return null;
  const candidate = value as Partial<RunnerPreferences>;
  const partitions = availableRunnerPartitions(catalog);
  if (
    !(candidate.project === null || Number.isInteger(candidate.project)) ||
    typeof candidate.cpus !== "number" || !Number.isFinite(candidate.cpus) ||
    typeof candidate.memoryGb !== "number" || !Number.isFinite(candidate.memoryGb) ||
    typeof candidate.idleSeconds !== "number" || !Number.isFinite(candidate.idleSeconds) ||
    typeof candidate.name !== "string" || candidate.name.length > 100 ||
    typeof candidate.timeLimit !== "string" || candidate.timeLimit.length > 9
  ) return null;
  const project = catalog?.projects.find(item => item.id === candidate.project)?.id ?? null;
  const partition = partitions.includes(candidate.partition as MicroLabPoolPartition)
    ? candidate.partition as MicroLabPoolPartition
    : defaultRunnerPreferences(catalog).partition;
  return {
    project,
    partition,
    name: candidate.name,
    cpus: candidate.cpus!,
    memoryGb: candidate.memoryGb!,
    timeLimit: candidate.timeLimit,
    idleSeconds: candidate.idleSeconds!,
  };
}

export function readRunnerPreferences(userId: number, catalog: Catalog | null): RunnerPreferences {
  try {
    const raw = window.localStorage.getItem(key(userId));
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (parsed) {
      const saved = parse(parsed, catalog);
      if (saved) return saved;
    }
  } catch { /* Local preference storage is optional. */ }
  return defaultRunnerPreferences(catalog);
}

export function writeRunnerPreferences(userId: number, value: RunnerPreferences): boolean {
  try {
    window.localStorage.setItem(key(userId), JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}
