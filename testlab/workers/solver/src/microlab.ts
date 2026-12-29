import { randomUUID } from "node:crypto";
import { copyFile, lstat, mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import type { AttemptExecutionContext } from "@testlab/worker-common";

type Execute = NonNullable<AttemptExecutionContext["executeFullmagBackendPython"]>;
const API = "https://amucontainers.orion.zfns.eu.org/api/v1";
const TERMINAL = new Set(["COMPLETED", "FAILED", "CANCELLED", "CANCELED", "STOPPED",
  "TIMEOUT", "OUT_OF_MEMORY", "NODE_FAIL", "BOOT_FAIL", "PREEMPTED", "DEADLINE"]);

export function microLabConfig(env: NodeJS.ProcessEnv) {
  const node = env.FULLMAGVALID_NODE_ID?.trim();
  if (!node?.startsWith("microlab-")) {
    if (env.FULLMAGVALID_MICROLAB_CLI_TOKEN) throw new Error("MicroLab requires a dedicated microlab-* node");
    return null;
  }
  const project = Number(env.FULLMAGVALID_MICROLAB_PROJECT_ID);
  const scratch = env.FULLMAGVALID_MICROLAB_SCRATCH ?? "";
  const token = env.FULLMAGVALID_MICROLAB_CLI_TOKEN?.trim();
  if (!Number.isSafeInteger(project) || project <= 0 || !path.isAbsolute(scratch) || !token) {
    throw new Error("MicroLab requires PROJECT_ID, absolute SCRATCH and CLI_TOKEN (FULLMAGVALID_MICROLAB_*).");
  }
  return { node, project, scratch, token };
}
export type MicroLabConfig = NonNullable<ReturnType<typeof microLabConfig>>;

function safePath(value: string) {
  return typeof value === "string" && value.split("/").every(
    part => part && part !== "." && part !== ".." && !/[\\:\0]/.test(part),
  );
}

async function readResult(dir: string, id: string): Promise<Awaited<ReturnType<Execute>>> {
  const file = path.join(dir, "result.json");
  const stat = await lstat(file);
  if (!stat.isFile() || stat.size > 92 * 1024 * 1024 || await realpath(file) !== file) {
    throw new Error("Invalid MicroLab result file");
  }
  const r = JSON.parse(await readFile(file, "utf8"));
  if (r.requestId !== id || !Number.isInteger(r.exitCode) || !Number.isSafeInteger(r.durationMs) ||
      r.durationMs < 0 || typeof r.stdout !== "string" || typeof r.stderr !== "string" ||
      !Array.isArray(r.outputFiles) || r.outputFiles.length > 500 ||
      r.outputFiles.some((f: {path: string; contentBase64: string}) =>
        !safePath(f.path) || typeof f.contentBase64 !== "string")) {
    throw new Error("Invalid MicroLab result envelope");
  }
  const usage = r.usage;
  const rusage = Number.isFinite(usage?.cpu_time_s) && Number.isFinite(usage?.ram_peak_bytes)
    ? { cpuTimeS: usage.cpu_time_s, ramPeakBytes: usage.ram_peak_bytes } : null;
  return { exitCode: r.exitCode, durationMs: r.durationMs, stdout: r.stdout, stderr: r.stderr,
    outputFiles: r.outputFiles, rusage, targetConfirmedStopped: true };
}

export function requiresMicroLabGpu(assignment: AttemptExecutionContext["assignment"]) {
  return assignment.requested_solver_spec?.device === "gpu" ||
    assignment.requested_lane?.endsWith("_gpu") || /gpu|cuda/i.test(assignment.requested_profile);
}

export function microLabExecutor(config: MicroLabConfig, ctx: AttemptExecutionContext,
  transport = fetch): Execute {
  return async ({ files, scriptRelPath, env, timeoutS }) => {
    const { assignment, signal } = ctx;
    if (assignment.requested_node_id !== config.node || !safePath(scriptRelPath) ||
        !files.some(f => f.path === "package/" + scriptRelPath)) {
      throw new Error("MicroLab requires an explicit node and a staged scenario");
    }
    const partition = requiresMicroLabGpu(assignment) ? "proxima" : "standard";
    let token = "";
    let expires = 0;
    let owner: number | undefined;
    async function request(route: string, body?: object, abort = signal) {
      const res = await transport(API + route, {
        method: body ? "POST" : "GET", redirect: "error",
        signal: AbortSignal.any([abort, AbortSignal.timeout(15000)]),
        headers: { "Content-Type": "application/json", ...(token ? { Authorization: "Bearer " + token } : {}) },
        body: body && JSON.stringify(body),
      });
      if (!res.ok) throw new Error("MicroLab " + route + " HTTP " + res.status);
      const data = await res.json();
      if (!data || typeof data !== "object" || Array.isArray(data)) throw new Error("Invalid MicroLab response");
      return data as Record<string, unknown>;
    }
    async function login(abort = signal) {
      if (expires > Date.now() + 30000) return;
      token = "";
      const auth = await request("/auth/cli-login", { cli_token: config.token }, abort);
      if (typeof auth.access_token !== "string" || !auth.access_token || String(auth.token_type).toLowerCase() !== "bearer" ||
          typeof auth.expires_at_ms !== "number" || auth.expires_at_ms <= Date.now()) throw new Error("Invalid MicroLab login");
      token = auth.access_token;
      const me = await request("/auth/me", undefined, abort);
      if (me.is_active !== true || me.requires_two_fa_setup === true || typeof me.id !== "number" || !Number.isSafeInteger(me.id) || (owner !== undefined && owner !== me.id)) {
        throw new Error("Invalid MicroLab owner");
      }
      owner = me.id;
      expires = auth.expires_at_ms;
    }
    await login();
    const catalog = await request("/tasks/fullmag", { operation: "catalog" });
    if (catalog.enabled !== true || !Array.isArray(catalog.projects) || !catalog.projects.some((p: {id: number}) => p.id === config.project) ||
        (catalog.partitions != null && (!Array.isArray(catalog.partitions) || !catalog.partitions.includes(partition)))) {
      throw new Error("MicroLab project or partition unavailable");
    }
    const id = randomUUID();
    const name = "fmv-" + id;
    const dir = path.join(await realpath(config.scratch), name);
    await mkdir(dir, { mode: 0o700 });
    let submitted = false;
    let received = false;
    let terminal = false;
    let task: number | undefined;
    try {
      for (const f of files) {
        if (!safePath(f.path)) throw new Error("Unsafe MicroLab input path");
        const dest = path.join(dir, f.path);
        await mkdir(path.dirname(dest), { recursive: true });
        await writeFile(dest, Buffer.from(f.contentBase64, "base64"), { flag: "wx" });
      }
      const remoteEnv = Object.fromEntries(Object.entries(env).filter(([key]) =>
        !key.endsWith("_DIR") && !key.startsWith("TESTLAB_ALLOCATED_") &&
        !/TOKEN|SECRET|PASSWORD|MICROLAB/.test(key)));
      await writeFile(path.join(dir, "request.json"), JSON.stringify({ id, script: scriptRelPath, env: remoteEnv }), { flag: "wx" });
      if (files.some(f => f.path === "run.py")) throw new Error("Reserved MicroLab entry point");
      await copyFile(new URL("../python/microlab_job.py", import.meta.url), path.join(dir, "run.py"));
      const time = [Math.floor(timeoutS / 3600), Math.floor(timeoutS / 60) % 60, timeoutS % 60]
        .map(n => String(n).padStart(2, "0")).join(":");
      signal.throwIfAborted();
      ctx.appendLog("execution", "MicroLab request " + name + " (" + partition + ")", "system");
      await ctx.flushLogs();
      submitted = true;
      const reply = await request("/tasks/fullmag", { operation: "enqueue", mode: "headless",
        project_id: config.project, scripts: [name + "/run.py"], name, partition, num_cpus: 10,
        memory_gb: 24, time_limit: time, request_id: id });
      if (reply.operation !== "enqueue" || !Array.isArray(reply.ids) || reply.ids.length !== 1 ||
          !Number.isSafeInteger(reply.ids[0]) || reply.ids[0] <= 0) throw new Error("Unknown MicroLab submission " + name);
      task = reply.ids[0];
      await ctx.emitEvent({ event_type: "microlab.submitted", message: "MicroLab #" + task,
        payload: { task_id: task, request_id: id, project_id: config.project, partition } });
      let previous = "";
      let readFailures = 0;
      for (;;) {
        await login();
        let detail;
        try {
          detail = await request("/tasks/" + task);
          readFailures = 0;
        } catch (error) {
          if (signal.aborted || ++readFailures > 3) throw error;
          await delay(5000, undefined, { signal });
          continue;
        }
        if (detail.id !== task || detail.owner_id !== owner || detail.application !== "fullmag" ||
            typeof detail.status !== "string") throw new Error("Invalid MicroLab task identity");
        const status = detail.status.trim().toUpperCase();
        terminal = TERMINAL.has(status);
        if (status !== previous) {
          await ctx.updateStage("execution", "running", { summary: "MicroLab #" + task + " " + status });
          previous = status;
        }
        if (terminal) {
          if (!["COMPLETED", "FAILED"].includes(status)) throw new Error("MicroLab " + status);
          const result = await readResult(dir, id);
          if (result.exitCode === 0 && (status !== "COMPLETED" || Number(detail.exit_code ?? 0) !== 0)) {
            throw new Error("MicroLab task failed despite solver exit 0");
          }
          received = true;
          return result;
        }
        await delay(5000, undefined, { signal });
      }
    } finally {
      if (task && !terminal) {
        try {
          const abort = AbortSignal.timeout(15000);
          await login(abort);
          await request("/tasks/fullmag", { operation: "cancel", task_id: task }, abort);
        } catch {
          ctx.appendLog("execution", "MicroLab cancellation unconfirmed #" + task, "stderr");
        }
      }
      if (!submitted || received) await rm(dir, { recursive: true, force: true });
      else ctx.appendLog("execution", "Reconcile MicroLab scratch " + name + " before removal", "stderr");
    }
  };
}
