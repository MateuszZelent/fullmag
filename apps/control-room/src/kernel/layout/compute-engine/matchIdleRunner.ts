import type { PcssEngineDefaults } from "@/kernel/api/apiTypes";
import { canAttachRunner, runnerImageIdentity, type RunnerSummary } from "@/kernel/api/microLabRunners";
import { runnerStudyProblem } from "./computeEngineModel";

/** Bind one compatible allocation at Apply. Never move a running study between runners. */
export function matchIdleRunner(
  runners: readonly RunnerSummary[], request: PcssEngineDefaults, scene: unknown,
  updatedAt: number | null, now: number,
): RunnerSummary | undefined {
  if (request.cpu_mpi || !updatedAt || now - updatedAt > 30_000 || now < updatedAt ||
      !Number.isSafeInteger(request.num_cpus) || request.num_cpus <= 0 ||
      !Number.isSafeInteger(request.memory_gb) || request.memory_gb <= 0 ||
      !/^\d{1,3}:[0-5]\d:[0-5]\d$/.test(request.per_compute_time_limit)) return;
  const seconds = request.per_compute_time_limit.split(":").reduce((n, part) => n * 60 + Number(part), 0);
  if (!seconds) return;
  const age = Math.ceil((now - updatedAt) / 1000);
  return runners.filter(runner => {
    const resources = runner.configuration;
    const lag = Date.parse(runner.server_time) - Date.parse(runner.heartbeat ?? "");
    return canAttachRunner(runner) && runner.state === "ready" && runner.task_status === "RUNNING" &&
      !runner.busy && !runner.active_execution_id && runner.ready_count === 0 && runner.staging_count === 0 &&
      runner.project_id === (request.project_id ?? null) && resources.partition === request.partition &&
      resources.num_cpus >= request.num_cpus && resources.memory_gb >= request.memory_gb &&
      lag >= 0 && lag + age * 1000 <= 90_000 && (runner.remaining_seconds ?? 0) >= seconds + age &&
      runnerImageIdentity(runner) && !runnerStudyProblem(scene, runner);
  }).sort((a, b) => a.configuration.num_cpus - b.configuration.num_cpus ||
    a.configuration.memory_gb - b.configuration.memory_gb ||
    (b.remaining_seconds ?? 0) - (a.remaining_seconds ?? 0) || a.task_id - b.task_id)[0];
}
