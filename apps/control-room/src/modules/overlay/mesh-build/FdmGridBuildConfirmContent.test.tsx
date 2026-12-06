import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import {
  conciseFdmGridBuildError,
  FdmGridBuildConfirmContent,
} from "./FdmGridBuildConfirmContent";

describe("FdmGridBuildConfirmContent", () => {
  it("renders structured grid target, scene geometry and discretization metrics", () => {
    const html = renderToStaticMarkup(
      <FdmGridBuildConfirmContent
        commandId="grid.build-fdm"
        commandStatus="ready"
        geometryBounds={{
          min: [-5e-8, -2e-8, 0],
          max: [5e-8, 2e-8, 1e-8],
        }}
        gridMemoryMB={12.5}
        gridShape={[100, 40, 10]}
        gridSpacing={[1e-9, 1e-9, 1e-9]}
        membershipRevision={4}
        mode="pre-build"
        objectsCount={3}
        ready={true}
        sceneRevision={7}
        totalCells={40000}
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
        onOpenMeshOverview={() => undefined}
      />,
    );

    expect(html).toContain("FDM Structured Grid &amp; Mask Refresh");
    expect(html).toContain("grid.build-fdm");
    expect(html).toContain("Revision 7");
    expect(html).toContain("3 objects");
    expect(html).toContain("100 × 40 × 10");
    expect(html).toContain("40,000");
    expect(html).toContain("12.50 MB");
    expect(html).toContain("Build Grid &amp; Materialize Masks");
    expect(html).toContain("Mesh Overview");
  });

  it("blocks a grid whose rounded cell count misses the requested extent", () => {
    const html = renderToStaticMarkup(
      <FdmGridBuildConfirmContent
        commandId="grid.build-fdm"
        commandStatus="ready"
        geometryBounds={{ min: [0, 0, 0], max: [600e-9, 320e-9, 12e-9] }}
        gridExtentMismatch={{
          axis: "Y",
          cellCount: 107,
          cellSizeM: 3e-9,
          extentM: 320e-9,
          realizedExtentM: 321e-9,
        }}
        gridShape={[200, 107, 4]}
        gridSpacing={[3e-9, 3e-9, 3e-9]}
        mode="pre-build"
        objectsCount={1}
        ready={true}
        onEditGridSizing={() => undefined}
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
      />,
    );
    expect(html).toContain("Cell size does not match the geometry extent");
    expect(html).toContain("Y extent 320 nm");
    expect(html).toContain("321 nm");
    expect(html).toContain("Edit cell size");
    expect(html).toContain("disabled=\"\"");
  });

  it("turns Python FDM tracebacks into a short repair message", () => {
    const error = conciseFdmGridBuildError(
      "SceneDocument could not be lowered: FDM requires at least 'default_cell' or 'per_magnet'\nTraceback (most recent call last):\nValueError: FDM requires at least 'default_cell' or 'per_magnet'",
    );
    expect(error.message).toBe("The requested FDM cell count could not be converted to a cell size.");
    expect(error.action).toContain("Cell count N");
    expect(error.message).not.toContain("Traceback");

    const incompletePhysics = conciseFdmGridBuildError(
      "scene_incomplete_physics: Problem requires at least one interaction or material anisotropy",
    );
    expect(incompletePhysics.action).toMatch(/Exchange|Demag|anisotropy/i);
    expect(incompletePhysics.action).toMatch(/Physics|Study/i);
    expect(incompletePhysics.action).not.toContain("Review the FDM grid settings");

    const incompletePyErr = conciseFdmGridBuildError(
      "IncompletePhysicsError: Problem requires at least one interaction or material anisotropy",
    );
    expect(incompletePyErr.action).toMatch(/Exchange|Demag|anisotropy/i);
  });

  it("renders a blocking preflight alert when FDM physics terms are missing", () => {
    const html = renderToStaticMarkup(
      <FdmGridBuildConfirmContent
        commandId="grid.build-fdm"
        commandStatus="ready"
        gridShape={[60, 60, 1]}
        gridSpacing={[5e-9, 5e-9, 5e-9]}
        mode="pre-build"
        objectsCount={1}
        physicsBlockReason="Enable at least one interaction (Exchange or Demag) or material anisotropy in Physics or Study before building the FDM grid."
        ready={true}
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
        onConfigurePhysics={() => undefined}
      />,
    );

    expect(html).toContain('role="alert"');
    expect(html).toMatch(/Physics|Study/i);
    expect(html).toContain("Configure Physics");
    expect(html).toContain('disabled=""');
  });

  it("handles loading and post-build completed states", () => {
    const postBuildHtml = renderToStaticMarkup(
      <FdmGridBuildConfirmContent
        commandId="grid.build-fdm"
        commandStatus="completed"
        mode="post-build"
        objectsCount={1}
        rendered={true}
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
      />,
    );

    expect(postBuildHtml).toContain("Grid &amp; Masks Materialized");
    expect(postBuildHtml).toContain("Published grid dimensions and membership masks rendered in the viewport.");
    expect(postBuildHtml).toContain("Close");
  });

  it("renders error banner when build fails", () => {
    const errorHtml = renderToStaticMarkup(
      <FdmGridBuildConfirmContent
        commandId="grid.build-fdm"
        commandStatus="failed"
        errorMessage="Geometry intersects non-manifold boundaries"
        mode="error"
        objectsCount={1}
        onApplyBuild={() => undefined}
        onCancel={() => undefined}
      />,
    );

    expect(errorHtml).toContain("Build Error");
    expect(errorHtml).toContain("Geometry intersects non-manifold boundaries");
  });
});
