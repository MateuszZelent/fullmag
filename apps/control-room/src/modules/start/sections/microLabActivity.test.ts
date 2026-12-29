// @vitest-environment jsdom
import { afterEach, expect, it } from "vitest";

import type { MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";

import { activity, matches, sortWorkloads, type Catalog } from "./microLabActivity";
import { defaults, readPreferences, savePreferences, validTime } from "./microLabPreferences";

const catalog: Catalog = {
  operation: "catalog", enabled: true, partitions: ["standard", "proxima"],
  projects: [{ id: 8, name: "Próba Łódź" }, { id: 9, name: "Coils" }],
  workers: [
    { id: 3, name: "Laptop", project_id: 8, status: "RUNNING" },
    { id: 4, name: "Old", project_id: 8, status: "TIMEOUT" },
    { id: 5, name: "Just sent", project_id: 9, status: "SUBMITTED" },
  ],
};
const workspace: MicroLabWorkspaceResource = {
  sessions: [{ id: 3, name: "Browser", project_id: 8, project_name: "Próba Łódź", status: "CONFIGURING",
    num_cpus: 5, num_gpus: 1, partition: "proxima", memory_gb: 24, time_limit: "01:00:00", slurm_job_id: "7123" }],
  tasks_available: true,
  tasks: [
    { id: 3, mode: "remote-controlled", project_id: 8, status: "PENDING", name: "Laptop", progress: null, slurm_job_id: "7124" },
    { id: 4, mode: "remote-controlled", project_id: 8, status: "RUNNING", name: "Old", progress: null, slurm_job_id: null },
    { id: 6, mode: "headless", project_id: 9, status: "PENDING", name: "Sweep", progress: null, slurm_job_id: null },
    { id: 7, mode: "ui", project_id: 8, status: "RUNNING", name: "Relax", progress: 0, slurm_job_id: "7125" },
  ],
};
afterEach(() => localStorage.clear());

it("counts each active workload once, without merging container and task IDs or stale terminal tasks", () => {
  const { active, recent } = activity(workspace, catalog);
  expect(active).toHaveLength(5);
  expect(active.filter(row => row.phase === "Queued").map(row => row.name).sort()).toEqual(["Just sent", "Sweep"]);
  expect(active.find(row => row.name === "Browser")?.phase).toBe("Starting");
  expect(active.find(row => row.name === "Laptop")).toMatchObject({ slurm: "7124", phase: "Running", project: "Próba Łódź" });
  expect(active.find(row => row.name === "Relax")?.progress).toBe(0);
  expect(recent.map(row => row.name)).toEqual(["Old"]);
  expect(activity(workspace, null).active).toHaveLength(5);
  expect(activity(undefined, catalog).active).toHaveLength(2);
});

it("keeps a temporary engine in tasks even when a stale catalog lists it as a Remote tab", () => {
  const tasks = workspace.tasks.map(task => task.id === 3 ? { ...task, temporary_engine: true } : task);
  const { active } = activity({ ...workspace, tasks }, { ...catalog, workers: [
    { id: 3, name: "Old connection", status: "RUNNING", project_id: 8 },
  ] });
  expect(active.filter(item => item.key === "task:3")).toMatchObject([
    { kind: "Headless", temporaryEngine: true, phase: "Queued", name: "Laptop" },
  ]);
});

it("finds partial names without diacritics, multiple words and job IDs", () => {
  expect(matches("Próba Łódź #852", "lodz pro")).toBe(true);
  expect(matches("Próba Łódź #852", "852")).toBe(true);
  expect(matches("Próba Łódź #852", "ŁÓDŹ b")).toBe(true);
  expect(matches("Próba Łódź #852", "missing")).toBe(false);
});

it("persists only scheduling fields per account and mode and never switches a removed CPU choice to GPU", () => {
  expect(defaults(catalog)).toMatchObject({ cpus: 10, memory: 24 });
  const settings = { ...defaults(catalog), project: 8, partition: "standard" as const, cpus: 10, memory: 48, time: "07:15:00" };
  const draft = { ...settings, name: "secret", scripts: "secret.py", token: "secret", folder: "secret" };
  expect(savePreferences(3, "remote-controlled", draft)).toBe(true);
  expect(JSON.stringify(localStorage)).not.toContain("secret");
  expect(readPreferences(3, "remote-controlled", catalog)).toEqual(settings);
  expect(readPreferences(4, "remote-controlled", catalog)).toEqual(defaults(catalog));
  expect(readPreferences(3, "headless", catalog)).toEqual(defaults(catalog));
  expect(readPreferences(3, "remote-controlled", { ...catalog, partitions: ["proxima"], projects: [catalog.projects[1]!] }))
    .toMatchObject({ project: null, partition: null });
});

it("discards broken settings and rejects invalid resource limits", () => {
  expect(savePreferences(3, "remote-controlled", { ...defaults(catalog), cpus: 1 })).toBe(false);
  expect(savePreferences(3, "headless", { ...defaults(catalog), cpus: 1 })).toBe(false);
  expect(savePreferences(3, "remote-controlled", { ...defaults(catalog), memory: 23 })).toBe(false);
  localStorage.setItem(localStorage.key(0)!, "{");
  expect(readPreferences(3, "headless", catalog)).toEqual(defaults(catalog));
  expect(["00:00:00", "01:60:00", "168:00:01", "oops"].some(validTime)).toBe(false);
  expect(validTime("168:00:00")).toBe(true);
});

it("unifies history_sessions, history_tasks, and ended catalog workers and sorts naturally", () => {
  const enriched: MicroLabWorkspaceResource = {
    ...workspace,
    history_sessions: [
      {
        id: 50,
        name: "Run 10",
        project_id: 8,
        project_name: "Próba Łódź",
        status: "COMPLETED",
        num_cpus: 16,
        num_gpus: 1,
        partition: "proxima",
        memory_gb: 64,
        time_limit: "02:00:00",
        slurm_job_id: "7050",
        ended_at_ms: 1_700_000_200_000,
      },
    ],
    history_tasks: [
      {
        id: 51,
        name: "Run 2",
        mode: "headless",
        project_id: 9,
        status: "OUT_OF_MEMORY",
        slurm_job_id: "7051",
        progress: 65,
        exit_code: 137,
        error_summary: "Slurm OOM kill",
        ended_at_ms: 1_700_000_500_000,
      },
    ],
  };

  const { history } = activity(enriched, catalog);
  expect(history.map((w) => w.name).sort()).toEqual(["Old", "Run 10", "Run 2"]);
  expect(history.find((w) => w.id === 51)?.isFailure).toBe(true);

  const byNameAsc = sortWorkloads(history, "name", "asc");
  // Natural numeric collator orders "Run 2" before "Run 10"
  expect(byNameAsc.map((w) => w.name)).toEqual(["Old", "Run 2", "Run 10"]);

  const byUpdatedDesc = sortWorkloads(history, "updated", "desc");
  expect(byUpdatedDesc[0]?.id).toBe(51);
});
