// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { AnalysisContextStore } from "@/kernel/analysis";
import type { HysteresisSupervisorLogResource } from "@/kernel/api/apiTypes";
import type { KernelApi } from "@/kernel/types";
import {
  buildHysteresisLoopChartOption,
  DEFAULT_HYSTERESIS_VIEW_SETTINGS,
  resolveHysteresisTargetFromSource,
  type HysteresisStageData,
} from "@/modules/analysis-hysteresis/hysteresisAnalysisModel";
import type { ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";

import {
  buildStudyExecutionProfileAssignment,
  createStudyExecutionProfileDraft,
  updateStudyExecutionProfileOverride,
} from "../../StudyExecutionProfileModel";
import {
  buildStudyGlobalMergePatch,
  createStudyGlobalDraft,
} from "../../StudyGlobalAuthoringModel";
import {
  createStudyStageDraft,
  seedCustomSupervisorDraftFromPriorMode,
  studyStageDraftToSceneStage,
  supervisorPresetEffectiveDefaults,
  validateStudyStageDraft,
} from "../../StudyStageAuthoringModel";
import { HysteresisSupervisorInspector } from "@/shared/domain/study/HysteresisSupervisorInspector";

const TEST_PALETTE: ResolvedChartThemePalette = {
  theme: "dark",
  fontFamily: "Inter",
  monoFontFamily: "JetBrains Mono",
  symbolFontFamily: "STIX Two Text",
  fontSize: 12,
  background: "#1e1e2e",
  panelBackground: "#181825",
  fieldBackground: "#11111b",
  tooltipBackground: "#1e1e2e",
  borderControl: "#45475a",
  borderSubtle: "#313244",
  textPrimary: "#cdd6f4",
  textSecondary: "#bac2de",
  textMuted: "#a6adc8",
  accent: "#89b4fa",
  accentText: "#89b4fa",
  success: "#a6e3a1",
  warning: "#f9e2af",
  danger: "#f38ba8",
  info: "#89dceb",
  live: "#94e2d5",
  axisX: "#f38ba8",
  axisY: "#a6e3a1",
  axisZ: "#89b4fa",
  series: ["#89b4fa", "#94e2d5", "#a6e3a1", "#fab387", "#cba6f7"],
};

const SAMPLE_SUPERVISOR_LOG: HysteresisSupervisorLogResource = {
  schema_version: "fullmag.hysteresis_supervisor_log.v1",
  revision: 4,
  stage_id: "hysteresis-1",
  stage_index: 0,
  live: false,
  summary: {
    schema_version: "fullmag.hysteresis_supervisor_summary.v1",
    mode: "auto",
    regime: "deterministic_zero_k",
    energy_lyapunov_enabled: true,
    thermal_kick_qualified: true,
    preflight_symmetry_risk: true,
    preflight_realism_applied: [],
    rollbacks: 2,
    step_shrinks: 2,
    step_grows: 4,
    solver_escalations: 1,
    saddle_probes: 2,
    saddle_escapes: 1,
    minima_certified: 1,
    thermal_kicks: 1,
    advisories: 1,
    estimated_points_saved: 24,
    restarts: 0,
    accepted_points: 36,
    rejected_candidates: 2,
    budget_caps_hit: 0,
    ring_buffer_slot_count: 3,
  },
  events: [
    {
      schema_version: "fullmag.hysteresis_supervisor_log.v1",
      seq: 1,
      timestamp_ms: 1700000000001,
      field_mT: 50.0,
      detector: "preflight",
      action: "advise",
      outcome: "advisory",
      metrics: {},
      message: "Ideal PBC symmetry detected — consider 3% Voronoi grains.",
      advisory_payload: {
        kind: "realism_comparison",
        recommended_tool: "voronoi_grains",
        grains_preset: {
          grain_size_m: 25e-9,
          seed: 1337,
          ms_std_rel: 0.03,
          ku1_std_rel: 0.05,
        },
        reasons: ["Periodic boundary conditions with uniform Ms and Ku1"],
      },
    },
    {
      schema_version: "fullmag.hysteresis_supervisor_log.v1",
      seq: 2,
      timestamp_ms: 1700000000002,
      branch_id: "descending",
      field_mT: -6.0,
      step_mT_before: 4.0,
      step_mT_after: 2.0,
      detector: "overshoot_jump",
      action: "rollback_and_shrink",
      outcome: "step_shrunk",
      metrics: {
        dm: 0.145,
        delta_e_ex_j: 2.1e-19,
        delta_e_demag_j: -1.4e-18,
        delta_e_ani_j: 0.0,
        delta_e_zeeman_j: -4.2e-19,
        delta_e_tot_j: -1.61e-18,
      },
      message: "Overshoot detected near Hc; rolled back and halved ΔH.",
    },
    {
      schema_version: "fullmag.hysteresis_supervisor_log.v1",
      seq: 3,
      timestamp_ms: 1700000000003,
      branch_id: "descending",
      field_mT: -10.0,
      detector: "saddle_lock_in",
      action: "perturbation_probe",
      outcome: "saddle_escaped",
      metrics: {
        e_base_j: -4.2e-18,
        e_probe_j: -6.9e-18,
        delta_e_tot_j: -2.7e-18,
      },
      message: "Escaped anti-aligned saddle via transverse low-k probe.",
    },
  ],
};

describe("Hysteresis authoring round-trip & audited UI-Run fixes", () => {
  it("hydrates and round-trips biasFieldMt, storageEstimateAcknowledged, and supervisor presets/custom config", () => {
    const rawStage = {
      kind: "hysteresis",
      stage_id: "hysteresis-1",
      field_min_mT: -80,
      field_max_mT: 80,
      field_step_mT: 4,
      torque_tolerance: 5.0,
      bias_field_mT: [0, 0.5, 0],
      settle_pipeline: {
        kind: "sequence",
        steps: [
          {
            kind: "minimize",
            method: "projected_gradient_bb",
            torque_tolerance: 5.0,
            max_steps: 5000,
            on_non_convergence: "continue_with_warning",
          },
        ],
      },
      storage: { magnetization: "every_step" },
      supervisor: {
        mode: "custom",
        adaptive_step: {
          enable_shrink: true,
          enable_grow: false,
          min_step_mT: 0.25,
          max_step_mT: 12.0,
          max_dm: 0.05,
          rollback_depth: 2,
        },
        solver_escalation: "auto",
        perturbation_probe: { policy: "auto", seed: 42 },
        thermal_kick: {
          policy: "auto",
          temperature_K: 180,
          duration_s: 40e-12,
          quench_to_zero_K: true,
        },
        grains_policy: "preflight_auto",
        nucleation_spot_policy: "advise",
        budget: { max_rollbacks_per_branch: 30 },
      },
    };

    const draft = createStudyStageDraft(rawStage, 0);
    expect(draft.biasFieldMt).toBe("0, 0.5, 0");
    expect(draft.storageEstimateAcknowledged).toBe(true);
    expect(draft.supervisorMode).toBe("custom");
    expect(draft.supervisorAdaptiveGrow).toBe(false);
    expect(draft.supervisorMinStepMt).toBe("0.25");
    expect(draft.supervisorMaxStepMt).toBe("12");
    expect(draft.supervisorThermalKickTempK).toBe("180");
    expect(draft.supervisorThermalKickDurationPs).toBe("40");
    expect(draft.supervisorGrainsPolicy).toBe("preflight_auto");

    const errors = validateStudyStageDraft(draft).filter((i) => i.severity === "error");
    expect(errors).toEqual([]);

    const serialized = studyStageDraftToSceneStage(draft);
    expect(serialized.bias_field_mT).toEqual([0, 0.5, 0]);
    const sup = serialized.supervisor as Record<string, unknown>;
    expect(sup.mode).toBe("custom");
    expect((sup.adaptive_step as Record<string, unknown>).min_step_mT).toBe(0.25);
    expect((sup.thermal_kick as Record<string, unknown>).duration_s).toBeCloseTo(40e-12);
    expect(sup.budget).toEqual({ max_rollbacks_per_branch: 30 });
  });

  it("hydrates sparse custom supervisor with omitted tools Off (1:1 fullmag-plan parity) and seeds preset defaults on preset->custom switch", () => {
    const sparseCustom = {
      kind: "hysteresis",
      stage_id: "hysteresis-1",
      field_min_mT: -50,
      field_max_mT: 50,
      field_step_mT: 5,
      supervisor: {
        mode: "custom",
        adaptive_step: { enable_shrink: true },
      },
    };
    const draft = createStudyStageDraft(sparseCustom, 0);
    expect(draft.supervisorMode).toBe("custom");
    expect(draft.supervisorAdaptiveShrink).toBe(true);
    expect(draft.supervisorAdaptiveGrow).toBe(false);
    expect(draft.supervisorSolverEscalation).toBe("off");
    expect(draft.supervisorPerturbationPolicy).toBe("off");
    expect(draft.supervisorThermalKickPolicy).toBe("off");
    expect(draft.supervisorGrainsPolicy).toBe("off");
    expect(draft.supervisorNucleationSpotPolicy).toBe("off");

    const serialized = studyStageDraftToSceneStage(draft);
    const sup = serialized.supervisor as Record<string, unknown>;
    expect(sup.mode).toBe("custom");
    expect((sup.adaptive_step as Record<string, unknown>).enable_shrink).toBe(true);
    expect((sup.adaptive_step as Record<string, unknown>).enable_grow).toBe(false);
    expect(sup.solver_escalation).toBe("off");
    expect((sup.perturbation_probe as Record<string, unknown>).policy).toBe("off");
    expect((sup.thermal_kick as Record<string, unknown>).policy).toBe("off");
    expect(sup.grains_policy).toBe("off");
    expect(sup.nucleation_spot_policy).toBe("off");

    // Interactive transition from `auto` -> `custom` seeds `auto` effective defaults.
    const autoDraft = createStudyStageDraft(
      {
        kind: "hysteresis",
        stage_id: "hysteresis-1",
        field_min_mT: -50,
        field_max_mT: 50,
        field_step_mT: 5,
        supervisor: {
          mode: "auto",
          adaptive_step: { min_step_mT: 2.0 },
        },
      },
      0,
    );
    const seededCustom = {
      ...autoDraft,
      ...seedCustomSupervisorDraftFromPriorMode(autoDraft, "auto"),
    };
    expect(seededCustom.supervisorMode).toBe("custom");
    expect(seededCustom.supervisorAdaptiveShrink).toBe(true);
    expect(seededCustom.supervisorAdaptiveGrow).toBe(true);
    expect(seededCustom.supervisorMinStepMt).toBe("2");
    expect(seededCustom.supervisorSolverEscalation).toBe("auto");
    expect(seededCustom.supervisorPerturbationPolicy).toBe("auto");
    expect(seededCustom.supervisorThermalKickPolicy).toBe("auto");
    expect(seededCustom.supervisorGrainsPolicy).toBe("advise");
    expect(seededCustom.supervisorNucleationSpotPolicy).toBe("advise");

    // Verify preset default helper matches conservative & pbc_realistic.
    expect(supervisorPresetEffectiveDefaults("conservative")).toMatchObject({
      supervisorAdaptiveShrink: true,
      supervisorAdaptiveGrow: false,
      supervisorPerturbationPolicy: "advise",
      supervisorThermalKickPolicy: "off",
    });
    expect(supervisorPresetEffectiveDefaults("pbc_realistic")).toMatchObject({
      supervisorGrainsPolicy: "preflight_auto",
      supervisorNucleationSpotPolicy: "advise",
    });
  });

  it("preserves user-authored preset override fields (adaptive_step, thermal_kick, nucleation_spot) on Apply", () => {
    const autoWithOverrides = {
      kind: "hysteresis",
      stage_id: "hysteresis-1",
      field_min_mT: -80,
      field_max_mT: 80,
      field_step_mT: 4,
      supervisor: {
        mode: "auto",
        adaptive_step: { min_step_mT: 2.0, max_step_mT: 20.0 },
        thermal_kick: { policy: "advise", temperature_K: 200 },
        nucleation_spot_policy: "preflight_auto",
        nucleation_spot: {
          position_frac: [0.25, 0.25, 0.5],
          radius_m: 15e-9,
          parameter: "auto",
          scale: 0.85,
        },
        budget: { max_rollbacks_per_branch: 25 },
      },
    };
    const draft = createStudyStageDraft(autoWithOverrides, 0);
    // Simulate editing a non-supervisor field and clicking Apply.
    const edited = { ...draft, fieldStepMt: "5" };
    const serialized = studyStageDraftToSceneStage(edited);
    const sup = serialized.supervisor as Record<string, unknown>;
    expect(sup.mode).toBe("auto");
    expect(sup.adaptive_step).toEqual({ min_step_mT: 2.0, max_step_mT: 20.0 });
    expect(sup.thermal_kick).toEqual({ policy: "advise", temperature_K: 200 });
    expect(sup.nucleation_spot_policy).toBe("preflight_auto");
    expect(sup.nucleation_spot).toEqual({
      position_frac: [0.25, 0.25, 0.5],
      radius_m: 15e-9,
      parameter: "auto",
      scale: 0.85,
    });
    expect(sup.budget).toEqual({ max_rollbacks_per_branch: 25 });
  });

  it("resolves real active-study stageId instead of generic 'hysteresis' fallback", () => {
    const target = resolveHysteresisTargetFromSource(
      {
        kind: "active-study",
        id: "active-study:s1:current",
        sessionId: "s1",
        runId: "current",
        stageId: "hysteresis-1",
        status: "completed",
        label: "Hysteresis · hysteresis-1",
      },
      { stageId: "hysteresis" },
      null,
    );
    expect(target?.stageId).toBe("hysteresis-1");
  });

  it("omits supervisor when mode is off and validates custom bounds", () => {
    const base = createStudyStageDraft(
      { kind: "hysteresis", stage_id: "hysteresis-1", field_min_mT: -50, field_max_mT: 50, field_step_mT: 5 },
      0,
    );
    expect(studyStageDraftToSceneStage(base).supervisor).toBeUndefined();

    const invalid = {
      ...base,
      supervisorMode: "custom" as const,
      supervisorMinStepMt: "10",
      supervisorMaxStepMt: "2",
      supervisorRollbackDepth: "6",
    };
    const errors = validateStudyStageDraft(invalid)
      .filter((i) => i.severity === "error")
      .map((i) => i.message);
    expect(errors.some((msg) => msg.includes("rollback depth"))).toBe(true);
    expect(errors.some((msg) => msg.includes("must not exceed"))).toBe(true);
  });

  it("clears resources.gpu when switching Execution -> Device from GPU to CPU (global & profile)", () => {
    const gpuScene = {
      study: {
        requested_backend: "fdm",
        requested_device: "gpu",
        requested_precision: "double",
        requested_mode: "strict",
        compute_resources: {
          schema_version: "compute_resources.v1",
          gpu: {
            selector: "required",
            device_uuids: ["GPU-1234"],
            devices_per_task: 1,
            selection_policy: "auto",
            allocation_mode: "session_reserved",
          },
        },
      },
    };
    const baseline = createStudyGlobalDraft(gpuScene);
    expect(baseline.gpuSelection).toBeDefined();

    const cpuDraft = { ...baseline, requestedDevice: "cpu", gpuSelection: undefined };
    const patch = buildStudyGlobalMergePatch(cpuDraft, { baselineDraft: baseline });
    expect(patch.kind).toBe("merge_patch");
    if (patch.kind === "merge_patch") {
      const study = patch.merge_patch.study as Record<string, unknown>;
      expect(study.requested_device).toBe("cpu");
      expect(study.compute_resources).toEqual({
        schema_version: "compute_resources.v1",
        gpu: null,
      });
    }

    const profileScene = {
      study: {
        execution_profile: {
          schema_version: "execution_profile.v1",
          profile_id: "gpu-default",
          version: "1",
          description: "GPU default",
          defaults: {
            backend: "fdm",
            device: "gpu",
            precision: "double",
            mode: "strict",
            resources: { gpu: { devices_per_task: 1 } },
          },
        },
        execution_layers: [],
      },
    };
    const profileDraft = updateStudyExecutionProfileOverride(
      createStudyExecutionProfileDraft(profileScene),
      "device",
      "cpu",
    );
    const assignment = buildStudyExecutionProfileAssignment(profileDraft);
    const studyLayer = assignment.execution_layers?.[0] as {
      request?: { device?: string; resources?: { gpu?: unknown } };
    };
    expect(studyLayer?.request?.device).toBe("cpu");
    expect(studyLayer?.request?.resources?.gpu).toBeNull();
  });
});

describe("HysteresisSupervisorInspector & Analyze M(H) supervisor markers", () => {
  it("renders decision timeline cards, sparkline, polls pending comparison variant until points arrive, then pins into A/B compare", async () => {
    const launchVariant = vi.fn().mockResolvedValue({
      schema_version: "fullmag.hysteresis_supervisor_comparison_variant.v1",
      variant_run_id: "hyst_variant_voronoi_grains_123",
      stage_id: "hysteresis-1",
      label: "Comparison (voronoi grains)",
      recommended_tool: "voronoi_grains",
      folder_path: "/tmp/comparison_variants/hyst_variant_voronoi_grains_123",
      status: "launched",
      baseline_mutated: false,
      message: "Comparison variant cloned and launched without mutating baseline.",
    });
    let pollResolveFirst: (() => void) | null = null;
    const pollVariantPoints = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            pollResolveFirst = () =>
              resolve({
                revision: 1,
                stage_id: "hysteresis-1",
                stage_index: 0,
                points: [],
              });
          }),
      )
      .mockResolvedValueOnce({
        revision: 2,
        stage_id: "hysteresis-1",
        stage_index: 0,
        points: [
          {
            point_id: 0,
            field_value_mT: 50,
            m_parallel: 0.99,
            mx: 0.99,
            my: 0,
            mz: 0,
          },
        ],
      });
    const ctxStore = new AnalysisContextStore();
    const onSelectFieldMt = vi.fn();
    const mockKernel = {
      api: {
        analysis: {
          hysteresis: {
            launchSupervisorComparisonVariant: launchVariant,
          },
        },
      },
      analysisContext: ctxStore,
    } as unknown as KernelApi;

    const container = document.createElement("div");
    document.body.appendChild(container);
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <HysteresisSupervisorInspector
            analysisContext={ctxStore}
            comparisonPollIntervalMs={5}
            kernel={mockKernel}
            pollComparisonVariantPoints={pollVariantPoints}
            stageId="hysteresis-1"
            supervisorLog={SAMPLE_SUPERVISOR_LOG}
            useLiveResource={false}
            onSelectFieldMt={onSelectFieldMt}
          />,
        );
      });

      expect(
        container.querySelector('[data-testid="hysteresis-supervisor-inspector"]'),
      ).toBeTruthy();
      expect(container.querySelector('[data-testid="supervisor-sparkline"]')).toBeTruthy();
      expect(container.querySelector('[data-testid="supervisor-advisory-cards"]')).toBeTruthy();
      expect(container.textContent).toMatch(/Ideal PBC symmetry detected/i);
      expect(container.textContent).toMatch(/Rollback \/ Refine/);
      expect(container.textContent).toMatch(/Saddle Escape/);

      const buttons = Array.from(container.querySelectorAll("button"));
      const fieldBtn = buttons.find((btn) => /H = -6\.00 mT/i.test(btn.textContent ?? ""));
      expect(fieldBtn).toBeDefined();
      await act(async () => {
        fieldBtn!.click();
      });
      expect(onSelectFieldMt).toHaveBeenCalledWith(-6.0);

      const variantBtn = buttons.find((btn) =>
        /Run Comparison Variant/i.test(btn.textContent ?? ""),
      );
      expect(variantBtn).toBeDefined();
      await act(async () => {
        variantBtn!.click();
        await Promise.resolve();
      });

      expect(launchVariant).toHaveBeenCalledWith(
        "hysteresis-1",
        expect.objectContaining({ recommended_tool: "voronoi_grains" }),
      );
      // While points have not arrived yet, must display running status and NOT pin compare-ab prematurely.
      expect(container.textContent).toMatch(/Running comparison variant…/i);
      expect(ctxStore.get().splitMode).not.toBe("compare-ab");
      expect(ctxStore.get().pinnedCompareSources).toHaveLength(0);

      // Complete poll #1 (empty) and let poll #2 deliver points.
      await act(async () => {
        pollResolveFirst?.();
        await new Promise((r) => setTimeout(r, 30));
      });

      expect(pollVariantPoints).toHaveBeenCalledTimes(2);
      expect(ctxStore.get().splitMode).toBe("compare-ab");
      expect(
        ctxStore
          .get()
          .pinnedCompareSources.some(
            (src) => src.id === "supervisor-variant:hyst_variant_voronoi_grains_123",
          ),
      ).toBe(true);
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    }
  });

  it("displays comparison variant failure without pinning compare-ab", async () => {
    const launchVariant = vi.fn().mockResolvedValue({
      schema_version: "fullmag.hysteresis_supervisor_comparison_variant.v1",
      variant_run_id: "hyst_variant_voronoi_grains_fail",
      stage_id: "hysteresis-1",
      label: "Comparison (voronoi grains)",
      recommended_tool: "voronoi_grains",
      folder_path: "/tmp/comparison_variants/hyst_variant_voronoi_grains_fail",
      status: "launched",
      baseline_mutated: false,
      message: "Launched",
    });
    const pollVariantPoints = vi
      .fn()
      .mockRejectedValue(new Error("comparison variant failed: synthetic solver error"));
    const ctxStore = new AnalysisContextStore();
    const mockKernel = {
      api: {
        analysis: {
          hysteresis: {
            launchSupervisorComparisonVariant: launchVariant,
          },
        },
      },
      analysisContext: ctxStore,
    } as unknown as KernelApi;

    const container = document.createElement("div");
    document.body.appendChild(container);
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <HysteresisSupervisorInspector
            analysisContext={ctxStore}
            comparisonPollIntervalMs={5}
            kernel={mockKernel}
            pollComparisonVariantPoints={pollVariantPoints}
            stageId="hysteresis-1"
            supervisorLog={SAMPLE_SUPERVISOR_LOG}
            useLiveResource={false}
          />,
        );
      });

      const variantBtn = Array.from(container.querySelectorAll("button")).find((btn) =>
        /Run Comparison Variant/i.test(btn.textContent ?? ""),
      );
      expect(variantBtn).toBeDefined();
      await act(async () => {
        variantBtn!.click();
        await Promise.resolve();
      });

      expect(container.textContent).toMatch(/synthetic solver error/i);
      expect(ctxStore.get().pinnedCompareSources).toHaveLength(0);
      expect(ctxStore.get().splitMode).not.toBe("compare-ab");
    } finally {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    }
  });

  it("toggles clickable supervisor event markers on the Analyze M(H) loop option", () => {
    const stageData: HysteresisStageData = {
      runId: "run-1",
      stageId: "hysteresis-1",
      revision: 4,
      points: [
        { point_id: 0, field_value_mT: 50, m_parallel: 0.99, mx: 0.99, my: 0, mz: 0 } as never,
        { point_id: 1, field_value_mT: -6, m_parallel: 0.1, mx: 0.1, my: 0.2, mz: 0 } as never,
        { point_id: 2, field_value_mT: -10, m_parallel: -0.98, mx: -0.98, my: 0, mz: 0 } as never,
      ],
      branches: [],
      minorLoops: [],
      metrics: null,
      supervisorLog: SAMPLE_SUPERVISOR_LOG,
      warnings: [],
    };

    const withMarkers = buildHysteresisLoopChartOption({
      stageData,
      settings: DEFAULT_HYSTERESIS_VIEW_SETTINGS,
      palette: TEST_PALETTE,
    });
    const seriesWith = Array.isArray(withMarkers.series) ? withMarkers.series : [];
    const supSeries = seriesWith.find((s) => (s as { id?: string }).id === "supervisor:events");
    expect(supSeries).toBeDefined();
    expect(((supSeries as { data?: unknown[] }).data ?? []).length).toBe(2);

    const withoutMarkers = buildHysteresisLoopChartOption({
      stageData,
      settings: {
        ...DEFAULT_HYSTERESIS_VIEW_SETTINGS,
        markerVisibility: {
          ...DEFAULT_HYSTERESIS_VIEW_SETTINGS.markerVisibility,
          supervisor: false,
        },
      },
      palette: TEST_PALETTE,
    });
    const seriesWithout = Array.isArray(withoutMarkers.series) ? withoutMarkers.series : [];
    expect(
      seriesWithout.find((s) => (s as { id?: string }).id === "supervisor:events"),
    ).toBeUndefined();
  });
});
