import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { MeshQualityInspectorSpecPanel } from "./MeshQualitySpec";

const mocks = vi.hoisted(() => ({
  capturedSpec: null as {
    identity: { statePill: (d: unknown) => { label: string; tone: string } };
    sections: Array<{
      id: string;
      rows: Array<{ type: string; render?: (ctx: { draft: unknown }) => unknown }>;
    }>;
  } | null,
  manifestData: {
    generation_id: "gen-1",
    mesh_id: "study_domain",
    topology_counts: {
      element_count: 1000,
      tet4_count: 1000,
      prism6_count: 0,
      pyramid5_count: 0,
      hex8_count: 0,
    },
  } as Record<string, unknown>,
  qualityGatesData: {
    revision: 5,
    gates: {
      checks: [
        { id: "min_sicn", status: "pass", value: "0.42" },
        { id: "min_gamma", status: "pass", value: "0.18" },
      ],
    },
    statistics: null,
  } as Record<string, unknown>,
  qualityGatesRefetch: vi.fn(),
  sharedQualityData: null as Record<string, unknown> | null,
  semanticsData: {
    mesh_build_diagnostics: {
      mesh_statistics: {
        global: {
          element_count: 1000,
          sicn: { min: 0.42, mean: 0.78, max: 1.0, p05: 0.55, threshold: 0.1, histogram: [] },
          gamma: { min: 0.18, mean: 0.71, max: 0.99, p05: 0.41, threshold: 0.08, histogram: [] },
        },
      },
    },
  } as Record<string, unknown>,
}));

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    commands: { execute: vi.fn() },
    layout: { setActiveTab: vi.fn() },
    selection: { get: () => null, set: vi.fn(), clear: vi.fn() },
  }),
}));

vi.mock("@/kernel/resources/useSessionStatus", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/kernel/resources/useSessionStatus")>();
  return {
    ...actual,
    useSessionResourceIdentity: () => ({ sessionId: "s1", sessionEpoch: "e1", requestScopeEpoch: "r1" }),
    useSessionStatusSelector: (sel: (s: { data: { domain: { discretization: string; generation_id: string }; resources: { mesh_revision: number } } }) => unknown) =>
      sel({ data: { domain: { discretization: "fem", generation_id: "gen-1" }, resources: { mesh_revision: 5 } } }),
  };
});

vi.mock("@/kernel/resources/geometryLifecycleResources", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/kernel/resources/geometryLifecycleResources")>();
  return {
    ...actual,
    useMeshSharedDomainQualityGatesResource: () => ({
      data: mocks.qualityGatesData,
      refetch: mocks.qualityGatesRefetch,
      status: "ready",
      error: null,
    }),
    useMeshSemanticsResource: () => ({ data: mocks.semanticsData, status: "ready", error: null }),
    useMeshSharedDomainReportResource: () => ({ data: null, status: "idle", error: null }),
    useMeshSharedDomainQualityResource: () => ({
      data: mocks.sharedQualityData,
      status: mocks.sharedQualityData ? "ready" : "idle",
      error: null,
    }),
    useMeshSharedDomainManifestResource: () => ({
      data: mocks.manifestData,
      status: "ready",
      error: null,
    }),
    useMeshSummaryResource: () => ({ data: { revision: 5 }, status: "ready", error: null }),
  };
});

vi.mock("@/shared/charts/ScientificEChart", () => ({
  ScientificEChart: () => <div data-slot="mock-echart" />,
}));

vi.mock("@/modules/inspector/shared", () => ({
  SpecInspectorHost: ({
    spec,
    baseline,
  }: {
    spec: NonNullable<typeof mocks.capturedSpec>;
    baseline: unknown;
  }) => {
    mocks.capturedSpec = spec;
    const gatesSection = spec.sections.find((s) => s.id === "quality-gates");
    const distSection = spec.sections.find((s) => s.id === "quality-distribution");
    const gatesRender = gatesSection?.rows.find((r) => r.type === "custom")?.render;
    const distRender = distSection?.rows.find((r) => r.type === "custom")?.render;
    return (
      <div>
        <div data-slot="gates">{gatesRender?.({ draft: baseline }) as never}</div>
        <div data-slot="dist-skewness">
          {distRender?.({ draft: { metric: "skewness" } }) as never}
        </div>
      </div>
    );
  },
}));

describe("MeshQualityInspectorSpecPanel", () => {
  it("shows Passed (not Pending) on pure Tet4 meshes with passing global checks and shows explicit empty state for missing metric filter", () => {
    const html = renderToStaticMarkup(
      <MeshQualityInspectorSpecPanel
        selection={{
          kind: "mesh.quality",
          label: "Quality Gates",
          nodeId: "model:mesh:quality",
          objectId: null,
          ref: null,
        }}
      />,
    );

    expect(mocks.capturedSpec?.identity.statePill({ metric: "all" })).toEqual({
      label: "Passed",
      tone: "ok",
    });
    expect(html).toContain("Not applicable");
    // Skewness filter must NOT silently fall back to rendering SICN/Gamma when skewness is absent
    const skewnessSection = html.slice(html.indexOf('data-slot="dist-skewness"'));
    expect(skewnessSection).toContain("skewness");
    expect(skewnessSection).not.toContain("SICN");
    expect(skewnessSection).not.toContain("Gamma");
  });

  it("renders Global gates and realized cell-family breakdown on swept_hex mixed meshes instead of pure-tet text (H7)", () => {
    const prevManifest = mocks.manifestData;
    const prevGates = mocks.qualityGatesData;
    try {
      mocks.manifestData = {
        generation_id: "gen-hex-1",
        mesh_id: "study_domain",
        element_counts_by_type: {
          hex8: 108,
          pyramid5: 168,
          tet4: 1773,
        },
        topology_counts: {
          element_count: 2049,
          hex8_count: 108,
          pyramid5_count: 168,
          tet4_count: 1773,
        },
      };

      const html = renderToStaticMarkup(
        <MeshQualityInspectorSpecPanel
          selection={{
            kind: "mesh.quality",
            label: "Quality Gates",
            nodeId: "model:mesh:quality",
            objectId: null,
            ref: null,
          }}
        />,
      );

      // Global checks alone do not qualify the mixed cell families.
      expect(mocks.capturedSpec?.identity.statePill({ metric: "all" })).toEqual({
        label: "Pending",
        tone: "neutral",
      });
      mocks.qualityGatesData = {
        ...prevGates,
        mixed_certificate: {
          status: "valid", certificate_status: "accepted", mesh_revision: 5,
          topology_fingerprint: "sha256:mixed", certificate_fingerprint: "sha256:mixed",
          certificate_schema_version: "mixed_layer_topology_certificate.v1",
          family_gates: [{
            family: "hex8", metric: "mixed_topology_scaled_jacobian.v1",
            minimum_jacobian_m3: 2.5e-22, p05: 0.34, threshold: 0.1,
            passed: true, positive_jacobian: true,
          }],
        },
      };
      renderToStaticMarkup(
        <MeshQualityInspectorSpecPanel selection={{
          kind: "mesh.quality", label: "Quality Gates", nodeId: "model:mesh:quality",
          objectId: null, ref: null,
        }} />,
      );
      expect(mocks.capturedSpec?.identity.statePill({ metric: "all" })).toEqual({
        label: "Qualified",
        tone: "ok",
      });
      expect(html).toContain("Global gates");
      expect(html).toContain("108 hex8");
      expect(html).toContain("168 pyramid5");
      expect(html).toContain("1,773 tet4");
      expect(html).not.toContain("pure tetrahedral mesh");
    } finally {
      mocks.manifestData = prevManifest;
      mocks.qualityGatesData = prevGates;
    }
  });

  it("maps unknown/pending checks to Pending (never Passed) and prefers revision-matched quality metrics (MO-6)", () => {
    const prevGates = mocks.qualityGatesData;
    const prevSemantics = mocks.semanticsData;
    const prevSharedQuality = mocks.sharedQualityData;
    try {
      // Case 1: No mesh built yet -> checks have status "unknown", zero metrics -> Pending
      mocks.qualityGatesData = {
        revision: 5,
        gates: {
          checks: [{ id: "min_sicn", status: "unknown", value: null }],
        },
        statistics: null,
      };
      mocks.semanticsData = {};
      mocks.sharedQualityData = null;

      const emptyHtml = renderToStaticMarkup(
        <MeshQualityInspectorSpecPanel
          selection={{
            kind: "mesh.quality",
            label: "Quality Gates",
            nodeId: "model:mesh:quality",
            objectId: null,
            ref: null,
          }}
        />,
      );
      expect(mocks.capturedSpec?.identity.statePill({ metric: "all" })).toEqual({
        label: "Pending",
        tone: "neutral",
      });
      expect(emptyHtml).toContain("pending");
      expect(emptyHtml.toLowerCase()).not.toContain("unknown");

      // Case 2: Stale semantics (rev 3, 9999 elems) vs fresh sharedQuality (rev 5, 2049 elems)
      mocks.qualityGatesData = {
        revision: 5,
        gates: { checks: [{ id: "min_sicn", status: "pass", value: "0.61" }] },
        statistics: { element_count: 2049 },
      };
      mocks.semanticsData = {
        revision: 3,
        mesh_build_diagnostics: {
          mesh_statistics: {
            global: {
              element_count: 9999,
              sicn: { min: 0.11, mean: 0.5, max: 0.9, p05: 0.2, threshold: 0.1, histogram: [] },
            },
          },
        },
      };
      mocks.sharedQualityData = {
        revision: 5,
        quality: {
          global: {
            element_count: 2049,
            sicn: { min: 0.61, mean: 0.85, max: 1.0, p05: 0.72, threshold: 0.1, histogram: [] },
          },
        },
      };

      renderToStaticMarkup(
        <MeshQualityInspectorSpecPanel
          selection={{
            kind: "mesh.quality",
            label: "Quality Gates",
            nodeId: "model:mesh:quality",
            objectId: null,
            ref: null,
          }}
        />,
      );
      const spec = mocks.capturedSpec as unknown as {
        facts: () => Array<{ id: string; value: string | null }>;
      };
      const elemFact = spec.facts().find((f) => f.id === "elements");
      const minFact = spec.facts().find((f) => f.id === "min-q");
      expect(elemFact?.value).toBe("2,049");
      expect(minFact?.value).toBe("0.610");
    } finally {
      mocks.qualityGatesData = prevGates;
      mocks.semanticsData = prevSemantics;
      mocks.sharedQualityData = prevSharedQuality;
    }
  });

  it("triggers a bounded refetch when quality-gates data.revision lags behind currentMeshRevision (MO-6b)", async () => {
    const prevGates = mocks.qualityGatesData;
    const dom = installSimulationPreparationTestDom();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    mocks.qualityGatesRefetch.mockReset();

    try {
      mocks.qualityGatesData = {
        revision: 3, // lags behind currentMeshRevision (5)
        gates: { checks: [{ id: "min_sicn", status: "pass", value: "0.42" }] },
        statistics: { element_count: 16402 },
      };

      const element = (
        <MeshQualityInspectorSpecPanel
          selection={{
            kind: "mesh.quality",
            label: "Quality Gates",
            nodeId: "model:mesh:quality",
            objectId: null,
            ref: null,
          }}
        />
      );

      await act(async () => {
        root.render(element);
      });
      expect(mocks.qualityGatesRefetch).toHaveBeenCalledTimes(1);

      // Re-rendering with the same mismatched pair must not loop
      await act(async () => {
        root.render(element);
      });
      expect(mocks.qualityGatesRefetch).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
      mocks.qualityGatesData = prevGates;
    }
  });
});
