import { DoubleSide, FrontSide, MeshBasicMaterial, MeshStandardMaterial } from "three";
import { describe, expect, it } from "vitest";

import {
  applyViewport3DTrimPreset,
  DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
  normalizeViewport3DDynamicCameraPeelState,
} from "./viewport3dTrimModel";
import {
  applyViewport3DTrimShaderPatch,
  createViewport3DSharedTrimUniforms,
  syncViewport3DMaterialProgramFlags,
  syncViewport3DMaterialTrimGate,
  syncViewport3DSharedTrimUniforms,
} from "./viewport3dTrimShader";

describe("viewport3dTrimShader", () => {
  const bounds = {
    center: [0, 0, 0] as [number, number, number],
    radius: 100e-9,
    size: [200e-9, 200e-9, 200e-9] as [number, number, number],
  };

  it("syncs shared uniforms cleanly and reports zero change on identical frames (idle zero-redraw guarantee)", () => {
    const uniforms = createViewport3DSharedTrimUniforms();
    const trim = applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "octant");
    const peel = normalizeViewport3DDynamicCameraPeelState({
      enabled: true,
      mode: "radial-sphere",
      style: "dither",
      depthFraction: 0.7,
    });

    const firstChanged = syncViewport3DSharedTrimUniforms({
      bounds,
      cameraPosition: [180e-9, -180e-9, 120e-9],
      cameraForward: [-0.6, 0.6, -0.4],
      trim,
      peel,
      uniforms,
    });
    expect(firstChanged).toBe(true);
    expect(uniforms.uFmTrimMode.value).toBe(3);
    expect(uniforms.uFmPeelEnabled.value).toBe(1);
    expect(uniforms.uFmPeelMode.value).toBe(1);
    expect(uniforms.uFmPeelStyle.value).toBe(1);
    expect(uniforms.uFmPeelFar.value).toBeGreaterThan(uniforms.uFmPeelNear.value);

    // Calling again with identical camera & state reports zero changes
    const secondChanged = syncViewport3DSharedTrimUniforms({
      bounds,
      cameraPosition: [180e-9, -180e-9, 120e-9],
      cameraForward: [-0.6, 0.6, -0.4],
      trim,
      peel,
      uniforms,
    });
    expect(secondChanged).toBe(false);
  });

  it("patches built-in materials with stable cache key and supports in-place scope gating", () => {
    const uniforms = createViewport3DSharedTrimUniforms();
    const mat = new MeshStandardMaterial();
    const gate = applyViewport3DTrimShaderPatch(mat, {
      trimApply: true,
      peelApply: false,
      uniforms,
    });
    expect(gate).not.toBeNull();
    expect(gate!.uFmTrimApply.value).toBe(1);
    expect(gate!.uFmPeelApply.value).toBe(0);
    expect(mat.customProgramCacheKey()).toContain("fm-trim-v1");

    const fakeShader = {
      uniforms: {} as Record<string, unknown>,
      vertexShader: "#include <common>\nvoid main() {\n#include <begin_vertex>\n}",
      fragmentShader: "#include <common>\nvoid main() {\n#include <color_fragment>\n}",
    };
    mat.onBeforeCompile(fakeShader as never, {} as never);
    expect(fakeShader.vertexShader).toContain("vFmTrimWorldPos");
    expect(fakeShader.vertexShader).toContain("USE_INSTANCING");
    expect(fakeShader.fragmentShader).toContain("fmEvaluateTrimAndPeel");
    expect(fakeShader.uniforms.uFmTrimMode).toBe(uniforms.uFmTrimMode);
    expect(fakeShader.uniforms.uFmTrimApply).toBe(gate!.uFmTrimApply);

    // Updating gates in place never changes cache key or patches twice
    syncViewport3DMaterialTrimGate(mat, {
      trimApply: false,
      peelApply: true,
      isCutCap: true,
    });
    expect(gate!.uFmTrimApply.value).toBe(0);
    expect(gate!.uFmPeelApply.value).toBe(1);
    expect(gate!.uFmIsCutCap.value).toBe(1);

    // Re-calling patch reuses the exact same gate object
    const gate2 = applyViewport3DTrimShaderPatch(mat, { trimApply: true });
    expect(gate2).toBe(gate);
    expect(gate2!.uFmTrimApply.value).toBe(1);

    const basic = new MeshBasicMaterial();
    applyViewport3DTrimShaderPatch(basic, { uniforms });
    expect(basic.customProgramCacheKey()).toContain("fm-trim-v1");

    mat.dispose();
    basic.dispose();
  });

  it("resets trim and peel modes to 0 when turned off", () => {
    const uniforms = createViewport3DSharedTrimUniforms();
    syncViewport3DSharedTrimUniforms({
      bounds,
      cameraPosition: [0, 0, 200e-9],
      cameraForward: [0, 0, -1],
      trim: applyViewport3DTrimPreset(DEFAULT_VIEWPORT_3D_TRIM_STATE, "half-x"),
      peel: normalizeViewport3DDynamicCameraPeelState({ enabled: true }),
      uniforms,
    });
    expect(uniforms.uFmTrimMode.value).toBe(1);
    expect(uniforms.uFmPeelEnabled.value).toBe(1);

    syncViewport3DSharedTrimUniforms({
      bounds,
      cameraPosition: [0, 0, 200e-9],
      cameraForward: [0, 0, -1],
      trim: DEFAULT_VIEWPORT_3D_TRIM_STATE,
      peel: DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
      uniforms,
    });
    expect(uniforms.uFmTrimMode.value).toBe(0);
    expect(uniforms.uFmPeelEnabled.value).toBe(0);
  });

  it("increments material.version only when transparent or side transitions", () => {
    const mat = new MeshStandardMaterial({ side: FrontSide, transparent: false });
    applyViewport3DTrimShaderPatch(mat);
    const v0 = mat.version;

    // Unchanged flags must not trigger shader recompilation
    syncViewport3DMaterialProgramFlags(mat);
    expect(mat.version).toBe(v0);

    // Enabling smooth-alpha peel toggles transparent -> must increment version
    mat.transparent = true;
    syncViewport3DMaterialProgramFlags(mat);
    expect(mat.version).toBe(v0 + 1);

    // Opening cut-open toggles side FrontSide -> DoubleSide -> must increment version
    mat.side = DoubleSide;
    syncViewport3DMaterialProgramFlags(mat);
    expect(mat.version).toBe(v0 + 2);

    // Stable again -> no further bumps
    syncViewport3DMaterialProgramFlags(mat);
    expect(mat.version).toBe(v0 + 2);
    mat.dispose();
  });
});
