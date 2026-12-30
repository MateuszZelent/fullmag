import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { MeshBuildConfirmDialogContent } from "./MeshBuildConfirmDialog";

describe("MeshBuildConfirmDialog", () => {
  it("makes exact layered prism strict no-fallback and convergence requirements explicit", () => {
    const html = renderToStaticMarkup(
      <MeshBuildConfirmDialogContent
        commandId={null}
        commandStatus="draft"
        currentSummary={[]}
        diffRows={[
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
        ]}
        targetLabel="Shared-domain mesh"
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
        onOpenMeshJobs={() => undefined}
      />,
    );

    expect(html).toContain("Parameter Changes");
    expect(html).toContain("Strict no-fallback");
    expect(html).toContain("layer-convergence evidence");
  });

  it("renders Hero 4-card overview, 4-column diff, inline rebuild impact notice, and collapsed Technical details", () => {
    const html = renderToStaticMarkup(
      <MeshBuildConfirmDialogContent
        commandId="mesh.build-shared-domain"
        commandStatus="draft"
        currentElementCount={10399}
        currentSummary={[]}
        diffRows={[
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
        ]}
        heroCards={[
          {
            icon: "scope",
            id: "scope",
            label: "Scope",
            subline: "Airbox: Auto (120 nm pad)",
            tone: "accent",
            value: "1 object · mini_buckyball_csg",
          },
          {
            icon: "sizing",
            id: "sizing",
            label: "Effective Sizing",
            subline: "Airbox max: 60 nm",
            value: "6 nm → 22 nm",
          },
          {
            icon: "topology",
            id: "topology",
            label: "Topology & Optimizer",
            subline: "Optimizer: Netgen",
            value: "P1 Tet4 · Free tet",
          },
          {
            icon: "current",
            id: "current",
            label: "Current Mesh",
            subline: "SICN p05 0.439 · Gamma 0.143",
            value: "10,399 elems · 2,085 nodes",
          },
        ]}
        isRebuild
        targetLabel="Shared-domain mesh"
        technicalDetails={[
          { label: "Command", value: "mesh.build-shared-domain" },
          { label: "Mesh revision", value: "Rev 42" },
        ]}
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
        onOpenMeshJobs={() => undefined}
      />,
    );

    expect(html).toContain("Scope");
    expect(html).toContain("Effective Sizing");
    expect(html).toContain("6 nm → 22 nm");
    expect(html).toContain("Topology &amp; Optimizer");
    expect(html).toContain("Current Mesh");
    expect(html).toContain("10,399 elems · 2,085 nodes");
    expect(html).toContain("Rebuilding replaces the current 10,399-element mesh");
    expect(html).toContain("Rebuild Mesh");
    expect(html).toContain("Open Mesh Jobs");
    expect(html).toContain("<details");
    expect(html).toContain("Technical details");
    expect(html).not.toContain("Current Mesh Summary");
    expect(html).not.toContain("New Mesh Request");
    expect(html).not.toContain("Last realized");
    expect(html.toLowerCase()).not.toContain("unknown");
  });

  it("renders a live build progress strip while submitting", () => {
    const html = renderToStaticMarkup(
      <MeshBuildConfirmDialogContent
        commandId="mesh.build-shared-domain"
        commandStatus="submitted"
        currentSummary={[]}
        diffRows={[]}
        liveProgress={{
          activePhaseLabel: "Gmsh Meshing",
          completedCount: 5,
          detail: "Generating 3D volume tetrahedra",
          percent: 60,
          totalCount: 10,
        }}
        mode="submitting"
        targetLabel="Shared-domain mesh"
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
        onOpenMeshJobs={() => undefined}
      />,
    );

    expect(html).toContain("Gmsh Meshing");
    expect(html).toContain("Step 6 of 10");
    expect(html).toContain("Generating 3D volume tetrahedra");
    expect(html).toContain("Building…");
    expect(html).not.toContain("Parameter Changes");
  });

  it("renders a post-build Before/After/Delta summary without unknown rows", () => {
    const html = renderToStaticMarkup(
      <MeshBuildConfirmDialogContent
        commandId="cmd-1"
        commandStatus="rendered"
        currentSummary={[]}
        diffRows={[]}
        mode="post-build"
        postBuildRows={[
          {
            currentValue: "42",
            group: "topology",
            id: "element_count",
            label: "Elements",
            nextValue: "367",
          },
          {
            currentValue: "—",
            group: "publish",
            id: "mesh_revision",
            label: "Published mesh revision",
            nextValue: "12",
          },
        ]}
        rendered
        targetLabel="Shared-domain mesh"
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
        onOpenMeshJobs={() => undefined}
      />,
    );

    expect(html).toContain("Build Result Summary");
    expect(html).toContain(">Before</th>");
    expect(html).toContain(">After</th>");
    expect(html).toContain(">Delta</th>");
    expect(html).toContain("Elements");
    expect(html).toContain("367");
    expect(html).toContain("+325");
    expect(html).toContain("Close");
    expect(html).not.toContain("Accept &amp; Build");
    expect(html.toLowerCase()).not.toContain("unknown");
  });
});
