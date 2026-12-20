import { describe, expect, it } from "vitest";

import {
  buildCompactMarkSvg,
  buildLogoScene,
  buildStandaloneLogoSvg,
  scopeSvgIds,
} from "./fullmagLogoGeometry";

describe("fullmagLogoGeometry", () => {
  it("builds a watertight hybrid FDM-to-Delaunay-FEM mesh with zero non-manifold edges", () => {
    for (const theme of ["dark", "light"] as const) {
      const scene = buildLogoScene("liquid-morph", theme);
      expect(scene.topology.quadCount).toBe(148);
      expect(scene.topology.triCount).toBeGreaterThanOrEqual(100);
      expect(scene.topology.nonManifoldEdgeCount).toBe(0);
      expect(scene.topology.interiorEdgeCount).toBeGreaterThan(350);
      expect(scene.topology.boundaryEdgeCount).toBeGreaterThan(100);
      expect(scene.unitMeta).toHaveLength(scene.quadCount + scene.triCount);
      expect(scene.planes).toHaveLength(6);
    }
  });

  it("omits any pulsing center glint dot and generates valid standalone SVGs for Dark and Light", () => {
    const darkScene = buildLogoScene("liquid-morph", "dark");
    const lightScene = buildLogoScene("liquid-morph", "light");

    const darkMark = buildStandaloneLogoSvg(darkScene, false, "test-dark");
    const lightIcon = buildStandaloneLogoSvg(lightScene, true, "test-light");

    expect(darkMark).toContain("<svg ");
    expect(darkMark).toContain("</svg>");
    expect(darkMark).toContain("<polygon ");
    expect(darkMark).toContain("<path ");
    expect(darkMark).not.toContain("fm-glass-glint");
    expect(darkMark).not.toContain('data-layer-idx="0"');

    expect(lightIcon).toContain("<rect ");
    expect(lightIcon).toContain("fm-bg-liquid-morph-light-test-light");
    expect(lightIcon).not.toContain("fm-glass-glint");
  });

  it("scopes SVG gradient and filter IDs cleanly without collisions", () => {
    const sample = '<defs><linearGradient id="fm-a"/><filter id="fm-b"/></defs><path fill="url(#fm-a)" filter="url(#fm-b)"/>';
    const scoped = scopeSvgIds(sample, "p5");
    expect(scoped).toContain('id="fm-a-p5"');
    expect(scoped).toContain('id="fm-b-p5"');
    expect(scoped).toContain('fill="url(#fm-a-p5)"');
    expect(scoped).toContain('filter="url(#fm-b-p5)"');
  });

  it("generates lightweight adaptive 20px compact marks for dark and light themes", () => {
    const darkCompact = buildCompactMarkSvg("dark");
    const lightCompact = buildCompactMarkSvg("light");
    expect(darkCompact).toContain('viewBox="0 0 64 40"');
    expect(lightCompact).toContain('viewBox="0 0 64 40"');
    expect(darkCompact.length).toBeLessThan(2_048);
    expect(lightCompact.length).toBeLessThan(2_048);
  });
});
