import type { Enqueue } from "@/kernel/resources/microLabQueue";
import {
  PCSS_DEFAULT_MEMORY_GB,
  PCSS_DEFAULT_NUM_CPUS,
  PCSS_MINIMUM_MEMORY_GB,
  PCSS_MINIMUM_NUM_CPUS,
} from "@/shared/compute/pcssResourceLimits";
import type { Catalog } from "./microLabActivity";

export type Partition = NonNullable<Enqueue["partition"]>;
export type Mode = Enqueue["mode"];
export type Preferences = {
  project: number | null;
  partition: Partition | null;
  cpus: number;
  memory: number;
  time: string;
};

const key = (user: number, mode: Mode) => `fullmag.microlab.launch.v1.${user}.${mode}`;
export const partitions = (catalog: Catalog): Partition[] => catalog.partitions ?? ["proxima"];

export function defaults(catalog: Catalog): Preferences {
  return {
    project: catalog.projects.length === 1 ? catalog.projects[0]!.id : null,
    partition: partitions(catalog)[0] ?? null,
    cpus: PCSS_DEFAULT_NUM_CPUS,
    memory: PCSS_DEFAULT_MEMORY_GB,
    time: "01:00:00",
  };
}

export function validTime(value: string) {
  if (typeof value !== "string" || !/^\d{2,3}:[0-5]\d:[0-5]\d$/.test(value)) return false;
  const seconds = value.split(":").reduce((n, part) => n * 60 + Number(part), 0);
  return seconds > 0 && seconds <= 7 * 86400;
}

function valid(_mode: Mode, prefs: Preferences) {
  return Number.isInteger(prefs.cpus) && prefs.cpus >= PCSS_MINIMUM_NUM_CPUS && prefs.cpus <= 128 &&
    Number.isInteger(prefs.memory) && prefs.memory >= PCSS_MINIMUM_MEMORY_GB && prefs.memory <= 1024 && validTime(prefs.time);
}

export function readPreferences(user: number, mode: Mode, catalog: Catalog): Preferences {
  try {
    const raw = window.localStorage.getItem(key(user, mode));
    if (raw) {
      const prefs: Preferences = JSON.parse(raw);
      if (valid(mode, prefs)) {
        const { cpus, memory, time, partition, project } = prefs;
        return {
          cpus, memory, time,
          project: catalog.projects.some(item => item.id === project) ? project : null,
          partition: partition && partitions(catalog).includes(partition) ? partition : null,
        };
      }
    }
  } catch { /* Storage can be blocked or malformed. */ }
  return defaults(catalog);
}

export function savePreferences(user: number, mode: Mode, prefs: Preferences | null) {
  try {
    if (!prefs) window.localStorage.removeItem(key(user, mode));
    else {
      if (!valid(mode, prefs)) return false;
      const { project, partition, cpus, memory, time } = prefs;
      window.localStorage.setItem(key(user, mode), JSON.stringify({ project, partition, cpus, memory, time }));
    }
    return true;
  } catch {
    return false;
  }
}
