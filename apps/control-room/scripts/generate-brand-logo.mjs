#!/usr/bin/env node
/**
 * Reproducibly generates all static Fullmag pure-vector SVG brand assets
 * (Dark Obsidian & Light Quartz, transparent marks, Liquid-Glass App Icons,
 * and 20px compact AppBar marks) directly from `fullmagLogoGeometry.ts`.
 */

import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  buildCompactMarkSvg,
  buildFaviconSvg,
  buildLogoScene,
  buildStandaloneLogoSvg,
  buildWordmarkLockupSvg,
} from "../src/shared/brand/fullmagLogoGeometry.ts";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(scriptDir, "..");
const repoRoot = path.resolve(appRoot, "../..");
const publicBrandDir = path.join(appRoot, "public/brand");
const docsDir = path.join(repoRoot, "docs");
const publicDocsStaticDir = path.join(repoRoot, "public_docs/site/_static");
const wikiDir = path.join(repoRoot, "wiki");
const wikiLogoDir = path.join(wikiDir, "logo");

mkdirSync(publicBrandDir, { recursive: true });
mkdirSync(docsDir, { recursive: true });
mkdirSync(publicDocsStaticDir, { recursive: true });
mkdirSync(wikiLogoDir, { recursive: true });

const darkScene = buildLogoScene("liquid-morph", "dark");
const lightScene = buildLogoScene("liquid-morph", "light");

for (const [label, scene] of [
  ["dark", darkScene],
  ["light", lightScene],
]) {
  const { topology } = scene;
  if (topology.nonManifoldEdgeCount !== 0) {
    throw new Error(
      `Brand logo ${label} mesh has ${topology.nonManifoldEdgeCount} non-manifold edges.`,
    );
  }
  if (topology.quadCount < 100 || topology.triCount < 80) {
    throw new Error(
      `Unexpected brand logo ${label} cell counts: ${topology.quadCount} quads, ${topology.triCount} tris.`,
    );
  }
}

const outputs = [
  // Primary transparent Dark Obsidian mark (replaces 1.0 MB bitmap auto-trace)
  [
    path.join(publicBrandDir, "fullmag-logo-vector.svg"),
    buildStandaloneLogoSvg(darkScene, false, "mark-dark"),
  ],
  // Dedicated Light Quartz transparent mark for Light Latte UI surfaces
  [
    path.join(publicBrandDir, "fullmag-logo-mark-light.svg"),
    buildStandaloneLogoSvg(lightScene, false, "mark-light"),
  ],
  // Dedicated Dark Obsidian & Light Quartz Liquid-Glass App Icons
  [
    path.join(publicBrandDir, "fullmag-logo-dark.svg"),
    buildStandaloneLogoSvg(darkScene, true, "icon-dark"),
  ],
  [
    path.join(publicBrandDir, "fullmag-logo-light.svg"),
    buildStandaloneLogoSvg(lightScene, true, "icon-light"),
  ],
  // Optical 20-24px AppBar compact marks
  [
    path.join(publicBrandDir, "fullmag-mark-compact-dark.svg"),
    buildCompactMarkSvg("dark"),
  ],
  [
    path.join(publicBrandDir, "fullmag-mark-compact-light.svg"),
    buildCompactMarkSvg("light"),
  ],
  // Tight-cropped squircle SVG favicon (94% optical fill for browser tabs, docs, wiki, website)
  [
    path.join(publicBrandDir, "fullmag-favicon.svg"),
    buildFaviconSvg(darkScene, "favicon"),
  ],
  [
    path.join(publicDocsStaticDir, "favicon.svg"),
    buildFaviconSvg(darkScene, "docs-favicon"),
  ],
  [
    path.join(wikiDir, "favicon.svg"),
    buildFaviconSvg(darkScene, "wiki-favicon"),
  ],
  // Wiki horizontal Dark/Light wordmark lockups
  [
    path.join(wikiLogoDir, "dark.svg"),
    buildWordmarkLockupSvg(darkScene, "wiki-dark"),
  ],
  [
    path.join(wikiLogoDir, "light.svg"),
    buildWordmarkLockupSvg(lightScene, "wiki-light"),
  ],
  // Repository docs & GitHub README Dark/Light icons (replaces 1.4 MB trace)
  [
    path.join(docsDir, "fullmag-logo-dark.svg"),
    buildStandaloneLogoSvg(darkScene, true, "docs-dark"),
  ],
  [
    path.join(docsDir, "fullmag-logo-light.svg"),
    buildStandaloneLogoSvg(lightScene, true, "docs-light"),
  ],
  [
    path.join(docsDir, "fullmag-logo-traced-optimized.svg"),
    buildStandaloneLogoSvg(darkScene, true, "docs-compat"),
  ],
];

for (const [targetPath, content] of outputs) {
  writeFileSync(targetPath, content, "utf8");
  const kb = (Buffer.byteLength(content, "utf8") / 1024).toFixed(1);
  console.log(`Generated ${path.relative(repoRoot, targetPath)} (${kb} KB)`);
}

console.log(
  `Verified watertight topology: ${darkScene.topology.quadCount} FDM quads + ${darkScene.topology.triCount} Delaunay FEM tris, ${darkScene.topology.interiorEdgeCount} interior edges, ${darkScene.topology.boundaryEdgeCount} boundary edges, 0 non-manifold edges.`,
);
