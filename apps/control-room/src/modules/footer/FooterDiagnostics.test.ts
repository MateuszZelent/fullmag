import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import type {
  CpuTelemetryResource,
  EngineLogResource,
  GpuTelemetryResource,
  RunPerformanceResource,
  SolverProfileResource,
} from "@/kernel/api/apiTypes";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";

import type { RunPerformanceResourceState } from "./AutomaticPerformancePanel";
import { FooterDiagnosticsView } from "./FooterDiagnostics";
import {
  buildCpuHardwareCardModel,
  buildCpuTelemetryPanelModel,
  buildEngineLogRows,
  buildGpuHardwareCardModel,
  buildSolverProfilePanelModel,
  buildSolverTracePanelModel,
  buildTimestepQualificationPanelModel,
  countEngineLogLevels,
  filterEngineLogRows,
  isEngineLogPinnedToBottom,
  resolveEngineSecondaryPanels,
  resolveUtilizationTone,
  serializeEngineDiagnosticsSnapshot,
  serializeEngineLogRows,
  serializeSolverProfileRows,
} from "./FooterDiagnostics.model";

const PROFILE_SAMPLE_TIME_MS = new Date(2026, 0, 2, 3, 4, 5, 123).getTime();
type SolverTraceResource = NonNullable<
  SolverProfileResource["latest_samples"][number]["trace"]
>;

const profile: SolverProfileResource = {
  rates: {
    end_to_end_steps_per_second: {
      source_revision: 3,
      value: 2,
      window_step_count: 10,
      window_wall_time_ns: 5_000_000_000,
    },
    published_steps_per_second: {
      source_revision: 7,
      value: 1,
      window_step_count: 3,
      window_wall_time_ns: 3_000_000_000,
    },
    solver_steps_per_second: {
      source_revision: 3,
      value: 5,
      window_step_count: 10,
      window_wall_time_ns: 2_000_000_000,
    },
  },
  aggregates: {
    average_demag_ns: 2_000_000,
    average_exchange_ns: 150_000,
    average_total_ns: 5_000_000,
    max_total_ns: 5_000_000,
    sample_count: 1,
  },
  artifact_refs: ["diagnostics/solver_profile.jsonl"],
  live_publisher: {
    coalesced_wake_count: 4,
    disconnected_wake_count: 0,
    last_clone_wall_time_ns: 8_000,
    last_merge_wall_time_ns: 12_000,
    last_payload_estimated_bytes: 45 * 1024,
    last_publish_lag_wall_time_ns: 2_000_000,
    last_publish_wall_time_ns: 3_000_000,
    last_replace_wall_time_ns: 20_000,
    max_clone_wall_time_ns: 8_000,
    max_merge_wall_time_ns: 12_000,
    max_payload_estimated_bytes: 45 * 1024,
    max_publish_lag_wall_time_ns: 2_000_000,
    max_publish_wall_time_ns: 3_000_000,
    max_replace_wall_time_ns: 20_000,
    publish_count: 7,
    replace_count: 11,
    total_clone_wall_time_ns: 16_000,
    total_merge_wall_time_ns: 24_000,
    total_publish_lag_wall_time_ns: 4_000_000,
    total_publish_wall_time_ns: 6_000_000,
    total_replace_wall_time_ns: 40_000,
  },
  config: {
    emit_engine_log: true,
    enabled: true,
    max_samples: 32,
    persist_artifact: true,
    sample_every: 1,
  },
  preview_3d_disabled: false,
  latest_samples: [
    {
      demag_solves: 1,
      demag_solver: "CG",
      demag_preconditioner: "JACOBI",
      demag_solver_setup_reused: true,
      demag_subphase_sum_ns: 1_900_000,
      demag_subphases: [
        {
          id: "demag_solver_apply",
          label: "demag_solver_apply",
          percent_of_total: 38,
          wall_time_ns: 1_900_000,
        },
      ],
      delta_wall_time_ns: null,
      dt: 1e-13,
      artifact_enqueue_bytes: 4 * 1024,
      artifact_queue_depth_current: 1,
      artifact_queue_depth_max: 3,
      artifact_field_snapshot_writer_wall_time_ns: 3_000_000,
      artifact_native_field_snapshot_writer_wall_time_ns: 0,
      artifact_scalar_row_writer_wall_time_ns: 1_000_000,
      artifact_writer_job_wall_time_ns: 4_000_000,
      artifact_writer_jobs_completed: 2,
      field_copy_bytes: 24 * 1024 * 1024,
      finalization_field_copy_bytes: 8 * 1024,
      finalization_field_copy_wall_time_ns: 70_000,
      finalization_wall_time_ns: 80_000,
      hot_loop_control_scalar_d2h_bytes: 16,
      hot_loop_control_scalar_host_sync_count: 2,
      hot_loop_host_sync_count: 2,
      missing_ns: 25_000,
      native_ffi_overhead_wall_time_ns: 25_000,
      phase_sum_ns: 4_975_000,
      phase_windows: [
        {
          id: "demag_total",
          label: "Demag total",
          max_wall_time_ns: 2_100_000,
          mean_wall_time_ns: 2_000_000,
          sum_wall_time_ns: 6_000_000,
        },
      ],
      phases: [
        {
          id: "exchange",
          label: "exchange",
          percent_of_total: 3,
          wall_time_ns: 150_000,
        },
        {
          id: "demag_total",
          label: "demag_total",
          percent_of_total: 40,
          wall_time_ns: 2_000_000,
        },
        {
          id: "rhs_total",
          label: "rhs_total",
          percent_of_total: 60,
          wall_time_ns: 3_000_000,
        },
        {
          id: "relax_preconditioner",
          label: "relax_preconditioner",
          percent_of_total: 15,
          wall_time_ns: 750_000,
        },
        {
          id: "field_copy",
          label: "field_copy",
          percent_of_total: 5,
          wall_time_ns: 250_000,
        },
        {
          id: "artifact_enqueue",
          label: "artifact_enqueue",
          percent_of_total: 2,
          wall_time_ns: 100_000,
        },
        {
          id: "native_ffi_overhead",
          label: "native_ffi_overhead",
          percent_of_total: 1,
          wall_time_ns: 25_000,
        },
        {
          id: "finalization",
          label: "finalization",
          percent_of_total: 2,
          wall_time_ns: 80_000,
        },
        {
          id: "relax_gradient",
          label: "relax_gradient",
          percent_of_total: 1,
          wall_time_ns: 30_000,
        },
        {
          id: "relax_state_upload",
          label: "relax_state_upload",
          percent_of_total: 1,
          wall_time_ns: 15_000,
        },
        {
          id: "relax_metric",
          label: "relax_metric",
          percent_of_total: 1,
          wall_time_ns: 10_000,
        },
        {
          id: "relax_line_search",
          label: "relax_line_search",
          percent_of_total: 1,
          wall_time_ns: 5_000,
        },
      ],
      poisson_final_residual: 1e-8,
      poisson_iterations: 12,
      rejected_attempts: 0,
      rhs_evaluations: 2,
      sample_time_unix_ms: PROFILE_SAMPLE_TIME_MS,
      sample_kinds: ["normal_step"],
      span_first_step: 11,
      span_last_step: 13,
      span_monotonic_wall_time_ns: 100_000_000,
      span_step_count: 3,
      profiled_step_total_ns: 30_000_000,
      native_solver_wall_time_ns: 15_000_000,
      unprofiled_gap_total_ns: 70_000_000,
      unprofiled_gap_per_step_ns: 23_333_333,
      step: 12,
      threading: {
        cap_reason: "auto-small-mesh-cap",
        effective_omp_threads: 1,
        mfem_device: null,
        openmp_available: true,
        openmp_compiled: true,
        requested_omp_threads: 8,
        thread_mode: "manual",
      },
      time: 1e-12,
      total_ns: 5_000_000,
    },
  ],
  revision: 3,
  state: "enabled",
  threading: null,
};

const completeTrace: SolverTraceResource = {
  api_revision: 11,
  completeness: "complete",
  format: "fullmag.solver_trace.v1",
  segments: {
    api_revision_visibility_ns: {
      clock_domain: "server_monotonic",
      duration_ns: 3_000_000,
      kind: "api_revision_visibility",
    },
    browser_decode_to_commit_ns: {
      clock_domain: "browser_performance",
      duration_ns: 5_000_000,
      kind: "browser_decode_to_commit",
    },
    browser_fetch_ns: {
      clock_domain: "browser_performance",
      duration_ns: 4_000_000,
      kind: "browser_fetch",
    },
    commit_to_animation_frame_ns: {
      clock_domain: "browser_performance",
      duration_ns: 6_000_000,
      kind: "commit_to_animation_frame",
    },
    native_to_runner_callback_ns: {
      clock_domain: "server_monotonic",
      duration_ns: 1_000_000,
      kind: "native_to_runner_callback",
    },
    publisher_apply_ns: {
      clock_domain: "server_monotonic",
      duration_ns: 1_000_000,
      kind: "publisher_apply",
    },
    publisher_queue_ns: {
      clock_domain: "server_monotonic",
      duration_ns: 2_000_000,
      kind: "publisher_queue",
    },
    runner_callback_to_publisher_enqueue_ns: {
      clock_domain: "server_monotonic",
      duration_ns: 1_000_000,
      kind: "runner_callback_to_publisher_enqueue",
    },
  },
  trace_id: {
    accepted_step: 12,
    run_generation: "run",
    sample_sequence: 1,
    stage_sequence: 0,
    value: "run:0:12:1",
  },
  unaccounted_browser_ns: 8_000,
  unaccounted_server_ns: 7_000,
};

describe("FooterDiagnostics", () => {
  it("builds a bounded solver-to-render waterfall for the latest sampled trace", () => {
    const model = buildSolverTracePanelModel({
      ...profile,
      latest_samples: [
        {
          ...profile.latest_samples[0]!,
          trace: completeTrace,
        },
      ],
    });

    expect(model).toMatchObject({
      completeness: "complete",
      completenessLabel: "Complete (server + browser)",
      step: 12,
      traceId: "run:0:12:1",
      totalNs: 23_000_000,
      unaccountedBrowser: "8.0 us",
      unaccountedServer: "7.0 us",
    });
    expect(model.segments.map((segment) => segment.id)).toEqual([
      "native_to_runner_callback_ns",
      "runner_callback_to_publisher_enqueue_ns",
      "publisher_queue_ns",
      "publisher_apply_ns",
      "api_revision_visibility_ns",
      "browser_fetch_ns",
      "browser_decode_to_commit_ns",
      "commit_to_animation_frame_ns",
    ]);
    expect(model.segments[0]).toMatchObject({
      clockDomain: "server",
      duration: "1.0 ms",
      percent: expect.closeTo((1 / 23) * 100, 5),
    });
    expect(model.segments[5]).toMatchObject({
      clockDomain: "browser",
      duration: "4.0 ms",
      percent: expect.closeTo((4 / 23) * 100, 5),
    });
  });

  it("marks server-only traces and missing traces without inventing browser timings", () => {
    const serverOnly = buildSolverTracePanelModel({
      ...profile,
      latest_samples: [
        {
          ...profile.latest_samples[0]!,
          trace: {
            ...completeTrace,
            api_revision: null,
            completeness: "server_only",
            segments: {},
          },
        },
      ],
    });
    const missing = buildSolverTracePanelModel(profile);

    expect(serverOnly).toMatchObject({
      completeness: "server_only",
      completenessLabel: "Server-only (browser not observed)",
      segments: [],
      traceId: "run:0:12:1",
      totalNs: 0,
    });
    expect(missing).toMatchObject({
      completeness: "not_sampled",
      completenessLabel: "Not sampled",
      segments: [],
      traceId: null,
      totalNs: 0,
    });
  });

  it("warns when the exact LLG timestep lane is unvalidated", () => {
    const model = buildTimestepQualificationPanelModel({
      ...profile,
      timestep_qualification: {
        backend: "fem",
        capability_id: "llg_td_policy_v1",
        device: "gpu",
        integrator: "rk45",
        precision: "double",
        qualification_id: "explicit_adaptive_fem_gpu_double",
        qualification_registry_version:
          "fullmag.llg_timestep_qualification_registry.v1",
        timestep_policy: "adaptive",
        validation_state: "unvalidated",
      },
    });

    expect(model).toEqual({
      detail: "No exact artifact/runtime-source binding.",
      label: "LLG timestep: Unvalidated",
      warning: true,
    });
  });

  it("does not warn for a physics-validated LLG timestep lane", () => {
    const model = buildTimestepQualificationPanelModel({
      ...profile,
      timestep_qualification: {
        backend: "fem",
        capability_id: "llg_td_policy_v1",
        device: "cpu",
        integrator: "rk45",
        precision: "double",
        qualification_id: "explicit_fixed_fem_cpu_double",
        qualification_registry_version:
          "fullmag.llg_timestep_qualification_registry.v1",
        timestep_policy: "fixed",
        validation_state: "physics_validated",
      },
    });

    expect(model).toEqual({
      detail: "Registry fullmag.llg_timestep_qualification_registry.v1.",
      label: "LLG timestep: Physics validated",
      warning: false,
    });
  });

  it("builds CPU telemetry rows from host and process samples", () => {
    const cpu: CpuTelemetryResource = {
      logical_cpus: 40,
      memory_total_mb: 32000,
      memory_used_mb: 12000,
      model_name: "AMD Ryzen Threadripper",
      process_cpu_percent: 385.2,
      process_rss_mb: 512,
      process_threads: 44,
      sample_time_unix_ms: 1,
      status: "available",
      utilization_cpu_percent: 62.4,
    };

    const model = buildCpuTelemetryPanelModel(cpu);

    expect(model.status).toBe("available");
    expect(model.rows).toEqual([
      {
        id: "host",
        label: "AMD Ryzen Threadripper",
        memory: "12000 / 32000 MB",
        utilization: "62%",
      },
      {
        id: "process",
        label: "Fullmag API",
        memory: "512 MB RSS",
        utilization: "385%",
      },
      {
        id: "threads",
        label: "Threads",
        memory: "44 process",
        utilization: "40 logical",
      },
    ]);
  });

  it("labels truthful rates and adjacent monotonic counter deltas", () => {
    const twoSamples = structuredClone(profile);
    twoSamples.latest_samples.unshift({
      ...structuredClone(profile.latest_samples[0]!),
      artifact_queue_depth_current: 2,
      artifact_queue_depth_max: 9,
      artifact_writer_jobs_completed: 1,
      artifact_writer_job_wall_time_ns: 1_000_000,
      hot_loop_host_sync_count: 1,
      hot_loop_control_scalar_host_sync_count: 1,
      hot_loop_control_scalar_d2h_bytes: 8,
      sample_time_unix_ms: PROFILE_SAMPLE_TIME_MS - 1_000,
      step: 11,
    });
    const model = buildSolverProfilePanelModel(twoSamples);
    expect(model.rateSummary).toContain("Solver 5.00 steps/s (10 / 2.00 s)");
    expect(model.rateSummary).toContain("End-to-end 2.00 steps/s (10 / 5.00 s)");
    expect(model.rateSummary).toContain("Published 1.00 steps/s (3 / 3.00 s)");
    expect(model.rows[0]?.artifact).toContain("queue current 1 / max 3");
    expect(model.rows[0]?.artifact).toContain("writer delta 1");
    expect(model.rows[0]?.gpuSync).toContain("delta 1 sync");
    expect(model.rows[0]?.gpuSync).toContain("cumulative 2 sync");
  });

  it("marks deltas unavailable when the retained ring has no predecessor", () => {
    const model = buildSolverProfilePanelModel(profile);

    expect(model.rows[0]?.artifact).toContain("writer delta unavailable");
    expect(model.rows[0]?.gpuSync).toContain("delta unavailable");
    expect(model.rows[0]?.artifact).toContain("writer cumulative 2 / 4.0 ms");
    expect(model.rows[0]?.gpuSync).toContain("cumulative 2 sync");
  });

  it("labels monotonic-step counter resets instead of fabricating zero deltas", () => {
    const resetProfile = structuredClone(profile);
    resetProfile.latest_samples = [
      {
        ...structuredClone(profile.latest_samples[0]!),
        artifact_writer_jobs_completed: 5,
        artifact_writer_job_wall_time_ns: 8_000_000,
        hot_loop_host_sync_count: 7,
        sample_time_unix_ms: PROFILE_SAMPLE_TIME_MS - 1_000,
        step: 11,
      },
      {
        ...structuredClone(profile.latest_samples[0]!),
        artifact_writer_jobs_completed: 2,
        artifact_writer_job_wall_time_ns: 1_000_000,
        hot_loop_host_sync_count: 1,
        step: 12,
      },
    ];

    const model = buildSolverProfilePanelModel(resetProfile);
    expect(model.rows[0]?.artifact).toContain("writer delta reset");
    expect(model.rows[0]?.gpuSync).toContain("delta reset");
  });

  it("does not infer deltas from reversed or out-of-order samples", () => {
    const reversed = structuredClone(profile);
    reversed.latest_samples = [
      structuredClone(profile.latest_samples[0]!),
      {
        ...structuredClone(profile.latest_samples[0]!),
        artifact_writer_jobs_completed: 3,
        artifact_writer_job_wall_time_ns: 5_000_000,
        hot_loop_host_sync_count: 3,
        sample_time_unix_ms: PROFILE_SAMPLE_TIME_MS - 1_000,
        step: 11,
      },
    ];

    const model = buildSolverProfilePanelModel(reversed);
    expect(model.rows[0]?.step).toBe("11");
    expect(model.rows[0]?.artifact).toContain("writer delta unavailable");
    expect(model.rows[0]?.gpuSync).toContain("delta unavailable");
  });

  it("builds solver profile rows and warns when OpenMP is effectively single-threaded", () => {
    const model = buildSolverProfilePanelModel(profile);

    expect(model.state).toBe("enabled");
    expect(model.sampleCount).toBe(1);
    expect(model.threadSummary).toBe("OMP 8->1 | manual | auto-small-mesh-cap");
    expect(model.hasSingleThreadWarning).toBe(true);
    expect(model.previewModeSummary).toBe("3D preview enabled");
    expect(model.windowPhaseSummary).toBe(
      "Window phases: Demag total sum 6.0 ms / mean 2.0 ms / max 2.1 ms",
    );
    expect(model.livePublisherSummary).toBe(
      "Live publish 7 / replace 20.0 us / merge 12.0 us / clone 8.0 us / sync 3.0 ms / lag 2.0 ms / payload 45.0 KiB / coalesced 4",
    );
    expect(model.rows[0]).toMatchObject({
      artifact:
        "enqueue now 100.0 us / 4.0 KiB / queue current 1 / max 3 / writer delta unavailable / writer cumulative 2 / 4.0 ms",
      demag: "2.0 ms",
      demagDetail: "CG/JACOBI / 1 solve / 12 it / res 1.0e-8 / apply 1.9 ms",
      demagSetup: "reused",
      deepClones: "0",
      exchange: "150.0 us",
      fieldCopy: "250.0 us / 24.0 MiB",
      finalization: "80.0 us / 8.0 KiB",
      gapPerStep: "23.3 ms",
      gapTotal: "70.0 ms",
      gpuSync: "delta unavailable / cumulative 2 sync / ctrl 2 / 16 B",
      missing: "25.0 us",
      nativeFfi: "25.0 us / upload 15.0 us / grad 30.0 us / metric 10.0 us / ls 5.0 us",
      relaxPreconditioner: "750.0 us",
      rhs: "3.0 ms",
      clock: "03:04:05.123",
      spanSteps: "11-13 (3)",
      spanWall: "100.0 ms",
      step: "12",
      total: "5.0 ms",
    });
  });

  it("separates sampled RK and HYPRE timings and marks missing samples", () => {
    const sampled = structuredClone(profile);
    sampled.latest_samples[0] = {
      ...sampled.latest_samples[0]!,
      demag_hypre_device_elapsed_time_ns: 50_000,
      demag_hypre_host_api_wall_time_ns: 40_000,
      demag_hypre_timed_solve_count: 4,
      rk_transaction_capture_bytes: 1_024,
      rk_transaction_capture_device_elapsed_time_ns: 20_000,
      rk_transaction_capture_host_wall_time_ns: 10_000,
      rk_transaction_commit_count: 4,
      rk_transaction_restore_device_elapsed_time_ns: 30_000,
      rk_transaction_restore_host_wall_time_ns: 20_000,
      rk_transaction_rollback_count: 2,
      timing_semantics: [
        {
          id: "rk_transaction_capture_host_wall_time_ns",
          kind: "exclusive",
        },
        {
          id: "rk_transaction_capture_device_elapsed_time_ns",
          kind: "device_elapsed",
        },
        {
          id: "rk_transaction_restore_host_wall_time_ns",
          kind: "exclusive",
        },
        {
          id: "demag_hypre_host_api_wall_time_ns",
          kind: "inclusive",
        },
        {
          id: "demag_hypre_device_elapsed_time_ns",
          kind: "device_elapsed",
        },
      ],
    };

    const sampledModel = buildSolverProfilePanelModel(sampled);
    expect(sampledModel.timingSummary).toEqual({
      hypreGpuElapsed: "50.0 us",
      hypreHostApi: "40.0 us",
      rkCheckpoint: "capture 10.0 us / restore 20.0 us / bytes 1.0 KiB",
      rollback: "rollback 2 / commit 4",
    });
    expect(sampledModel.timingSemanticsTooltip).toContain("exclusive");
    expect(sampledModel.timingSemanticsTooltip).toContain("device_elapsed");

    const missingModel = buildSolverProfilePanelModel(profile);
    expect(missingModel.timingSummary).toEqual({
      hypreGpuElapsed: "Not sampled",
      hypreHostApi: "Not sampled",
      rkCheckpoint: "Not sampled",
      rollback: "Not sampled",
    });
  });

  it("uses unique row identities when profiler samples share the same step", () => {
    const duplicateStepProfile: SolverProfileResource = {
      ...profile,
      aggregates: {
        ...profile.aggregates,
        sample_count: 2,
      },
      latest_samples: [
        profile.latest_samples[0],
        {
          ...profile.latest_samples[0],
          delta_wall_time_ns: 2_333_000_000,
          sample_time_unix_ms: PROFILE_SAMPLE_TIME_MS + 2_333,
          span_first_step: 14,
          span_last_step: 16,
          span_monotonic_wall_time_ns: 2_333_000_000,
          time: 2e-12,
          total_ns: 6_000_000,
        },
      ],
    };
    const model = buildSolverProfilePanelModel(duplicateStepProfile);

    expect(model.rows.map((row) => row.step)).toEqual(["12", "12"]);
    expect(model.rows.map((row) => row.spanSteps)).toEqual([
      "14-16 (3)",
      "11-13 (3)",
    ]);
    expect(model.rows.map((row) => row.spanWall)).toEqual(["2.33 s", "100.0 ms"]);
    expect(new Set(model.rows.map((row) => row.id)).size).toBe(2);
  });

  it("labels profiler samples captured with 3D preview disabled", () => {
    const model = buildSolverProfilePanelModel({
      ...profile,
      preview_3d_disabled: true,
    });

    expect(model.previewModeSummary).toBe("3D preview disabled for benchmark");
  });

  it("serializes visible solver profiler rows for clipboard copy", () => {
    const model = buildSolverProfilePanelModel(profile);

    expect(serializeSolverProfileRows(model.rows)).toBe(
      [
        "Last step\tClock\tSpan steps\tSpan wall\tGap total\tGap/step\tTotal (last step)\tExchange (last step)\tDemag (last step)\tDemag detail\tSetup\tRelax prec.\tRHS\tPreview\tCache\tField copy\tArtifact\tFinalization\tGPU sync\tNative\tOrchestr.\tMissing\tDeep clones (last step)",
        "12\t03:04:05.123\t11-13 (3)\t100.0 ms\t70.0 ms\t23.3 ms\t5.0 ms\t150.0 us\t2.0 ms\tCG/JACOBI / 1 solve / 12 it / res 1.0e-8 / apply 1.9 ms\treused\t750.0 us\t3.0 ms\t0 ns\t0 ns\t250.0 us / 24.0 MiB\tenqueue now 100.0 us / 4.0 KiB / queue current 1 / max 3 / writer delta unavailable / writer cumulative 2 / 4.0 ms\t80.0 us / 8.0 KiB\tdelta unavailable / cumulative 2 sync / ctrl 2 / 16 B\t25.0 us / upload 15.0 us / grad 30.0 us / metric 10.0 us / ls 5.0 us\t0 ns\t25.0 us\t0",
      ].join("\n"),
    );
  });

  it("degrades safely for an older profiler payload without interval fields", () => {
    const older = structuredClone(profile) as SolverProfileResource;
    const sample = older.latest_samples[0] as unknown as Record<string, unknown>;
    for (const key of [
      "span_first_step", "span_last_step", "span_step_count",
      "span_monotonic_wall_time_ns", "unprofiled_gap_total_ns",
      "unprofiled_gap_per_step_ns", "phase_windows", "step_update_deep_clone_count",
    ]) delete sample[key];

    const model = buildSolverProfilePanelModel(older);
    expect(model.rows[0]).toMatchObject({
      spanSteps: "12-12 (1)",
      spanWall: "5.0 ms",
      gapTotal: "0 ns",
      deepClones: "0",
    });
    expect(model.windowPhaseSummary).toBe("Window phases pending");
  });

  it("keeps the profiler panel idle when the resource is missing", () => {
    const model = buildSolverProfilePanelModel(null);

    expect(model.rows).toEqual([]);
    expect(model.allRows).toEqual([]);
    expect(model.sampleCount).toBe(0);
    expect(model.threadSummary).toBe("Threading pending");
    expect(model.previewModeSummary).toBe("Preview mode pending");
    expect(model.windowPhaseSummary).toBe("Window phases pending");
    expect(model.hasSingleThreadWarning).toBe(false);
  });

  it("builds hardware card models with visual utilization meters, tones, and compact units", () => {
    const cpu: CpuTelemetryResource = {
      load_average_15m: 1.25,
      load_average_1m: 2.5,
      load_average_5m: 1.8,
      logical_cpus: 48,
      memory_total_mb: 201_285,
      memory_used_mb: 76_931,
      model_name: "AMD Ryzen Threadripper 3960X 24-Core Processor",
      process_cpu_percent: 12.4,
      process_rss_mb: 23_072,
      process_threads: 44,
      sample_time_unix_ms: 1000,
      status: "available",
      utilization_cpu_percent: 78.2,
    };
    const gpu: GpuTelemetryResource = {
      devices: [
        {
          index: 0,
          memory_total_mb: 16_376,
          memory_used_mb: 6_028,
          name: "NVIDIA GeForce RTX 4080 SUPER",
          temperature_c: 64.4,
          utilization_gpu_percent: 95,
          utilization_memory_percent: 42,
        },
      ],
      sample_time_unix_ms: 1000,
      status: "available",
    };

    const cpuCard = buildCpuHardwareCardModel(cpu);
    expect(cpuCard).toMatchObject({
      available: true,
      hostUtilizationLabel: "78%",
      hostUtilizationPercent: 78,
      hostUtilizationTone: "warning",
      loadAverageLabel: "2.50 / 1.80 / 1.25",
      memoryCompactLabel: "75.1 / 196.6 GiB",
      memoryExactLabel: "76931 / 201285 MB",
      memoryPercent: 38,
      memoryTone: "accent",
      modelName: "AMD Ryzen Threadripper 3960X 24-Core Processor",
      processCpuLabel: "12%",
      processRssCompactLabel: "22.5 GiB RSS",
      processRssExactLabel: "23072 MB RSS",
      statusTone: "success",
      threadsLabel: "44 / 48",
    });

    const gpuCard = buildGpuHardwareCardModel(gpu);
    expect(gpuCard.available).toBe(true);
    expect(gpuCard.statusTone).toBe("success");
    expect(gpuCard.devices[0]).toMatchObject({
      memoryCompactLabel: "5.9 / 16.0 GiB",
      memoryControllerLabel: "42%",
      memoryExactLabel: "6028 / 16376 MB",
      memoryPercent: 37,
      memoryTone: "accent",
      name: "NVIDIA GeForce RTX 4080 SUPER",
      temperatureLabel: "64 °C",
      utilizationLabel: "95%",
      utilizationPercent: 95,
      utilizationTone: "danger",
    });

    expect(resolveUtilizationTone(40)).toBe("accent");
    expect(resolveUtilizationTone(75)).toBe("warning");
    expect(resolveUtilizationTone(90)).toBe("danger");
  });

  it("keeps Engine Log and Profiler collapsed in compact dock by default and auto-promotes in tall dock when populated", () => {
    // Compact dock: both stay collapsed by default even when logs or profiler data exist.
    expect(
      resolveEngineSecondaryPanels({
        hasTimestepWarning: false,
        isTallDock: false,
        logEntryCount: 0,
        profilerActive: false,
        profilerSampleCount: 0,
        userLogOverride: null,
        userProfilerOverride: null,
      }),
    ).toEqual({
      logExpanded: false,
      logHasContent: false,
      openCount: 0,
      profilerExpanded: false,
      profilerHasContent: false,
    });

    expect(
      resolveEngineSecondaryPanels({
        hasTimestepWarning: true,
        isTallDock: false,
        logEntryCount: 5,
        profilerActive: true,
        profilerSampleCount: 12,
        userLogOverride: null,
        userProfilerOverride: null,
      }),
    ).toEqual({
      logExpanded: false,
      logHasContent: true,
      openCount: 0,
      profilerExpanded: false,
      profilerHasContent: true,
    });

    // Tall dock: auto-promotes populated sections while respecting explicit user overrides.
    expect(
      resolveEngineSecondaryPanels({
        hasTimestepWarning: false,
        isTallDock: true,
        logEntryCount: 3,
        profilerActive: false,
        profilerSampleCount: 0,
        userLogOverride: null,
        userProfilerOverride: null,
      }),
    ).toMatchObject({
      logExpanded: true,
      logHasContent: true,
      openCount: 1,
      profilerExpanded: false,
    });

    expect(
      resolveEngineSecondaryPanels({
        hasTimestepWarning: true,
        isTallDock: true,
        logEntryCount: 3,
        profilerActive: false,
        profilerSampleCount: 0,
        userLogOverride: false,
        userProfilerOverride: null,
      }),
    ).toMatchObject({
      logExpanded: false,
      openCount: 1,
      profilerExpanded: true,
      profilerHasContent: true,
    });

    // Explicit user open overrides work in compact dock too.
    expect(
      resolveEngineSecondaryPanels({
        hasTimestepWarning: false,
        isTallDock: false,
        logEntryCount: 0,
        profilerActive: false,
        profilerSampleCount: 0,
        userLogOverride: true,
        userProfilerOverride: true,
      }),
    ).toMatchObject({
      logExpanded: true,
      openCount: 2,
      profilerExpanded: true,
    });
  });

  it("filters, counts, clears, auto-scroll checks, and serializes engine log entries", () => {
    const entries: EngineLogResource["entries"] = [
      {
        level: "info",
        message: "Solver initialized on GPU",
        phase_id: "init",
        source: "solver",
        timestamp_unix_ms: Date.UTC(2026, 0, 2, 10, 0, 1),
      },
      {
        level: "warning",
        message: "Timestep reduced near saturation",
        phase_id: "llg",
        source: "rk45",
        timestamp_unix_ms: Date.UTC(2026, 0, 2, 10, 0, 2),
      },
      {
        level: "error",
        message: "HYPRE preconditioner diverged",
        phase_id: "demag",
        source: "hypre",
        timestamp_unix_ms: Date.UTC(2026, 0, 2, 10, 0, 3),
      },
    ];

    const rows = buildEngineLogRows(entries);
    expect(countEngineLogLevels(rows)).toEqual({
      debug: 0,
      error: 1,
      info: 1,
      total: 3,
      warn: 1,
    });

    expect(filterEngineLogRows(rows, { level: "warn", query: "" })).toHaveLength(1);
    expect(
      filterEngineLogRows(rows, { level: "all", query: "hypre" }).map(
        (row) => row.message,
      ),
    ).toEqual(["HYPRE preconditioner diverged"]);

    const afterClear = buildEngineLogRows(entries, 2);
    expect(afterClear.map((row) => row.message)).toEqual([
      "HYPRE preconditioner diverged",
    ]);
    // Resets baseline automatically if a new session starts with fewer entries.
    expect(buildEngineLogRows(entries.slice(0, 1), 2)).toHaveLength(1);

    expect(serializeEngineLogRows(rows.slice(0, 2))).toBe(
      "[10:00:01 UTC] INFO (solver/init) Solver initialized on GPU\n[10:00:02 UTC] WARNING (rk45/llg) Timestep reduced near saturation",
    );

    expect(
      isEngineLogPinnedToBottom({
        clientHeight: 120,
        scrollHeight: 400,
        scrollTop: 274,
      }),
    ).toBe(true);
    expect(
      isEngineLogPinnedToBottom({
        clientHeight: 120,
        scrollHeight: 400,
        scrollTop: 180,
      }),
    ).toBe(false);
  });

  it("serializes a unified Engine diagnostics snapshot combining performance, CPU, GPU, profiler, and logs", () => {
    const perf: RunPerformanceResource = {
      attempt_id: "attempt-1",
      collection_overhead_ns: 50_000,
      elapsed_monotonic_ns: 10_000_000_000,
      first_step_index: 0,
      gpu_scope: "whole_device",
      gpu_unavailable_reason: null,
      latest_evaluate_host_wall_ns: 200_000,
      latest_rejected_attempts: 0,
      latest_step_wall_ns: 5_000_000,
      ownership_epoch: 1,
      points: [
        {
          cpu_percent: 220,
          elapsed_monotonic_ns: 10_000_000_000,
          gpu_memory_bytes: 6 * 1024 * 1024 * 1024,
          gpu_percent: 95,
          gpu_power_watts: 210,
          rss_bytes: 2 * 1024 * 1024 * 1024,
          step_index: 100,
        },
      ],
      reason: null,
      revision: "perf:1",
      rows_dropped: 0,
      run_id: "run-1",
      sample_sequence: 10,
      state: "running",
      step_id: "stage-1",
      step_index: 100,
      task_id: "task-1",
      unique_step_callback_records: 100,
    };

    const snapshot = serializeEngineDiagnosticsSnapshot({
      cpu: {
        logical_cpus: 24,
        memory_total_mb: 65_536,
        memory_used_mb: 16_384,
        model_name: "AMD EPYC",
        process_cpu_percent: 15,
        process_rss_mb: 2048,
        process_threads: 16,
        sample_time_unix_ms: 1,
        status: "available",
        utilization_cpu_percent: 55,
      },
      engineLogRows: buildEngineLogRows([
        {
          level: "error",
          message: "Sample failure",
          timestamp_unix_ms: Date.UTC(2026, 0, 2, 10, 0, 0),
        },
      ]),
      gpu: {
        devices: [
          {
            index: 0,
            memory_total_mb: 16_384,
            memory_used_mb: 8_192,
            name: "RTX 4080 SUPER",
            temperature_c: 62,
            utilization_gpu_percent: 92,
            utilization_memory_percent: 50,
          },
        ],
        sample_time_unix_ms: 1,
        status: "available",
      },
      performance: perf,
      performanceStatusLabel: "Running",
      profile,
    });

    expect(snapshot).toContain("=== Fullmag Engine Diagnostics Snapshot ===");
    expect(snapshot).toContain("Automatic Performance (Running)");
    expect(snapshot).toContain("CPU (Available): AMD EPYC");
    expect(snapshot).toContain("RTX 4080 SUPER: 92% load");
    expect(snapshot).toContain("Profiler: Enabled | 1 samples");
    expect(snapshot).toContain("Engine Log: 1 entries (1 errors, 0 warnings, 0 info, 0 debug)");
  });

  it("renders dynamic compact layout, interactive drawers, filtering, profiler toggle, and clipboard copy", async () => {
    const writeText = vi.fn(async () => undefined);
    const dom = installSimulationPreparationTestDom({
      clipboard: { writeText },
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);

    const onToggleProfiler = vi.fn(async () => "Solver profiler enabled.");
    const runPerformance = {
      data: {
        attempt_id: "a1",
        collection_overhead_ns: 100_000,
        elapsed_monotonic_ns: 2_000_000_000,
        first_step_index: 0,
        gpu_scope: "whole_device",
        gpu_unavailable_reason: null,
        latest_evaluate_host_wall_ns: 100_000,
        latest_rejected_attempts: 0,
        latest_step_wall_ns: 1_000_000,
        ownership_epoch: 1,
        points: [],
        reason: null,
        revision: "perf:1",
        rows_dropped: 0,
        run_id: "run-1",
        sample_sequence: 1,
        state: "running",
        step_id: "stage-1",
        step_index: 20,
        task_id: "task-1",
        unique_step_callback_records: 20,
      },
      error: null,
      refreshError: null,
      status: "ready",
    } as unknown as RunPerformanceResourceState;

    const cpuData: CpuTelemetryResource = {
      logical_cpus: 48,
      memory_total_mb: 201_285,
      memory_used_mb: 76_931,
      model_name: "AMD Ryzen Threadripper 3960X",
      process_cpu_percent: 4,
      process_rss_mb: 23_072,
      process_threads: 32,
      sample_time_unix_ms: 1,
      status: "available",
      utilization_cpu_percent: 66,
    };

    const gpuData: GpuTelemetryResource = {
      devices: [
        {
          index: 0,
          memory_total_mb: 16_376,
          memory_used_mb: 6_028,
          name: "NVIDIA GeForce RTX 4080 SUPER",
          temperature_c: 61,
          utilization_gpu_percent: 95,
          utilization_memory_percent: 40,
        },
      ],
      sample_time_unix_ms: 1,
      status: "available",
    };

    const root = createRoot(container as unknown as Element);
    try {
      // 1. Default compact state: empty log & inactive profiler stay collapsed to tray pills.
      await act(async () => {
        root.render(
          createElement(FooterDiagnosticsView, {
            canToggleProfiler: true,
            cpuData,
            engineLogData: { entries: [], revision: 0, total: 0 },
            gpuData,
            onToggleProfiler,
            profilerDisabledReason: null,
            runPerformance,
            solverProfileData: {
              ...profile,
              aggregates: { ...profile.aggregates, sample_count: 0 },
              config: { ...profile.config, enabled: false },
              latest_samples: [],
              state: "disabled",
            },
          }),
        );
      });

      const host = container.querySelector(".fm-footer-diagnostics");
      expect(host?.getAttribute("data-secondary-count")).toBe("0");
      expect(container.querySelector('[id="fm-engine-log-panel"]')).toBeNull();
      expect(container.querySelector('[id="fm-engine-profiler-panel"]')).toBeNull();
      expect(container.querySelectorAll('[role="progressbar"]').length).toBe(4);
      expect(container.textContent).toContain("AMD Ryzen Threadripper 3960X");
      expect(container.textContent).toContain("NVIDIA GeForce RTX 4080 SUPER");

      // Automatic performance History toggle works in compact mode.
      const historyToggle = container.querySelector<HTMLButtonElement>(
        ".fm-auto-performance__history-toggle",
      );
      expect(historyToggle?.getAttribute("aria-pressed")).toBe("false");
      await act(async () => historyToggle?.click());
      expect(historyToggle?.getAttribute("aria-pressed")).toBe("true");
      expect(container.textContent).toContain("Recent history");
      await act(async () => historyToggle?.click());
      expect(historyToggle?.getAttribute("aria-pressed")).toBe("false");

      // 2. Clicking tray Engine Log pill opens it on demand with compact empty strip.
      const logTrayBtn = container.querySelector<HTMLButtonElement>(
        'button[aria-controls="fm-engine-log-panel"]',
      );
      expect(logTrayBtn?.getAttribute("aria-expanded")).toBe("false");
      await act(async () => logTrayBtn?.click());
      expect(logTrayBtn?.getAttribute("aria-expanded")).toBe("true");
      expect(
        container.querySelector('[id="fm-engine-log-panel"]')?.textContent,
      ).toContain("No engine log entries.");

      // 3. Clicking Enable profiler invokes command and expands Profiler drawer.
      const profilerToggleBtn = container.querySelector<HTMLButtonElement>(
        ".fm-footer-diagnostics__profiler-toggle",
      );
      await act(async () => profilerToggleBtn?.click());
      expect(onToggleProfiler).toHaveBeenCalledTimes(1);
      expect(
        container.querySelector('[id="fm-engine-profiler-panel"]'),
      ).not.toBeNull();

      // 4. Clicking Copy snapshot writes unified snapshot to clipboard.
      const copySnapshotBtn = container.querySelector<HTMLButtonElement>(
        'button[aria-label="Copy engine diagnostics snapshot"]',
      );
      expect(copySnapshotBtn?.hasAttribute("aria-pressed")).toBe(false);
      await act(async () => copySnapshotBtn?.click());
      expect(writeText).toHaveBeenCalledTimes(1);
      expect(writeText.mock.calls[0]?.[0]).toContain(
        "=== Fullmag Engine Diagnostics Snapshot ===",
      );

      // 5. Populated Engine Log + Profiler: filtering, clearing, restoring, and keyboard-scrollable tables.
      await act(async () => {
        root.render(
          createElement(FooterDiagnosticsView, {
            canToggleProfiler: true,
            cpuData,
            engineLogData: {
              entries: [
                {
                  level: "info",
                  message: "Warmup completed",
                  source: "solver",
                  timestamp_unix_ms: Date.UTC(2026, 0, 2, 12, 0, 0),
                },
                {
                  level: "error",
                  message: "Divergence detected",
                  source: "hypre",
                  timestamp_unix_ms: Date.UTC(2026, 0, 2, 12, 0, 1),
                },
              ],
              revision: 2,
              total: 2,
            },
            gpuData,
            onToggleProfiler,
            profilerDisabledReason: null,
            runPerformance,
            solverProfileData: profile,
          }),
        );
      });

      const logRegion = container.querySelector(
        '[aria-label="Engine log entries"]',
      );
      expect(logRegion?.getAttribute("role")).toBe("region");
      expect(logRegion?.getAttribute("tabindex")).toBe("0");
      expect(container.textContent).toContain("Warmup completed");
      expect(container.textContent).toContain("Divergence detected");

      // Filter to Error only.
      const errorChip = container.querySelector<HTMLButtonElement>(
        'button[data-level="error"]',
      );
      await act(async () => errorChip?.click());
      expect(errorChip?.getAttribute("aria-pressed")).toBe("true");
      expect(container.textContent).not.toContain("Warmup completed");
      expect(container.textContent).toContain("Divergence detected");

      // Filter by search query without null currentTarget crash (MO-7c).
      const searchInput = container.querySelector<HTMLInputElement>(
        'input[aria-label="Search engine log"]',
      );
      expect(searchInput).not.toBeNull();
      await act(async () => {
        if (searchInput) {
          searchInput.value = "Divergence";
          searchInput.dispatchEvent(new Event("input", { bubbles: true }));
          searchInput.dispatchEvent(new Event("change", { bubbles: true }));
        }
      });
      expect(container.textContent).toContain("Divergence detected");

      // Clear log view and restore.
      const clearBtn = container.querySelector<HTMLButtonElement>(
        'button[aria-label="Clear engine log view"]',
      );
      await act(async () => clearBtn?.click());
      expect(container.textContent).toContain("View cleared");
      const restoreBtn = Array.from(
        container.querySelectorAll<HTMLButtonElement>("button"),
      ).find((button) => button.textContent?.includes("Restore entries"));
      await act(async () => restoreBtn?.click());
      expect(container.textContent).toContain("Warmup completed");

      // Verify profiler keyboard-scrollable table region.
      const profilerTableRegion = container.querySelector(
        '[aria-label="Last-step profiler phases"]',
      );
      expect(profilerTableRegion?.getAttribute("role")).toBe("region");
      expect(profilerTableRegion?.getAttribute("tabindex")).toBe("0");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
