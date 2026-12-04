import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

import type {
  AttemptTelemetrySummary,
  GpuDeviceTelemetrySummary,
  TelemetrySampleRow,
} from "@testlab/contracts";

const execFileAsync = promisify(execFile);

export interface GpuSample {
  readonly deviceId: string;
  readonly driverVersion: string;
  readonly gpuUtilPct: number;
  readonly vramUsedBytes: number;
  readonly exclusive: boolean;
}

export type GpuProbeFn = () => Promise<{
  sample?: GpuSample | null;
  samples?: readonly GpuSample[];
  unavailableReason?: string;
}>;

export interface TelemetryCollectorOptions {
  readonly attemptId: string;
  readonly targetExecutionId: string;
  readonly requestedProfile: string;
  readonly resolvedProfile: string | null;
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

export async function defaultNvidiaGpuProbe(): Promise<{
  sample?: GpuSample | null;
  samples?: readonly GpuSample[];
  unavailableReason?: string;
}> {
  if (process.env.TESTLAB_DISABLE_GPU_PROBE === "1") {
    return { sample: null, samples: [], unavailableReason: "GPU_PROBE_DISABLED" };
  }
  try {
    const { stdout } = await execFileAsync(
      "nvidia-smi",
      [
        "--query-gpu=uuid,driver_version,utilization.gpu,memory.used",
        "--format=csv,noheader,nounits",
      ],
      { timeout: 3000 },
    );
    const lines = stdout
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l.length > 0);
    if (lines.length === 0) {
      return { sample: null, samples: [], unavailableReason: "NO_NVIDIA_GPU_DETECTED" };
    }
    const samples: GpuSample[] = [];
    for (const line of lines) {
      const parts = line.split(",").map((p) => p.trim());
      if (parts.length < 4) continue;
      const utilPct = Number(parts[2]);
      const vramMiB = Number(parts[3]);
      if (!Number.isFinite(utilPct) || !Number.isFinite(vramMiB)) continue;
      samples.push({
        deviceId: parts[0]!,
        driverVersion: parts[1]!,
        gpuUtilPct: utilPct,
        vramUsedBytes: Math.round(vramMiB * 1024 * 1024),
        exclusive: process.env.TESTLAB_GPU_SHARED !== "1",
      });
    }
    if (samples.length === 0) {
      return { sample: null, samples: [], unavailableReason: "MALFORMED_NVIDIA_SMI_OUTPUT" };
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
    { driverVersion: string; utilSamples: number[]; peakVramBytes: number }
  >();
  private lastGpuUnavailableReason: string | null = null;
  private sampling = false;

  constructor(options: TelemetryCollectorOptions) {
    this.options = options;
    this.samplePeriodMs = Math.max(50, options.samplePeriodMs ?? 200);
    this.gpuProbe = options.gpuProbe ?? defaultNvidiaGpuProbe;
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
        const gpuRes = await this.gpuProbe();
        const gpuSamples: readonly GpuSample[] =
          gpuRes.samples && gpuRes.samples.length > 0
            ? gpuRes.samples
            : gpuRes.sample
              ? [gpuRes.sample]
              : [];
        if (gpuSamples.length > 0) {
          let totalVramAtTick = 0;
          let maxUtilAtTick = 0;
          for (const g of gpuSamples) {
            if (!this.gpuDriverVersion) {
              this.gpuDriverVersion = g.driverVersion;
            }
            const stat = this.gpuDeviceStats.get(g.deviceId) ?? {
              driverVersion: g.driverVersion,
              utilSamples: [],
              peakVramBytes: 0,
            };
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
          this.lastGpuUnavailableReason = gpuRes.unavailableReason ?? "GPU_TELEMETRY_UNAVAILABLE";
          this.rows.push({
            attempt_id: this.options.attemptId,
            target_execution_id: this.options.targetExecutionId,
            t_ms: tMs,
            metric: "gpu_util_pct",
            scope: "device",
            value: null,
            unit: "%",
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

    const jsonlContent = `${this.rows.map((r) => JSON.stringify(r)).join("\n")}\n`;
    const jsonlSha256 = createHash("sha256").update(jsonlContent, "utf8").digest("hex");

    if (outputJsonlPath) {
      writeFileSync(outputJsonlPath, jsonlContent, "utf8");
    }

    const gpuDevices: GpuDeviceTelemetrySummary[] = Array.from(this.gpuDeviceStats.entries()).map(
      ([deviceId, stat]) => ({
        device_id: deviceId,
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
      rows: this.rows,
      summary: {
        target_execution_id: this.options.targetExecutionId,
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
