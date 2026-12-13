import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { MeshPolicyDiffRow } from "@/shared/domain/mesh/meshPolicyDiff";

import { MeshBuildParameterDiff } from "./MeshBuildParameterDiff";

describe("MeshBuildParameterDiff", () => {
  it("shows element layers, node planes, and canonical layered topology labels", () => {
    const rows: MeshPolicyDiffRow[] = [
      {
        currentValue: "unset",
        draftValue: "1",
        impact: "topology",
        label: "through_thickness_elements",
        path: "through_thickness_elements",
        realizedValue: "unset",
        scope: "object",
        state: "changed",
      },
      {
        currentValue: "tetrahedral",
        draftValue: "prismatic",
        impact: "topology",
        label: "topology",
        path: "topology",
        realizedValue: "tetrahedral",
        scope: "object",
        state: "changed",
      },
    ];

    const html = renderToStaticMarkup(<MeshBuildParameterDiff rows={rows} />);

    expect(html).toContain("Element layers / node planes");
    expect(html).toContain("1 layer / 2 node planes");
    expect(html).toContain("Requested topology");
    expect(html).toContain("Tetrahedral");
    expect(html).toContain("Prismatic");
  });

  it("renders a 4-column diff table (Parameter, Change, Scope, Impact) without dead Last realized column", () => {
    const rows: MeshPolicyDiffRow[] = [
      {
        currentValue: "2e-8",
        draftValue: "1e-8",
        impact: "resolution",
        label: "airbox_hmax",
        path: "airbox_hmax",
        realizedValue: "2e-8",
        scope: "airbox",
        state: "changed",
      },
      {
        currentValue: "unset",
        draftValue: "micromagnetics_relaxation",
        impact: "optimizer",
        label: "calibrate_for",
        path: "calibrate_for",
        realizedValue: "unset",
        scope: "object",
        scopeLabel: "mini_buckyball_csg",
        state: "added",
      },
    ];

    const html = renderToStaticMarkup(<MeshBuildParameterDiff rows={rows} />);

    expect(html).toContain(">Parameter</th>");
    expect(html).toContain(">Change</th>");
    expect(html).toContain(">Scope</th>");
    expect(html).toContain(">Impact</th>");
    expect(html).not.toContain("Last realized");
    expect(html).toContain("Airbox max element size (Hmax)");
    expect(html).toContain("20 nm");
    expect(html).toContain("10 nm");
    expect(html).toContain("Resolution");
    expect(html).toContain("Micromagnetics relaxation");
    expect(html).toContain("mini_buckyball_csg");
    expect(html).toContain("Optimizer");
    expect(html.toLowerCase()).not.toContain("unknown");
  });

  it("labels nested shared-domain keys cleanly and renders compact empty state", () => {
    const row: MeshPolicyDiffRow = {
      currentValue: "unset",
      draftValue: "5e-9",
      impact: "resolution",
      label: "shared_domain.hmax",
      path: "shared_domain.hmax",
      realizedValue: "unset",
      scope: "shared-domain",
      state: "added",
    };
    const html = renderToStaticMarkup(<MeshBuildParameterDiff rows={[row]} />);
    expect(html).toContain("Shared domain");
    expect(html).toContain("Max element size (h_max)");
    expect(html).toContain("5 nm");
    expect(html).not.toContain(">shared_domain.hmax<");

    const emptyHtml = renderToStaticMarkup(<MeshBuildParameterDiff rows={[]} />);
    expect(emptyHtml).toContain(
      "No policy changes — rebuilding with the current configuration.",
    );

    // Gmsh 4.x / Fullmag HXT 3D algorithm is code 10
    const hxtHtml = renderToStaticMarkup(
      <MeshBuildParameterDiff
        rows={[
          {
            currentValue: "1",
            draftValue: "10",
            impact: "optimizer",
            label: "algorithm_3d",
            path: "algorithm_3d",
            realizedValue: "1",
            scope: "object",
            state: "changed",
          },
        ]}
      />,
    );
    expect(hxtHtml).toContain("Delaunay (1)");
    expect(hxtHtml).toContain("HXT (10)");
  });
});
