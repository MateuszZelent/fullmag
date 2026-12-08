import { describe, expect, it } from "vitest";

import type { FrequencyDomainJsonArtifactResource } from "@/kernel/api/apiTypes";

import {
  deriveModalPublicationUiState,
  deriveModalWindowCompleteness,
  extractArtifactJsonRecord,
  fetchModalWindowCompletenessForSource,
  frequencyDomainPublishedState,
  isModalCatalogRun,
} from "./FrequencyDomainPublishedState";
import type { AnalysisRunCatalogItem } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

function artifact(
  overrides: Partial<FrequencyDomainJsonArtifactResource> = {},
): FrequencyDomainJsonArtifactResource {
  return {
    artifact_path: "fmr/peaks.v1.json",
    payload: null,
    resource_key: "analysis/frequency-domain/fmr/peaks",
    schema_version: "fmr/peaks.v1",
    status: "ready",
    ...overrides,
  };
}

describe("frequencyDomainPublishedState", () => {
  it("separates resource, artifact, qualification, and binding state", () => {
    expect(
      frequencyDomainPublishedState({
        data: artifact({ status: "partial" }),
        publishedRevision: "peaks:2",
        resourceStatus: "stale",
        selectedResourceKey: "analysis/frequency-domain/fmr/peaks",
        selectedRevision: "peaks:2",
        runId: "run-7",
        stageId: "stage-3",
      }),
    ).toEqual({
      artifact: "partial",
      binding: "compatible",
      fields: "unknown",
      qualification: "unknown",
      resource: "stale",
      retainedLastValid: false,
      solve: "unknown",
      spectrum: "unknown",
      window: "unknown",
      source: {
        artifactPath: "fmr/peaks.v1.json",
        backend: null,
        contentDigest: null,
        device: null,
        precision: null,
        provenance: null,
        resourceKey: "analysis/frequency-domain/fmr/peaks",
        runId: "run-7",
        schemaVersion: "fmr/peaks.v1",
        stageId: "stage-3",
        meshGenerationId: null,
      },
    });
  });

  it("keeps last-valid data visible when refresh ends in an error", () => {
    expect(
      frequencyDomainPublishedState({
        data: artifact(),
        publishedRevision: "peaks:2",
        resourceStatus: "error",
        runId: "run-7",
        stageId: "stage-3",
      }).retainedLastValid,
    ).toBe(true);
  });

  it("marks a resource or revision mismatch incompatible", () => {
    expect(
      frequencyDomainPublishedState({
        data: artifact(),
        publishedRevision: "peaks:2",
        resourceStatus: "ready",
        selectedResourceKey: "analysis/frequency-domain/fmr/peaks",
        selectedRevision: "peaks:1",
      }).binding,
    ).toBe("incompatible");
  });

  it.each([
    {
      label: "missing loaded data",
      input: {
        data: null,
        publishedRevision: null,
        resourceStatus: "ready" as const,
        selectedResourceKey: "analysis/frequency-domain/fmr/peaks",
      },
      expected: "unbound",
    },
    {
      label: "missing published revision",
      input: {
        data: artifact(),
        publishedRevision: null,
        resourceStatus: "ready" as const,
        selectedRevision: "peaks:2",
      },
      expected: "incompatible",
    },
    {
      label: "missing published revision for a selected resource",
      input: {
        data: artifact(),
        publishedRevision: null,
        resourceStatus: "ready" as const,
        selectedResourceKey: "analysis/frequency-domain/fmr/peaks",
      },
      expected: "incompatible",
    },
    {
      label: "wrong resource key",
      input: {
        data: artifact(),
        publishedRevision: "peaks:2",
        resourceStatus: "ready" as const,
        selectedResourceKey: "analysis/frequency-domain/fmr/other",
      },
      expected: "incompatible",
    },
  ])("fails closed for $label", ({ expected, input }) => {
    expect(frequencyDomainPublishedState(input).binding).toBe(expected);
  });

  it("does not classify an unknown top-level artifact status as complete", () => {
    expect(
      frequencyDomainPublishedState({
        data: artifact({ status: "mystery" }),
        publishedRevision: "peaks:2",
        resourceStatus: "ready",
      }).artifact,
    ).toBe("unknown");
  });

  it.each(["partial", "corrupt", "missing", "interrupted", "mystery"])(
    "does not retain an unverified %s artifact during refresh errors",
    (status) => {
      expect(
        frequencyDomainPublishedState({
          data: artifact({ status }),
          publishedRevision: "peaks:2",
          resourceStatus: "error",
        }).retainedLastValid,
      ).toBe(false);
    },
  );

  it("preserves all typed source identity fields and leaves unavailable execution provenance unknown", () => {
    expect(
      frequencyDomainPublishedState({
        data: artifact({ content_digest: "sha256:abc" }),
        publishedRevision: "peaks:2",
        resourceStatus: "ready",
        runId: "run-7",
        stageId: "stage-3",
      }).source,
    ).toEqual({
      artifactPath: "fmr/peaks.v1.json",
      backend: null,
      contentDigest: "sha256:abc",
      device: null,
      precision: null,
      provenance: null,
      resourceKey: "analysis/frequency-domain/fmr/peaks",
      runId: "run-7",
      schemaVersion: "fmr/peaks.v1",
      stageId: "stage-3",
      meshGenerationId: null,
    });
  });

  it("keeps solve, field availability, completeness, qualification, and candidate identity separate", () => {
    const state = frequencyDomainPublishedState({
      data: artifact({
        artifact_path: "eigen/spectrum.v2.json",
        content_digest: "sha256:spectrum",
        mesh_generation_id: "mesh-generation-runtime",
        run_id: "run-api",
        stage_id: "stage-api",
        payload: {
          schema_version: "eigen_spectrum.v2",
          samples: [],
          engine_id: "native-fem-k0-cpu",
          solve_succeeded: true,
          fields_available: true,
          spectrum_completeness: "selected_only",
          window_complete: false,
          validation_state: "unvalidated",
          candidate_identity: {
            schema_version: "frequency_domain_candidate_identity.v1",
            mesh_generation_id: "mesh-generation-artifact",
            device: "cpu",
            source_identity: {
              source_snapshot_sha256: "sha256:source",
            },
          },
        },
      }),
      publishedRevision: "sha256:spectrum",
      resourceStatus: "ready",
      runId: "stale-run",
      stageId: "stale-stage",
    });

    expect(state).toMatchObject({
      artifact: "partial",
      fields: "available",
      qualification: "unqualified",
      solve: "succeeded",
      spectrum: "selected_only",
      window: "incomplete",
      source: {
        backend: "native-fem-k0-cpu",
        device: "cpu",
        meshGenerationId: "mesh-generation-runtime",
        provenance: "sha256:source",
        runId: "run-api",
        stageId: "stage-api",
      },
    });
  });

  it("derives all 5 modal publication UI states cleanly", () => {
    const baseRun: AnalysisRunCatalogItem = {
      run_id: "run-cofeb",
      label: "CoFeB 160",
      lifecycle: "succeeded",
      is_active_session_run: false,
      can_delete: true,
      capabilities: {
        has_fourier_spectrum: true,
        has_eigenmodes: true,
        has_response: false,
        has_hysteresis: false,
        has_tables: false,
      },
      tasks: [],
    };

    expect(
      deriveModalPublicationUiState({ ...baseRun, lifecycle: "running" }, 0),
    ).toBe("solving");
    expect(
      deriveModalPublicationUiState({ ...baseRun, lifecycle: "preparing" }, 0),
    ).toBe("solving");
    expect(
      deriveModalPublicationUiState({ ...baseRun, lifecycle: "stopping" }, 0),
    ).toBe("solving");
    expect(
      deriveModalPublicationUiState(
        {
          ...baseRun,
          lifecycle: "succeeded",
          capabilities: {
            ...baseRun.capabilities,
            has_eigenmodes: false,
            has_fourier_spectrum: false,
          },
        },
        0,
        { spectrumConfirmed: false },
      ),
    ).toBe("solving");
    expect(
      deriveModalPublicationUiState(
        {
          ...baseRun,
          lifecycle: "failed",
          recovery_status: null,
          failure_reason: "GPU memory exhaustion",
        },
        0,
      ),
    ).toBe("publication_failed");
    expect(
      deriveModalPublicationUiState(
        {
          ...baseRun,
          lifecycle: "failed",
          recovery_status: "recovered",
          recovered_generation_id: "gen-rec-160",
          failure_reason: "Post-solver timeout",
        },
        160,
      ),
    ).toBe("recovered");
    expect(deriveModalPublicationUiState(baseRun, 0)).toBe("published_empty");
    expect(deriveModalPublicationUiState(baseRun, 160)).toBe("published");
    expect(deriveModalPublicationUiState(null, 0)).toBe("published_empty");
    expect(deriveModalPublicationUiState(null, 4)).toBe("published");
  });

  it("derives incomplete window counts from solver.v1 + spectrum.v2 with graceful fallback", () => {
    expect(
      deriveModalWindowCompleteness({
        solverDiagnosticsPayload: {
          window_complete: false,
          frequency_window_complete: false,
          truncated_by_requested_count: true,
          certified_mode_count: 230,
          accepted_mode_count: 160,
          requested_mode_count: 160,
          spectrum_completeness: "incomplete_window",
          mode_count: 160,
        },
        spectrumPayload: {
          window_complete: false,
          spectrum_completeness: "incomplete_window",
          mode_count: 160,
          samples: [{ sample_index: 0, k_point: [0, 0, 0] }],
        },
      }),
    ).toEqual({
      isIncomplete: true,
      acceptedModeCount: 160,
      certifiedModeCount: 230,
      requestedModeCount: 160,
      truncatedByRequestedCount: true,
      spectrumCompleteness: "incomplete_window",
      spectrumSampleCount: 1,
      warningLabel: "Incomplete window: 160 / 230 certified modes",
    });

    expect(
      deriveModalWindowCompleteness({
        solverDiagnosticsPayload: null,
        spectrumPayload: {
          window_complete: false,
          spectrum_completeness: "incomplete_window",
          mode_count: 160,
        },
      }).warningLabel,
    ).toBe("Incomplete window: 160 modes");

    expect(
      deriveModalWindowCompleteness({
        solverDiagnosticsPayload: {
          window_complete: true,
          certified_mode_count: 42,
          accepted_mode_count: 42,
          truncated_by_requested_count: false,
        },
      }).warningLabel,
    ).toBeNull();

    // Multi-k dispersion: top-level flags absent, per-sample flags inside sample_solver_diagnostics[].diagnostics.
    const multiKIncomplete = deriveModalWindowCompleteness({
      solverDiagnosticsPayload: {
        sample_solver_diagnostics: [
          {
            sample_index: 0,
            label: "k0",
            k_vector: [0, 0, 0],
            diagnostics: {
              window_complete: true,
              truncated_by_requested_count: false,
              accepted_mode_count: 8,
              certified_mode_count: 8,
            },
          },
          {
            sample_index: 1,
            label: "k1",
            k_vector: [1e7, 0, 0],
            diagnostics: {
              window_complete: false,
              truncated_by_requested_count: true,
              accepted_mode_count: 8,
              certified_mode_count: 14,
            },
          },
          {
            sample_index: 2,
            label: "k2",
            k_vector: [2e7, 0, 0],
            diagnostics: {
              window_complete: false,
              truncated_by_requested_count: false,
              accepted_mode_count: 6,
              certified_mode_count: 10,
            },
          },
        ],
      },
    });
    expect(multiKIncomplete).toMatchObject({
      isIncomplete: true,
      truncatedByRequestedCount: true,
      acceptedModeCount: null,
      certifiedModeCount: null,
      incompleteSampleCount: 2,
      totalDiagnosticSampleCount: 3,
      warningLabel: "Incomplete window: 2 / 3 k-samples incomplete",
    });

    const multiKComplete = deriveModalWindowCompleteness({
      solverDiagnosticsPayload: {
        sample_solver_diagnostics: [
          {
            sample_index: 0,
            diagnostics: { window_complete: true, truncated_by_requested_count: false },
          },
          {
            sample_index: 1,
            diagnostics: { window_complete: true, truncated_by_requested_count: false },
          },
        ],
      },
    });
    expect(multiKComplete.isIncomplete).toBe(false);
    expect(multiKComplete.warningLabel).toBeNull();
  });

  it("rejects missing json wrappers and returns null completeness on 404/missing sources without falsely marking non-modal runs", async () => {
    expect(
      extractArtifactJsonRecord({ status: "missing", payload: null }),
    ).toBeNull();
    expect(
      extractArtifactJsonRecord({ status: "ready", payload: null }),
    ).toBeNull();

    const missingResult = await fetchModalWindowCompletenessForSource({
      api: {
        analysis: {
          eigen: {
            eigenSolverDiagnosticsV1: async () => artifact({ status: "missing", payload: null }),
            eigenSpectrumV2: async () => artifact({ status: "missing", payload: null }),
          },
        },
      },
      runId: "current",
      isActiveSessionStudy: true,
    });
    expect(missingResult.solverDiagnosticsPayload).toBeNull();
    expect(missingResult.spectrumPayload).toBeNull();
    expect(missingResult.completeness).toBeNull();

    expect(
      isModalCatalogRun({
        run_id: "hyst-only",
        label: "Hysteresis Run",
        lifecycle: "succeeded",
        is_active_session_run: false,
        can_delete: true,
        capabilities: {
          has_fourier_spectrum: false,
          has_eigenmodes: false,
          has_response: false,
          has_hysteresis: true,
          has_tables: true,
        },
        mode_count: 0,
        tasks: [],
      }),
    ).toBe(false);

    // Non-modal relaxation/dynamics run that failed before writing any tables or fields
    // MUST NOT be misclassified as a failed modal run just because all capability flags are false.
    const emptyCaps = {
      has_fourier_spectrum: false,
      has_eigenmodes: false,
      has_response: false,
      has_hysteresis: false,
      has_tables: false,
    };
    expect(
      isModalCatalogRun({
        run_id: "relax-failed-early",
        label: "Relaxation Run",
        lifecycle: "failed",
        is_active_session_run: true,
        can_delete: true,
        capabilities: emptyCaps,
        stage_kinds: ["relax"],
        tasks: [],
      }),
    ).toBe(false);
    expect(
      isModalCatalogRun({
        run_id: "unknown-early-failed",
        label: "Dynamics Run",
        lifecycle: "failed",
        is_active_session_run: true,
        can_delete: true,
        capabilities: emptyCaps,
        tasks: [],
      }),
    ).toBe(false);
    expect(
      isModalCatalogRun({
        run_id: "eigen-failed-early",
        label: "Eigenmodes Run",
        lifecycle: "failed",
        is_active_session_run: true,
        can_delete: true,
        capabilities: emptyCaps,
        stage_kinds: ["eigenmodes"],
        tasks: [],
      }),
    ).toBe(true);
  });
});
