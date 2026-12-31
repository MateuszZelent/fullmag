import { describe, expect, it } from "vitest";

import type { DecodedComplexFieldVector } from "@/kernel/api/codecs/types";
import {
  buildSignedStiffnessBreakdown,
  complexModeVectorFromInterleaved,
  computeGlobalModeMetrics,
  computeModeLocalization,
  computeModeOverlapMatrix,
  computeModeScalarField,
  computeSymplecticInnerProduct,
  computeVerbaKorberEllipticity,
  extractModeChordCut,
  extractModeNodalLines,
  prepareModeChordCut,
  prepareModePhasor,
  rotateComplexVectorsByPhasor,
  sliceComplexMode2D,
  type ComplexModeVector,
} from "./modeDiagnostics";

function makeUniformMode(
  n: number,
  reX: number,
  imX: number,
  reY: number,
  imY: number,
  reZ = 0,
  imZ = 0,
): ComplexModeVector {
  return {
    reX: new Float64Array(n).fill(reX),
    imX: new Float64Array(n).fill(imX),
    reY: new Float64Array(n).fill(reY),
    imY: new Float64Array(n).fill(imY),
    reZ: new Float64Array(n).fill(reZ),
    imZ: new Float64Array(n).fill(imZ),
  };
}

describe("modeDiagnostics", () => {
  it("computes amplitude, masked phase, phase-rotated phasor, Stokes s3, and ellipticity accurately", () => {
    // 3 points with m0 along z:
    // p0: right-circular (1, i, 0) => s3 = +1, ellipticity = 1, |m| = sqrt(2)
    // p1: left-circular  (1, -i, 0) => s3 = -1, ellipticity = 1, |m| = sqrt(2)
    // p2: elliptical     (2, i, 0)  => s3 = 2*(2*1)/(4+1) = 0.8, ellipticity b/a = 0.5
    const vec: ComplexModeVector = {
      reX: [1, 1, 2],
      imX: [0, 0, 0],
      reY: [0, 0, 0],
      imY: [1, -1, 1],
      reZ: [0, 0, 0],
      imZ: [0, 0, 0],
    };

    const amp = computeModeScalarField(vec, "amplitude", 0, [0, 0, 1]);
    expect(amp.recommendedColormap).toBe("inferno");
    expect(amp.values[0]).toBeCloseTo(Math.SQRT2, 6);
    expect(amp.values[2]).toBeCloseTo(Math.sqrt(5), 6);

    const chirality = computeModeScalarField(vec, "chirality", 0, [0, 0, 1]);
    expect(chirality.recommendedColormap).toBe("rdbu");
    expect(chirality.stokesS3[0]).toBeCloseTo(1.0, 6);
    expect(chirality.stokesS3[1]).toBeCloseTo(-1.0, 6);
    expect(chirality.stokesS3[2]).toBeCloseTo(0.8, 6);
    expect(chirality.ellipticity[0]).toBeCloseTo(1.0, 6);
    expect(chirality.ellipticity[1]).toBeCloseTo(1.0, 6);
    expect(chirality.ellipticity[2]).toBeCloseTo(0.5, 6);

    // Phase-rotated phasor Re[m1 * e^(-i phi)] at phi = pi/2 for m1 = 1 + 0i => cos(pi/2) = 0
    const phasor0 = computeModeScalarField(vec, "phasor", 0, [0, 0, 1]);
    const phasorPi2 = computeModeScalarField(vec, "phasor", Math.PI / 2, [0, 0, 1]);
    expect(phasor0.values[0]).toBeCloseTo(1.0, 6);
    expect(phasorPi2.values[0]).toBeCloseTo(0.0, 6);

    // Phase-invariant envelope peak componentMaxAmplitude stays strictly constant across phi
    // so harmonic phasor playback can lock a stable symmetric [-M, +M] colorbar range
    const phases = [0, Math.PI / 6, Math.PI / 4, Math.PI / 2, Math.PI, (3 * Math.PI) / 2];
    const complexMixed: ComplexModeVector = {
      reX: [3, -1, 0],
      imX: [4, 2, 0], // max |m_x| = hypot(3, 4) = 5
      reY: [0, 0, 6],
      imY: [0, 0, 8], // max |m_y| = hypot(6, 8) = 10
      reZ: [0, 0, 0],
      imZ: [0, 0, 0],
    };
    for (const phi of phases) {
      const px = computeModeScalarField(complexMixed, "phasor", phi, [0, 0, 1], { component: "x" });
      const py = computeModeScalarField(complexMixed, "phasor", phi, [0, 0, 1], { component: "y" });
      expect(px.componentMaxAmplitude).toBeCloseTo(5.0, 10);
      expect(py.componentMaxAmplitude).toBeCloseTo(10.0, 10);
      for (let i = 0; i < px.values.length; i += 1) {
        expect(Math.abs(px.values[i]!)).toBeLessThanOrEqual(px.componentMaxAmplitude + 1e-12);
        expect(Math.abs(py.values[i]!)).toBeLessThanOrEqual(py.componentMaxAmplitude + 1e-12);
      }
    }

    // Phase representation carries amplitude mask in [0, 1] and recommends cyclic twilight
    const phase = computeModeScalarField(vec, "phase", 0, [0, 0, 1]);
    expect(phase.recommendedColormap).toBe("twilight");
    expect(phase.amplitudeMask[2]).toBeCloseTo(1.0, 6);
    expect(phase.amplitudeMask[0]!).toBeLessThan(1.0);
  });

  it("matches the full diagnostic projection and its fixed envelope throughout playback", () => {
    const vec = {
      reX: [3, 0, -2], imX: [4, 2, 1],
      reY: [0, -7, 0], imY: [1, 0, 0],
      reZ: [1, 2, 0], imZ: [2, -1, 0],
    };
    const m0 = [1, -2, 3] as const;
    for (const component of ["x", "y", "z", "dominant", "transverse_1", "transverse_2"] as const) {
      for (const phasorConvention of ["exp_plus_i_omega_t", "exp_minus_i_omega_t"] as const) {
        const options = { component, phasorConvention };
        const prepared = prepareModePhasor(vec, m0, options);
        for (const phase of [0, Math.PI / 2, 2.9, Math.PI * 2]) {
          const field = computeModeScalarField(vec, "phasor", phase, m0, options);
          expect(prepared.sample(phase)).toEqual(Float32Array.from(field.values));
          expect(prepared.componentMaxAmplitude).toBe(field.componentMaxAmplitude);
        }
      }
    }
  });

  it("advances a quarter-period phase ramp by one sample in the signed time direction", () => {
    const slice = sliceComplexMode2D({
      kind: "grid3d", nx: 1, ny: 4, nz: 1,
      vector: {
        ...makeUniformMode(4, 0, 0, 0, 0),
        reY: [1, 0, -1, 0],
        imY: [0, -1, 0, 1],
      },
    }, "xy", 0);
    for (const phasorConvention of ["exp_plus_i_omega_t", "exp_minus_i_omega_t"] as const) {
      const options = { component: "dominant", phasorConvention } as const;
      const sign = phasorConvention === "exp_plus_i_omega_t" ? 1 : -1;
      const map = prepareModePhasor(slice.vector, undefined, options);
      const cut = prepareModeChordCut(slice, "v", 0, undefined, options);
      const phase = Math.PI / 2;
      const pixels = map.sample(phase);
      const profile = cut(phase);
      [0, sign, 0, -sign].forEach((value, i) => {
        expect(pixels[i]).toBeCloseTo(value, 12);
        expect(profile.re[i]).toBeCloseTo(value, 12);
      });
    }
  });

  it("samples only the prepared chord, keeping the dominant axis of the entire plane", () => {
    const slice = sliceComplexMode2D({
      kind: "grid3d", nx: 4, ny: 2, nz: 1,
      supportMask: Uint8Array.of(1, 1, 1, 1, 1, 0, 1, 1),
      vector: {
        ...makeUniformMode(8, 3, 2, 0, 0),
        reY: [50, 0, 0, 0, 1, 0, -1, 1],
        imY: [0, 0, 0, 0, -1, 0, 2, -1],
      },
    }, "xy", 0);
    const m0 = [1, 2, 3] as const;
    for (const phasorConvention of ["exp_plus_i_omega_t", "exp_minus_i_omega_t"] as const) {
      for (const component of ["dominant", "transverse_2"] as const) {
        const options = { component, phasorConvention };
        const guarded = Proxy.revocable(slice.vector, {});
        const sample = prepareModeChordCut({ ...slice, vector: guarded.proxy }, "u", 1, m0, options);
        guarded.revoke(); // Subsequent frames must not touch the original plane.
        for (const phase of [0, Math.PI / 2, 1.7]) {
          const chord = sample(phase);
          const cut = (field: Float64Array) => [field[4], field[6], field[7]];
          const reference = (phi: number) =>
            computeModeScalarField(slice.vector, "phasor", phi, m0, options).values;
          expect(chord.re).toEqual(cut(reference(phase)));
          expect(chord.im).toEqual(cut(reference(phase + Math.PI / 2)));
          expect(chord.amplitude).toEqual(cut(computeModeScalarField(slice.vector, "amplitude").values));
          expect(chord.support).toEqual({ count: 4, indices: [0, 2, 3] });
          if (component === "dominant" && phase === 0) {
            expect(chord.re).toEqual([1, -1, 1]);
            expect(chord.zeroCrossings).toBe(1);
          }
        }
      }
    }
  });

  it("unpacks interleaved FMVP v5 DecodedComplexFieldVector cleanly", () => {
    const decoded: DecodedComplexFieldVector = {
      componentCount: 3,
      dtype: "complex128",
      grid: [2, 1, 1],
      pointCount: 2,
      quantityId: "m",
      valueCount: 12,
      values: new Float64Array([1, 2, 3, 4, 5, 6, -1, -2, -3, -4, -5, -6]),
    };
    const vec = complexModeVectorFromInterleaved(decoded);
    expect(Array.from(vec.reX)).toEqual([1, -1]);
    expect(Array.from(vec.imX)).toEqual([2, -2]);
    expect(Array.from(vec.reY)).toEqual([3, -3]);
    expect(Array.from(vec.imY)).toEqual([4, -4]);
    expect(Array.from(vec.reZ)).toEqual([5, -5]);
    expect(Array.from(vec.imZ)).toEqual([6, -6]);
  });

  it("computes exact Verba-Korber ellipticity, IPR / V_eff/V, damping alpha_eff, lifetime, and L_dec", () => {
    // Pure circular mode => E_nu = 1.0, V_eff/V = 1.0
    const circular = makeUniformMode(10, 1, 0, 0, 1);
    expect(computeVerbaKorberEllipticity(circular, [0, 0, 1])).toBeCloseTo(1.0, 6);
    const locUniform = computeModeLocalization(circular);
    expect(locUniform.veffRatio).toBeCloseTo(1.0, 6);
    expect(locUniform.ipr).toBeCloseTo(1.0, 6);

    // Elliptical mode with axes a=2, b=1 => E_nu = (a^2 + b^2)/(2ab) = 5/4 = 1.25
    const elliptical = makeUniformMode(10, 2, 0, 0, 1);
    expect(computeVerbaKorberEllipticity(elliptical, [0, 0, 1])).toBeCloseTo(1.25, 6);

    // Mode localized to 2 out of 10 equal-volume cells => V_eff/V = 0.2, IPR = 5
    const reX = new Float64Array(10);
    const imY = new Float64Array(10);
    reX[0] = 2;
    reX[1] = 2;
    imY[0] = 1;
    imY[1] = 1;
    const localized: ComplexModeVector = {
      reX,
      imX: new Float64Array(10),
      reY: new Float64Array(10),
      imY,
      reZ: new Float64Array(10),
      imZ: new Float64Array(10),
    };
    const metrics = computeGlobalModeMetrics({
      vector: localized,
      frequencyGHz: 10.0,
      alpha: 0.008,
      vgKmPerS: 4.0,
      m0Dir: [0, 0, 1],
    });
    expect(metrics.veffRatio).toBeCloseTo(0.2, 6);
    expect(metrics.ipr).toBeCloseTo(5.0, 6);
    expect(metrics.ellipticityFactor).toBeCloseTo(1.25, 6);
    expect(metrics.alphaEff).toBeCloseTo(0.01, 6);
    expect(metrics.linewidthFwhmGHz).toBeCloseTo(0.2, 6);
    expect(metrics.qualityFactor).toBeCloseTo(50, 6);
    const expectedTauNs = 1 / (2 * Math.PI * 10.0 * 0.01);
    expect(metrics.lifetimeNs).toBeCloseTo(expectedTauNs, 6);
    expect(metrics.decayLengthUm).toBeCloseTo(4.0 * expectedTauNs, 6);
  });

  it("builds signed dynamic stiffness breakdown preserving negative softening terms", () => {
    const terms = buildSignedStiffnessBreakdown({
      exchange: 3.45,
      dipolar: -1.18,
      zeeman: 6.12,
      anisotropy: 0.28,
      dmi: -0.15,
    });

    expect(terms).toHaveLength(5);
    const dipolar = terms.find((t) => t.kind === "dipolar")!;
    expect(dipolar.valueGHz).toBe(-1.18);
    expect(dipolar.valueMT).toBeLessThan(0);
    expect(dipolar.role).toBe("softening");

    const exchange = terms.find((t) => t.kind === "exchange")!;
    expect(exchange.role).toBe("stiffening");
    expect(exchange.valueMT).toBeGreaterThan(100);
  });

  it("computes Hermitian mode overlap matrix and anticrossing gaps", () => {
    const mA = makeUniformMode(8, 1, 0, 0, 0);
    const mB = makeUniformMode(8, 0, 0, 1, 0); // strictly orthogonal to mA
    const mC = makeUniformMode(8, Math.SQRT1_2, 0, Math.SQRT1_2, 0); // 1/sqrt(2) overlap with both mA and mB

    const res = computeModeOverlapMatrix([
      { id: "mA", vector: mA, frequencyGHz: 8.0, linewidthFwhmGHz: 0.2 },
      { id: "mB", vector: mB, frequencyGHz: 8.6, linewidthFwhmGHz: 0.2 },
      { id: "mC", vector: mC, frequencyGHz: 8.3, linewidthFwhmGHz: 0.2 },
    ]);

    expect(res.size).toBe(3);
    expect(res.matrix[0]![0]).toBeCloseTo(1.0, 6);
    expect(res.matrix[0]![1]).toBeCloseTo(0.0, 6);
    expect(res.matrix[0]![2]).toBeCloseTo(Math.SQRT1_2, 6);
    expect(res.matrix[1]![2]).toBeCloseTo(Math.SQRT1_2, 6);
    expect(res.hybridizations[0]!.overlap).toBeCloseTo(Math.SQRT1_2, 6);
    expect(res.hybridizations[0]!.anticrossingGap2gGHz).toBeGreaterThan(0);
    expect(res.hybridizations[0]!.cooperativity).toBeGreaterThan(0);
    expect(res.hybridizations[0]!.isHeuristicGap).toBe(true);

    // Exact LLG Krein-space symplectic orthogonality: elliptical conjugate partners (2, i, 0) & (2, -i, 0)
    // have non-zero Euclidean overlap (3/5 = 0.6) yet strictly ZERO symplectic overlap!
    const mPlus = makeUniformMode(8, 2, 0, 0, 1);
    const mMinus = makeUniformMode(8, 2, 0, 0, -1);
    expect(computeSymplecticInnerProduct(mPlus, mMinus, [0, 0, 1]).abs).toBeCloseTo(0, 9);
    const sympRes = computeModeOverlapMatrix([
      { id: "m+", vector: mPlus, m0Dir: [0, 0, 1] },
      { id: "m-", vector: mMinus, m0Dir: [0, 0, 1] },
    ]);
    expect(sympRes.matrix[0]![1]).toBeCloseTo(0.6, 5);
    expect(sympRes.symplecticMatrix[0]![1]).toBeCloseTo(0.0, 9);
    expect(sympRes.hybridizations[0]!.symplecticOverlap).toBeCloseTo(0.0, 9);
  });

  it("slices structured 3D FDM grids and unstructured FEM tet4 meshes into 2D slices with chord cuts and nodal lines", () => {
    // 1. Structured 3D grid (16 x 12 x 4) with standing cosine mode cos(pi * x) across x in [-1, 1]
    const nx = 16;
    const ny = 12;
    const nz = 4;
    const total = nx * ny * nz;
    const reX = new Float64Array(total);
    const imY = new Float64Array(total);
    const zeros = new Float64Array(total);

    for (let iz = 0; iz < nz; iz++) {
      const zScale = 1 + iz; // z=0 -> 1, z=3 -> 4
      for (let iy = 0; iy < ny; iy++) {
        for (let ix = 0; ix < nx; ix++) {
          const x = -1 + (2 * ix) / (nx - 1);
          const idx = (iz * ny + iy) * nx + ix;
          reX[idx] = zScale * Math.cos(Math.PI * x); // two zero-crossings at x = -0.5 and +0.5
          imY[idx] = zScale * 0.5 * Math.cos(Math.PI * x);
        }
      }
    }

    const slice = sliceComplexMode2D(
      {
        kind: "grid3d",
        nx,
        ny,
        nz,
        bounds: [-1, 1, -1, 1, 0, 3],
        vector: { reX, imX: zeros, reY: zeros, imY, reZ: zeros, imZ: zeros },
      },
      "xy",
      0.5, // z = 1.5 => linear interpolation gives zScale = 2.5
    );

    expect(slice.nu).toBe(nx);
    expect(slice.nv).toBe(ny);
    expect(slice.sliceCoordinate).toBeCloseTo(1.5, 6);
    // At x = -1 (ix=0), cos(-pi) = -1, zScale = 2.5 => reX = -2.5
    expect(slice.vector.reX[0]).toBeCloseTo(-2.5, 5);

    const chord = extractModeChordCut(slice, "u", 0.5, 0, [0, 0, 1]);
    expect(chord.coords).toHaveLength(nx);
    expect(chord.zeroCrossings).toBe(2);

    const nodals = extractModeNodalLines(slice, 0, [0, 0, 1]);
    expect(nodals.length).toBeGreaterThan(10);

    // 2. Unstructured FEM tet4 mesh (unit cube split into 5 tetrahedra, linear field reX = x + z)
    const cubePos = new Float64Array([
      0, 0, 0, // 0
      1, 0, 0, // 1
      1, 1, 0, // 2
      0, 1, 0, // 3
      0, 0, 1, // 4
      1, 0, 1, // 5
      1, 1, 1, // 6
      0, 1, 1, // 7
    ]);
    const cubeTets = new Uint32Array([
      0, 1, 3, 4,
      1, 2, 3, 6,
      1, 4, 5, 6,
      3, 4, 6, 7,
      1, 3, 4, 6,
    ]);
    const nNodes = 8;
    const femReX = new Float64Array(nNodes);
    const femZeros = new Float64Array(nNodes);
    for (let i = 0; i < nNodes; i++) {
      femReX[i] = cubePos[3 * i]! + cubePos[3 * i + 2]!; // x + z
    }

    const femSlice = sliceComplexMode2D(
      {
        kind: "unstructured",
        positions: cubePos,
        tetIndices: cubeTets,
        vector: {
          reX: femReX,
          imX: femZeros,
          reY: femZeros,
          imY: femZeros,
          reZ: femZeros,
          imZ: femZeros,
        },
      },
      "xy",
      0.5, // z = 0.5
      11,
    );

    // Center pixel (i=5, j=5) corresponds to (x=0.5, y=0.5, z=0.5) => expected reX = 1.0
    const centerIdx = 5 * 11 + 5;
    expect(femSlice.occupancyMask[centerIdx]).toBe(1);
    expect(femSlice.vector.reX[centerIdx]).toBeCloseTo(1.0, 3);
  });

  function preservesZeroGilbertDampingWithoutManufacturingPositiveLinewidth() {
    const circular = makeUniformMode(8, 1, 0, 0, 1);
    const metrics = computeGlobalModeMetrics({
      vector: circular,
      frequencyGHz: 10.0,
      alpha: 0,
      m0Dir: [0, 0, 1],
    });

    expect(metrics.alphaEff).toBe(0);
    expect(metrics.linewidthFwhmGHz).toBe(0);
    expect(metrics.qualityFactor).toBe(Number.POSITIVE_INFINITY);
    expect(metrics.lifetimeNs).toBe(Number.POSITIVE_INFINITY);

    const zeroFrequency = computeGlobalModeMetrics({
      vector: circular,
      frequencyGHz: 0,
      alpha: 0.01,
      m0Dir: [0, 0, 1],
    });
    expect(zeroFrequency.linewidthFwhmGHz).toBe(0);
  }

  it(
    "preserves zero Gilbert damping without manufacturing a positive linewidth",
    preservesZeroGilbertDampingWithoutManufacturingPositiveLinewidth,
  );

  it("handles lossless Im(f)=0, singular symplectic norm, incompatible overlap spaces, and shared phasor sign", () => {
    // 1. Explicit lossless Im(f) === 0 must produce alphaEff = 0, tau = Infinity (NOT alpha * E_nu)
    const circ = makeUniformMode(8, 1, 0, 0, 1);
    const lossless = computeGlobalModeMetrics({
      vector: circ,
      frequencyGHz: 10.0,
      alpha: 0.01,
      imaginaryFrequencyGHz: 0,
      m0Dir: [0, 0, 1],
    });
    expect(lossless.alphaEff).toBe(0);
    expect(lossless.linewidthFwhmGHz).toBe(0);
    expect(lossless.qualityFactor).toBe(Number.POSITIVE_INFINITY);
    expect(lossless.lifetimeNs).toBe(Number.POSITIVE_INFINITY);

    // 2. Linearly polarized mode has vanishing symplectic norm => ellipticity = Infinity (NOT 1!)
    const linear = makeUniformMode(8, 1, 0, 0, 0);
    const linMetrics = computeGlobalModeMetrics({
      vector: linear,
      frequencyGHz: 10.0,
      alpha: 0.01,
      m0Dir: [0, 0, 1],
    });
    expect(linMetrics.ellipticityFactor).toBe(Number.POSITIVE_INFINITY);
    expect(Number.isNaN(linMetrics.alphaEff)).toBe(true);

    // Vanished symplectic norm is represented as NaN (no norm), NOT 0 (orthogonal)
    const linOverlap = computeModeOverlapMatrix([
      { id: "linA", vector: linear, m0Dir: [0, 0, 1] },
      { id: "circB", vector: circ, m0Dir: [0, 0, 1] },
    ]);
    expect(Number.isNaN(linOverlap.symplecticMatrix[0]![0])).toBe(true);
    expect(Number.isNaN(linOverlap.symplecticMatrix[0]![1])).toBe(true);
    expect(linOverlap.hybridizations[0]!.symplecticOverlap).toBeNull();

    // 3. Mismatched lengths or mesh IDs must NOT silently truncate to common prefix
    const shortMode = makeUniformMode(5, 1, 0, 0, 1);
    const mismatch = computeModeOverlapMatrix([
      { id: "n8", vector: circ, meshId: "mesh-A", m0Dir: [0, 0, 1] },
      { id: "n5", vector: shortMode, meshId: "mesh-A", m0Dir: [0, 0, 1] },
      { id: "meshB", vector: circ, meshId: "mesh-B", m0Dir: [0, 0, 1] },
    ]);
    expect(Number.isNaN(mismatch.matrix[0]![1])).toBe(true);
    expect(Number.isNaN(mismatch.matrix[0]![2])).toBe(true);
    expect(mismatch.hybridizations.every((h) => Boolean(h.incompatibleReason))).toBe(true);

    // 4. Shared phasor sign: Re[m~ exp(s i phi)] agrees between scalar field and rotated 3D vectors for both conventions
    const vecTest = makeUniformMode(2, 0, 1, 0, 0); // pure i along x
    const phi = Math.PI / 2;
    for (const conv of ["exp_minus_i_omega_t", "exp_plus_i_omega_t"] as const) {
      const scalar = computeModeScalarField(vecTest, "phasor", phi, [0, 0, 1], {
        component: "x",
        phasorConvention: conv,
      });
      const arrows = rotateComplexVectorsByPhasor(vecTest, 2, phi, conv);
      expect(arrows[0]).toBeCloseTo(scalar.values[0]!, 6);
    }
  });
});
