import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

import type {
  AttemptTelemetrySummary,
  GpuDeviceDescriptor,
  GpuDeviceTelemetrySummary,
  TelemetrySampleRow,
} from "@testlab/contracts";

const execFileAsync = promisify(execFile);

export function isRealGpuUuid(uuid: string | null | undefined): boolean {
  if (typeof uuid !== "string") return false;
  const trimmed = uuid.trim();
  return trimmed.length > 0 && !trimmed.startsWith("node:") && !trimmed.startsWith("-");
}

/**
 * Parses `nvidia-smi --query-gpu=index,uuid,name,memory.total --format=csv,noheader,nounits`
 * output while preserving identical GPU models as distinct resources keyed by UUID,
 * and applying an optional `CUDA_VISIBLE_DEVICES` / `NVIDIA_VISIBLE_DEVICES` visibility filter.
 */
export function parseNvidiaSmiGpuList(
  csvOutput: string,
  visibilityFilter?: string | null,
): GpuDeviceDescriptor[] {
  const parsed: GpuDeviceDescriptor[] = [];
  const seenUuids = new Set<string>();
  for (const rawLine of csvOutput.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const parts = line.split(",").map((p) => p.trim());
    if (parts.length < 3) continue;
    const indexNum = Number.parseInt(parts[0]!, 10);
    const uuid = parts[1]!;
    if (!uuid || seenUuids.has(uuid)) continue;
    const hasMemoryField = parts.length >= 4;
    const vramNum = hasMemoryField ? Number(parts[parts.length - 1]) : Number.NaN;
    const model = (hasMemoryField ? parts.slice(2, -1) : parts.slice(2)).join(", ").trim() || "NVIDIA GPU";
    seenUuids.add(uuid);
    parsed.push({
      uuid,
      model,
      index: Number.isInteger(indexNum) && indexNum >= 0 ? indexNum : null,
      vram_total_mb: Number.isFinite(vramNum) && vramNum > 0 ? Math.round(vramNum) : null,
    });
  }

  if (visibilityFilter === undefined || visibilityFilter === null) {
    return parsed;
  }
  const trimmedFilter = visibilityFilter.trim();
  const lower = trimmedFilter.toLowerCase();
  if (
    trimmedFilter.length === 0 ||
    lower === "none" ||
    lower === "void" ||
    lower === "nodevfiles" ||
    trimmedFilter === "-1"
  ) {
    return [];
  }
  if (lower === "all") {
    return parsed;
  }

  const tokens = trimmedFilter
    .split(",")
    .map((t) => t.trim())
    .filter((t) => t.length > 0);
  if (tokens.length === 0) return [];

  const matched: GpuDeviceDescriptor[] = [];
  const matchedUuids = new Set<string>();
  for (const token of tokens) {
    const found = parsed.find(
      (gpu) =>
        gpu.uuid === token ||
        (gpu.index !== null && gpu.index !== undefined && String(gpu.index) === token) ||
        (token.length >= 8 && gpu.uuid.startsWith(token)),
    );
    if (found && !matchedUuids.has(found.uuid)) {
      matchedUuids.add(found.uuid);
      matched.push(found);
    }
  }
  return matched;
}

/**
 * Discovers all NVIDIA GPUs visible to the current worker runtime, respecting
 * container device isolation (`CUDA_VISIBLE_DEVICES` / `NVIDIA_VISIBLE_DEVICES`)
 * and keeping identical GPU models separate by UUID.
 */
export async function detectVisibleNvidiaGpus(
  env: NodeJS.ProcessEnv = process.env,
): Promise<GpuDeviceDescriptor[]> {
  const explicitJson = env.FULLMAGVALID_VISIBLE_GPUS_JSON?.trim();
  if (explicitJson) {
    try {
      const raw = JSON.parse(explicitJson) as unknown;
      if (Array.isArray(raw)) {
        const out: GpuDeviceDescriptor[] = [];
        const seen = new Set<string>();
        for (const item of raw) {
          if (!item || typeof item !== "object") continue;
          const rec = item as Record<string, unknown>;
          const uuid = typeof rec.uuid === "string" ? rec.uuid.trim() : "";
          if (!uuid || seen.has(uuid)) continue;
          seen.add(uuid);
          const model =
            typeof rec.model === "string" && rec.model.trim().length > 0
              ? rec.model.trim()
              : "NVIDIA GPU";
          const idx =
            typeof rec.index === "number" && Number.isInteger(rec.index) && rec.index >= 0
              ? rec.index
              : null;
          const vram =
            typeof rec.vram_total_mb === "number" && Number.isFinite(rec.vram_total_mb) && rec.vram_total_mb > 0
              ? Math.round(rec.vram_total_mb)
              : null;
          out.push({ uuid, model, index: idx, vram_total_mb: vram });
        }
        return out;
      }
    } catch {
      // Ignore malformed override JSON and fall through to live probe.
    }
  }

  const visibilityFilter =
    env.CUDA_VISIBLE_DEVICES !== undefined
      ? env.CUDA_VISIBLE_DEVICES
      : env.NVIDIA_VISIBLE_DEVICES !== undefined
        ? env.NVIDIA_VISIBLE_DEVICES
        : null;
  if (visibilityFilter !== null) {
    const lower = visibilityFilter.trim().toLowerCase();
    if (
      visibilityFilter.trim().length === 0 ||
      lower === "none" ||
      lower === "void" ||
      lower === "nodevfiles" ||
      visibilityFilter.trim() === "-1"
    ) {
      return [];
    }
  }

  try {
    const { stdout } = await execFileAsync(
      "nvidia-smi",
      ["--query-gpu=index,uuid,name,memory.total", "--format=csv,noheader,nounits"],
      { timeout: 3000 },
    );
    return parseNvidiaSmiGpuList(stdout, visibilityFilter);
  } catch {
    return [];
  }
}

export interface GpuSample {
  readonly deviceId: string;
  readonly model?: string | null;
  readonly driverVersion: string;
  readonly gpuUtilPct: number;
  readonly vramUsedBytes: number;
  readonly exclusive: boolean;
}

export type GpuProbeFn = (targetGpuUuid?: string | null) => Promise<{
  sample?: GpuSample | null;
  samples?: readonly GpuSample[];
  unavailableReason?: string;
}>;

export interface TelemetryCollectorOptions {
  readonly attemptId: string;
  readonly targetExecutionId: string;
  readonly requestedProfile: string;
  readonly resolvedProfile: string | null;
  readonly targetGpuUuid?: string | null;
  readonly samplePeriodMs?: number;
  readonly gpuProbe?: GpuProbeFn;
}

export interface CollectedTelemetry {
  readonly jsonlContent: string;
  readonly jsonlSha256: string;
  readonly rows: readonly TelemetrySampleRow[];
  readonly summary: Omit<AttemptTelemetrySummary, "attempt_id" | "recorded_at">;
}

function profileRequiresGpu(requestedProfile: string): boolean {
  const lower = requestedProfile.trim().toLowerCase();
  return lower.includes("gpu") || lower.includes("cuda");
}

function getClockTicksPerSecond(): number {
  // Standard Linux USER_HZ is 100 on x86_64/arm64 kernels.
  return 100;
}

function collectDescendantPids(rootPid: number): number[] {
  const visited = new Set<number>();
  const queue: number[] = [rootPid];
  while (queue.length > 0) {
    const pid = queue.shift()!;
    if (visited.has(pid)) continue;
    if (!existsSync(`/proc/${pid}`)) continue;
    visited.add(pid);

    const taskDir = `/proc/${pid}/task`;
    try {
      for (const tid of readdirSync(taskDir)) {
        const childrenFile = path.join(taskDir, tid, "children");
        if (!existsSync(childrenFile)) continue;
        const content = readFileSync(childrenFile, "utf8").trim();
        if (!content) continue;
        for (const token of content.split(/\s+/)) {
          const childPid = Number.parseInt(token, 10);
          if (Number.isInteger(childPid) && childPid > 0 && !visited.has(childPid)) {
            queue.push(childPid);
          }
        }
      }
    } catch {
      // Process or task exited concurrently.
    }
  }
  return Array.from(visited);
}

interface ProcSnapshot {
  readonly cpuTicks: number;
  readonly rssBytes: number;
  readonly hwmBytes: number;
  readonly aliveCount: number;
}

function sampleProcTree(rootPid: number): ProcSnapshot {
  const pids = collectDescendantPids(rootPid);
  let cpuTicks = 0;
  let rssBytes = 0;
  let hwmBytes = 0;
  let aliveCount = 0;

  for (const pid of pids) {
    try {
      const statRaw = readFileSync(`/proc/${pid}/stat`, "utf8");
      // Field 2 (comm) can contain spaces/parens, so split after last ')'.
      const closeParen = statRaw.lastIndexOf(")");
      if (closeParen > 0) {
        const rest = statRaw.slice(closeParen + 2).trim().split(/\s+/);
        // After ')': index 0=state(3), 11=utime(14), 12=stime(15), 13=cutime(16), 14=cstime(17)
        const utime = Number(rest[11] ?? 0);
        const stime = Number(rest[12] ?? 0);
        const cutime = Number(rest[13] ?? 0);
        const cstime = Number(rest[14] ?? 0);
        if (Number.isFinite(utime + stime + cutime + cstime)) {
          cpuTicks += utime + stime + cutime + cstime;
        }
      }
      aliveCount += 1;
    } catch {
      // Process exited during sampling.
    }

    try {
      const statusRaw = readFileSync(`/proc/${pid}/status`, "utf8");
      const rssMatch = statusRaw.match(/^VmRSS:\s+(\d+)\s+kB$/m);
      const hwmMatch = statusRaw.match(/^VmHWM:\s+(\d+)\s+kB$/m);
      if (rssMatch) {
        rssBytes += Number.parseInt(rssMatch[1]!, 10) * 1024;
      }
      if (hwmMatch) {
        hwmBytes += Number.parseInt(hwmMatch[1]!, 10) * 1024;
      }
    } catch {
      // Ignore vanished process.
    }
  }

  return { cpuTicks, rssBytes, hwmBytes, aliveCount };
}

export async function defaultNvidiaGpuProbe(targetGpuUuid?: string | null): Promise<{
  sample?: GpuSample | null;
  samples?: readonly GpuSample[];
  unavailableReason?: string;
}> {
  if (process.env.TESTLAB_DISABLE_GPU_PROBE === "1") {
    return { sample: null, samples: [], unavailableReason: "GPU_PROBE_DISABLED" };
  }
  const pinnedUuid = isRealGpuUuid(targetGpuUuid) ? targetGpuUuid!.trim() : null;
  try {
    const args = [
      "--query-gpu=uuid,name,driver_version,utilization.gpu,memory.used",
      "--format=csv,noheader,nounits",
    ];
    if (pinnedUuid) {
      args.unshift(`--id=${pinnedUuid}`);
    }
    const { stdout } = await execFileAsync("nvidia-smi", args, { timeout: 3000 });
    const lines = stdout
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l.length > 0);
    if (lines.length === 0) {
      return {
        sample: null,
        samples: [],
        unavailableReason: pinnedUuid ? "ALLOCATED_GPU_NOT_FOUND" : "NO_NVIDIA_GPU_DETECTED",
      };
    }
    const samples: GpuSample[] = [];
    for (const line of lines) {
      const parts = line.split(",").map((p) => p.trim());
      if (parts.length < 5) continue;
      const uuid = parts[0]!;
      const driverVersion = parts[parts.length - 3]!;
      const utilPct = Number(parts[parts.length - 2]);
      const vramMiB = Number(parts[parts.length - 1]);
      const model = parts.slice(1, -3).join(", ").trim() || null;
      if (!Number.isFinite(utilPct) || !Number.isFinite(vramMiB)) continue;
      if (pinnedUuid && uuid !== pinnedUuid) continue;
      samples.push({
        deviceId: uuid,
        model,
        driverVersion,
        gpuUtilPct: utilPct,
        vramUsedBytes: Math.round(vramMiB * 1024 * 1024),
        exclusive: process.env.TESTLAB_GPU_SHARED !== "1",
      });
    }
    if (samples.length === 0) {
      return {
        sample: null,
        samples: [],
        unavailableReason: pinnedUuid ? "ALLOCATED_GPU_NOT_FOUND" : "MALFORMED_NVIDIA_SMI_OUTPUT",
      };
    }
    return {
      sample: samples[0]!,
      samples,
    };
  } catch (error) {
    const code = (error as NodeJS.ErrnoException)?.code;
    return {
      sample: null,
      samples: [],
      unavailableReason: code === "ENOENT" ? "NVIDIA_SMI_NOT_FOUND" : "NVIDIA_SMI_FAILED",
    };
  }
}

/**
 * Process-scoped telemetry collector attached to a solver execution.
 * Emits strict `telemetry.jsonl` rows linked to `attempt_id` and `target_execution_id`,
 * and summarizes CPU, RAM, and (for GPU profiles) NVIDIA GPU / VRAM utilization.
 */
export class ProcessTelemetryCollector {
  private readonly options: TelemetryCollectorOptions;
  private readonly samplePeriodMs: number;
  private readonly gpuProbe: GpuProbeFn;
  private readonly targetGpuUuid: string | null;
  private readonly requiresGpu: boolean;
  private readonly rows: TelemetrySampleRow[] = [];

  private startedHrNs = 0n;
  private timer: NodeJS.Timeout | null = null;
  private targetPid: number | null = null;
  private prevTicks = 0;
  private prevSampleMs = 0;
  private maxCpuTicks = 0;
  private peakRamBytes = 0;
  private cpuPctSamples: number[] = [];
  private gpuUtilSamples: number[] = [];
  private peakVramBytes: number | null = null;
  private gpuDeviceId: string | null = null;
  private gpuDriverVersion: string | null = null;
  private readonly gpuDeviceStats = new Map<
    string,
    { model: string | null; driverVersion: string; utilSamples: number[]; peakVramBytes: number }
  >();
  private lastGpuUnavailableReason: string | null = null;
  private sampling = false;

  constructor(options: TelemetryCollectorOptions) {
    this.options = options;
    this.samplePeriodMs = Math.max(50, options.samplePeriodMs ?? 200);
    this.gpuProbe = options.gpuProbe ?? defaultNvidiaGpuProbe;
    this.targetGpuUuid = isRealGpuUuid(options.targetGpuUuid)
      ? options.targetGpuUuid!.trim()
      : null;
    this.requiresGpu = profileRequiresGpu(options.requestedProfile);
  }

  start(pid: number): void {
    this.targetPid = pid;
    this.startedHrNs = process.hrtime.bigint();
    this.prevSampleMs = 0;
    this.prevTicks = 0;
    void this.takeSample();
    this.timer = setInterval(() => {
      void this.takeSample();
    }, this.samplePeriodMs);
    this.timer.unref();
  }

  private elapsedMs(): number {
    if (this.startedHrNs === 0n) return 0;
    return Number((process.hrtime.bigint() - this.startedHrNs) / 1_000_000n);
  }

  private async takeSample(): Promise<void> {
    if (this.sampling || this.targetPid === null) return;
    this.sampling = true;
    try {
      const tMs = this.elapsedMs();
      const snap = sampleProcTree(this.targetPid);
      if (snap.aliveCount > 0) {
        if (snap.cpuTicks > this.maxCpuTicks) {
          this.maxCpuTicks = snap.cpuTicks;
        }
        const ramNow = Math.max(snap.rssBytes, snap.hwmBytes);
        if (ramNow > this.peakRamBytes) {
          this.peakRamBytes = ramNow;
        }

        const hz = getClockTicksPerSecond();
        const cpuTimeS = snap.cpuTicks / hz;
        this.rows.push({
          attempt_id: this.options.attemptId,
          target_execution_id: this.options.targetExecutionId,
          t_ms: tMs,
          metric: "cpu_time_s",
          scope: "process",
          value: Number(cpuTimeS.toFixed(6)),
          unit: "s",
        });

        this.rows.push({
          attempt_id: this.options.attemptId,
          target_execution_id: this.options.targetExecutionId,
          t_ms: tMs,
          metric: "ram_rss_bytes",
          scope: "process",
          value: ramNow,
          unit: "bytes",
        });

        const dtMs = tMs - this.prevSampleMs;
        if (dtMs > 0) {
          const dTicks = Math.max(0, snap.cpuTicks - this.prevTicks);
          const cpuPct = ((dTicks / hz) / (dtMs / 1000)) * 100;
          if (Number.isFinite(cpuPct)) {
            const rounded = Number(cpuPct.toFixed(2));
            this.cpuPctSamples.push(rounded);
            this.rows.push({
              attempt_id: this.options.attemptId,
              target_execution_id: this.options.targetExecutionId,
              t_ms: tMs,
              metric: "cpu_util_pct",
              scope: "process",
              value: rounded,
              unit: "%",
            });
          }
        }

        this.prevTicks = snap.cpuTicks;
        this.prevSampleMs = tMs;
      }

      if (this.requiresGpu) {
        const gpuRes = await this.gpuProbe(this.targetGpuUuid);
        const rawGpuSamples: readonly GpuSample[] =
          gpuRes.samples && gpuRes.samples.length > 0
            ? gpuRes.samples
            : gpuRes.sample
              ? [gpuRes.sample]
              : [];
        // When an attempt is pinned to a specific GPU UUID, attribute telemetry ONLY to that GPU
        // and never sum VRAM or utilization from neighboring GPUs running concurrent tests.
        const gpuSamples: readonly GpuSample[] = this.targetGpuUuid
          ? rawGpuSamples.filter((g) => g.deviceId.trim() === this.targetGpuUuid)
          : rawGpuSamples;
        if (gpuSamples.length > 0) {
          let totalVramAtTick = 0;
          let maxUtilAtTick = 0;
          for (const g of gpuSamples) {
            if (!this.gpuDriverVersion) {
              this.gpuDriverVersion = g.driverVersion;
            }
            const stat = this.gpuDeviceStats.get(g.deviceId) ?? {
              model: g.model ?? null,
              driverVersion: g.driverVersion,
              utilSamples: [],
              peakVramBytes: 0,
            };
            if (!stat.model && g.model) {
              stat.model = g.model;
            }
            stat.utilSamples.push(g.gpuUtilPct);
            if (g.vramUsedBytes > stat.peakVramBytes) {
              stat.peakVramBytes = g.vramUsedBytes;
            }
            this.gpuDeviceStats.set(g.deviceId, stat);

            totalVramAtTick += g.vramUsedBytes;
            if (g.gpuUtilPct > maxUtilAtTick) {
              maxUtilAtTick = g.gpuUtilPct;
            }
            const scope = g.exclusive ? "device" : "device_shared_context";
            this.rows.push({
              attempt_id: this.options.attemptId,
              target_execution_id: this.options.targetExecutionId,
              t_ms: tMs,
              metric: "gpu_util_pct",
              scope,
              value: g.gpuUtilPct,
              unit: "%",
              device_id: g.deviceId,
            });
            this.rows.push({
              attempt_id: this.options.attemptId,
              target_execution_id: this.options.targetExecutionId,
              t_ms: tMs,
              metric: "vram_used_bytes",
              scope,
              value: g.vramUsedBytes,
              unit: "bytes",
              device_id: g.deviceId,
            });
          }
          this.gpuDeviceId = Array.from(this.gpuDeviceStats.keys()).join(",");
          this.gpuUtilSamples.push(maxUtilAtTick);
          if (this.peakVramBytes === null || totalVramAtTick > this.peakVramBytes) {
            this.peakVramBytes = totalVramAtTick;
          }
        } else {
          this.lastGpuUnavailableReason =
            gpuRes.unavailableReason ??
            (this.targetGpuUuid ? "ALLOCATED_GPU_NOT_FOUND" : "GPU_TELEMETRY_UNAVAILABLE");
          this.rows.push({
            attempt_id: this.options.attemptId,
            target_execution_id: this.options.targetExecutionId,
            t_ms: tMs,
            metric: "gpu_util_pct",
            scope: "device",
            value: null,
            unit: "%",
            ...(this.targetGpuUuid ? { device_id: this.targetGpuUuid } : {}),
            unavailable_reason: this.lastGpuUnavailableReason,
          });
          this.rows.push({
            attempt_id: this.options.attemptId,
            target_execution_id: this.options.targetExecutionId,
            t_ms: tMs,
            metric: "vram_used_bytes",
            scope: "device",
            value: null,
            unit: "bytes",
            ...(this.targetGpuUuid ? { device_id: this.targetGpuUuid } : {}),
            unavailable_reason: this.lastGpuUnavailableReason,
          });
        }
      }
    } finally {
      this.sampling = false;
    }
  }

  async stop(
    solverDurationMs: number,
    fallbackResourceUsage?: { cpuTimeS: number; ramPeakBytes: number } | null,
    outputJsonlPath?: string,
    overrideTargetExecutionId?: string | null,
  ): Promise<CollectedTelemetry> {
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
    await this.takeSample();

    const tMs = Math.max(this.elapsedMs(), Math.round(solverDurationMs));
    this.rows.push({
      attempt_id: this.options.attemptId,
      target_execution_id: this.options.targetExecutionId,
      t_ms: tMs,
      metric: "solver_duration_ms",
      scope: "process",
      value: Math.round(solverDurationMs),
      unit: "ms",
    });

    const hz = getClockTicksPerSecond();
    let cpuTimeS: number | null =
      this.maxCpuTicks > 0 ? Number((this.maxCpuTicks / hz).toFixed(6)) : null;
    let ramPeakBytes: number | null = this.peakRamBytes > 0 ? this.peakRamBytes : null;

    // Fast scripts (<200ms) may finish between /proc samples; use wait/process fallback when supplied.
    if (cpuTimeS === null && fallbackResourceUsage) {
      cpuTimeS = Number(fallbackResourceUsage.cpuTimeS.toFixed(6));
      this.rows.push({
        attempt_id: this.options.attemptId,
        target_execution_id: this.options.targetExecutionId,
        t_ms: tMs,
        metric: "cpu_time_s",
        scope: "process",
        value: cpuTimeS,
        unit: "s",
      });
    }
    if (ramPeakBytes === null && fallbackResourceUsage && fallbackResourceUsage.ramPeakBytes > 0) {
      ramPeakBytes = Math.round(fallbackResourceUsage.ramPeakBytes);
      this.rows.push({
        attempt_id: this.options.attemptId,
        target_execution_id: this.options.targetExecutionId,
        t_ms: tMs,
        metric: "ram_peak_bytes",
        scope: "process",
        value: ramPeakBytes,
        unit: "bytes",
      });
    }

    const cpuAvgPct =
      this.cpuPctSamples.length > 0
        ? Number(
            (
              this.cpuPctSamples.reduce((acc, v) => acc + v, 0) / this.cpuPctSamples.length
            ).toFixed(2),
          )
        : cpuTimeS !== null && solverDurationMs > 0
          ? Number(((cpuTimeS / (solverDurationMs / 1000)) * 100).toFixed(2))
          : null;
    const cpuPeakPct =
      this.cpuPctSamples.length > 0 ? Math.max(...this.cpuPctSamples) : cpuAvgPct;

    const gpuAvgUtilPct =
      this.gpuUtilSamples.length > 0
        ? Number(
            (
              this.gpuUtilSamples.reduce((acc, v) => acc + v, 0) / this.gpuUtilSamples.length
            ).toFixed(2),
          )
        : null;
    const gpuPeakUtilPct =
      this.gpuUtilSamples.length > 0 ? Math.max(...this.gpuUtilSamples) : null;

    const missingRequired: string[] = [];
    if (cpuTimeS === null) missingRequired.push("cpu_time_s");
    if (ramPeakBytes === null) missingRequired.push("ram_peak_bytes");
    if (this.requiresGpu) {
      if (gpuAvgUtilPct === null) missingRequired.push("gpu_util_pct");
      if (this.peakVramBytes === null) missingRequired.push("vram_peak_bytes");
    }

    const effectiveTargetExecutionId =
      typeof overrideTargetExecutionId === "string" && overrideTargetExecutionId.trim().length > 0
        ? overrideTargetExecutionId.trim()
        : this.options.targetExecutionId;
    const finalizedRows: TelemetrySampleRow[] =
      effectiveTargetExecutionId === this.options.targetExecutionId
        ? this.rows
        : this.rows.map((row) => ({
            ...row,
            target_execution_id: effectiveTargetExecutionId,
          }));

    const jsonlContent = `${finalizedRows.map((r) => JSON.stringify(r)).join("\n")}\n`;
    const jsonlSha256 = createHash("sha256").update(jsonlContent, "utf8").digest("hex");

    if (outputJsonlPath) {
      writeFileSync(outputJsonlPath, jsonlContent, "utf8");
    }

    const gpuDevices: GpuDeviceTelemetrySummary[] = Array.from(this.gpuDeviceStats.entries()).map(
      ([deviceId, stat]) => ({
        device_id: deviceId,
        model: stat.model,
        driver_version: stat.driverVersion,
        gpu_avg_util_pct:
          stat.utilSamples.length > 0
            ? Number(
                (
                  stat.utilSamples.reduce((acc, v) => acc + v, 0) / stat.utilSamples.length
                ).toFixed(2),
              )
            : null,
        gpu_peak_util_pct: stat.utilSamples.length > 0 ? Math.max(...stat.utilSamples) : null,
        vram_peak_bytes: stat.peakVramBytes,
      }),
    );

    return {
      jsonlContent,
      jsonlSha256,
      rows: finalizedRows,
      summary: {
        target_execution_id: effectiveTargetExecutionId,
        requested_profile: this.options.requestedProfile,
        resolved_profile: this.options.resolvedProfile,
        telemetry_profile_version: this.requiresGpu ? "telemetry/v1-gpu" : "telemetry/v1-cpu",
        telemetry_complete: missingRequired.length === 0,
        missing_required_metrics: missingRequired,
        cpu_time_s: cpuTimeS,
        cpu_avg_pct: cpuAvgPct,
        cpu_peak_pct: cpuPeakPct,
        ram_peak_bytes: ramPeakBytes,
        gpu_device_id: this.gpuDeviceId,
        gpu_driver_version: this.gpuDriverVersion,
        gpu_avg_util_pct: gpuAvgUtilPct,
        gpu_peak_util_pct: gpuPeakUtilPct,
        vram_peak_bytes: this.peakVramBytes,
        gpu_devices: gpuDevices,
        telemetry_jsonl_path: "telemetry.jsonl",
        telemetry_jsonl_sha256: jsonlSha256,
      },
    };
  }
}
