import { describe, expect, it } from "vitest";

import {
  analyzeCrystalRotationSo3,
  assembleVoigt6x6FromProperties,
  checkCholeskyBorn6x6,
  computeEffectiveVoigtPoissonRatio,
  computeRayleighFromQWindow,
  CRYSTAL_ORIENTATION_PRESETS,
  crystalRotationFromMiller,
  DEFAULT_SHAPE_NORMAL,
  cubicB1PaToLambda100,
  cubicB2PaToLambda111,
  cubicLambda100ToB1Pa,
  cubicLambda111ToB2Pa,
  defaultVoigt21FromSymmetry,
  fromIrStiffnessSymmetry,
  hasOutOfPlaneShapeNormalComponent,
  IDENTITY_3X3,
  isNearIncompressiblePoisson,
  NEAR_INCOMPRESSIBLE_POISSON_THRESHOLD,
  normalizeCatalogElasticSymmetry,
  normalizeElasticKinematics,
  normalizeFiniteStrainConstitutiveModel,
  normalizeShapeNormal,
  orthonormalizeRotationSo3,
  packVoigt6x6To21,
  resolveKelvinVoigtFromFQ,
  SO3_TOLERANCE,
  toIrStiffnessSymmetry,
  unpackVoigt21To6x6,
  validateFiniteStrainElasticityCompatibility,
  validateShapeNormal,
  validateVoigt21Psd,
  VOIGT21_DIAGONAL_INDICES,
  voigtUpperIndex,
} from "./elasticMath";

describe("elasticMath — Voigt-6/21, Cholesky Born SPD, SO(3), Jacobi PSD, fQ & Rayleigh", () => {
  it("maps catalog elastic symmetries to/from fullmag-ir StiffnessTensorIR tags", () => {
    expect(toIrStiffnessSymmetry("isotropic")).toBe("isotropic");
    expect(toIrStiffnessSymmetry("cubic")).toBe("cubic");
    expect(toIrStiffnessSymmetry("hexagonal")).toBe("hexagonal");
    expect(toIrStiffnessSymmetry("trigonal_3m")).toBe("trigonal3m");
    expect(toIrStiffnessSymmetry("tetragonal_4mmm")).toBe("tetragonal4mmm");
    expect(toIrStiffnessSymmetry("orthorhombic")).toBe("orthorhombic");
    expect(toIrStiffnessSymmetry("anisotropic")).toBe("anisotropic_voigt21");

    expect(fromIrStiffnessSymmetry("trigonal3m")).toBe("trigonal_3m");
    expect(fromIrStiffnessSymmetry("tetragonal4mmm")).toBe("tetragonal_4mmm");
    expect(fromIrStiffnessSymmetry("anisotropic_voigt21")).toBe("anisotropic");
    expect(fromIrStiffnessSymmetry("anisotropic_voigt_21")).toBe("anisotropic");
    expect(normalizeCatalogElasticSymmetry("general_anisotropic")).toBe("anisotropic");
    expect(normalizeCatalogElasticSymmetry("unknown")).toBeNull();
  });

  it("converts cubic lambda_100/lambda_111 to B1/B2 using the Python DSL equations", () => {
    expect(cubicLambda100ToB1Pa(2e-6, 269e9, 107.7e9)).toBeCloseTo(-483900, 6);
    expect(cubicLambda111ToB2Pa(-1e-6, 76.4e9)).toBeCloseTo(229200, 6);
    expect(cubicB1PaToLambda100(-483900, 269e9, 107.7e9)).toBeCloseTo(2e-6, 14);
    expect(cubicB2PaToLambda111(229200, 76.4e9)).toBeCloseTo(-1e-6, 14);
    expect(cubicLambda100ToB1Pa(1e-6, 100, 100)).toBeNull();
    expect(cubicLambda111ToB2Pa(1e-6, 0)).toBeNull();
  });

  it("packs and unpacks 21-entry upper-triangular Voigt matrices with exact diagonal indices", () => {
    expect([0, 1, 2, 3, 4, 5].map((i) => voigtUpperIndex(i, i))).toEqual([
      ...VOIGT21_DIAGONAL_INDICES,
    ]);
    const upper = Array.from({ length: 21 }, (_, idx) => (idx + 1) * 1e9);
    const mat = unpackVoigt21To6x6(upper);
    for (let r = 0; r < 6; r += 1) {
      for (let c = 0; c < 6; c += 1) {
        expect(mat[r]![c]).toBe(mat[c]![r]);
      }
    }
    expect(packVoigt6x6To21(mat)).toEqual(upper);
  });

  it("validates Born SPD via exact 6x6 Cholesky across all 7 crystal symmetries", () => {
    // 1. Isotropic (Fused Silica)
    const iso = assembleVoigt6x6FromProperties({
      elastic_symmetry: "isotropic",
      youngs_modulus_pa: 73e9,
      poissons_ratio: 0.17,
    });
    expect(iso.ok).toBe(true);
    if (iso.ok) {
      expect(checkCholeskyBorn6x6(iso.matrix).ok).toBe(true);
      expect(iso.matrix[3]![3]).toBeCloseTo(73e9 / (2 * 1.17), 1);
    }

    // 2. Cubic (YIG)
    const cubic = assembleVoigt6x6FromProperties({
      elastic_symmetry: "cubic",
      c11_pa: 269e9,
      c12_pa: 107.7e9,
      c44_pa: 76.4e9,
    });
    expect(cubic.ok && checkCholeskyBorn6x6(cubic.matrix).ok).toBe(true);

    // 3. Hexagonal (Co-like)
    const hex = assembleVoigt6x6FromProperties({
      elastic_symmetry: "hexagonal",
      c11_pa: 307e9,
      c12_pa: 165e9,
      c13_pa: 103e9,
      c33_pa: 358e9,
      c44_pa: 75.5e9,
    });
    expect(hex.ok && checkCholeskyBorn6x6(hex.matrix).ok).toBe(true);

    // 4. Trigonal 3m (YZ-LiNbO3) — C14 coupling in (0,3), (1,3), (4,5)
    const trig = assembleVoigt6x6FromProperties({
      elastic_symmetry: "trigonal_3m",
      c11_pa: 203e9,
      c12_pa: 53e9,
      c13_pa: 75e9,
      c14_pa: 9e9,
      c33_pa: 245e9,
      c44_pa: 60e9,
    });
    expect(trig.ok).toBe(true);
    if (trig.ok) {
      expect(trig.matrix[0]![3]).toBe(9e9);
      expect(trig.matrix[1]![3]).toBe(-9e9);
      expect(trig.matrix[4]![5]).toBe(9e9);
      expect(checkCholeskyBorn6x6(trig.matrix).ok).toBe(true);
    }

    // 5. Tetragonal 4/mmm — valid and failing C66 <= 0
    const tetOk = assembleVoigt6x6FromProperties({
      elastic_symmetry: "tetragonal_4mmm",
      c11_pa: 240e9,
      c12_pa: 120e9,
      c13_pa: 110e9,
      c33_pa: 280e9,
      c44_pa: 95e9,
      c66_pa: 115e9,
    });
    expect(tetOk.ok && checkCholeskyBorn6x6(tetOk.matrix).ok).toBe(true);

    const tetBadC66 = assembleVoigt6x6FromProperties({
      elastic_symmetry: "tetragonal_4mmm",
      c11_pa: 240e9,
      c12_pa: 120e9,
      c13_pa: 110e9,
      c33_pa: 280e9,
      c44_pa: 95e9,
      c66_pa: -5e9,
    });
    expect(tetBadC66.ok).toBe(true);
    if (tetBadC66.ok) {
      const res = checkCholeskyBorn6x6(tetBadC66.matrix);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.failedIndex).toBe(5);
    }

    // 6. Orthorhombic — positive diagonals & 2x2 minors, negative 3x3 determinant caught at pivot 3 (index 2)!
    const orthoBadDet = assembleVoigt6x6FromProperties({
      elastic_symmetry: "orthorhombic",
      c11_pa: 100e9,
      c22_pa: 100e9,
      c33_pa: 100e9,
      c12_pa: 80e9,
      c13_pa: 80e9,
      c23_pa: -80e9, // 2x2 minors 100^2 - 80^2 > 0, but det = 100^3 - 2*80^3 - 3*100*80^2 < 0!
      c44_pa: 50e9,
      c55_pa: 50e9,
      c66_pa: 50e9,
    });
    expect(orthoBadDet.ok).toBe(true);
    if (orthoBadDet.ok) {
      const res = checkCholeskyBorn6x6(orthoBadDet.matrix);
      expect(res.ok).toBe(false);
      if (!res.ok) expect(res.failedIndex).toBe(2);
    }

    // 7. Anisotropic Voigt-21 seeded from trigonal 3m and perturbed to fail
    const seeded21 = defaultVoigt21FromSymmetry({
      elastic_symmetry: "trigonal_3m",
      c11_pa: 203e9,
      c12_pa: 53e9,
      c13_pa: 75e9,
      c14_pa: 9e9,
      c33_pa: 245e9,
      c44_pa: 60e9,
    });
    expect(seeded21).toHaveLength(21);
    const anisoOk = assembleVoigt6x6FromProperties({
      elastic_symmetry: "anisotropic",
      voigt_21_pa: seeded21,
    });
    expect(anisoOk.ok && checkCholeskyBorn6x6(anisoOk.matrix).ok).toBe(true);

    const bad21 = [...seeded21];
    bad21[voigtUpperIndex(0, 3)] = 150e9; // huge off-diagonal breaks SPD
    const anisoBad = assembleVoigt6x6FromProperties({
      elastic_symmetry: "anisotropic",
      voigt_21_pa: bad21,
    });
    expect(anisoBad.ok).toBe(true);
    if (anisoBad.ok) {
      const res = checkCholeskyBorn6x6(anisoBad.matrix);
      expect(res.ok).toBe(false);
    }
  });

  it("constructs and verifies SO(3) crystal orientations from Miller indices and presets", () => {
    expect(analyzeCrystalRotationSo3(IDENTITY_3X3)).toMatchObject({
      valid: true,
      isIdentity: true,
      det: 1,
    });

    for (const preset of CRYSTAL_ORIENTATION_PRESETS) {
      const analysis = analyzeCrystalRotationSo3(preset.matrix);
      expect(analysis.valid).toBe(true);
      expect(analysis.detError).toBeLessThanOrEqual(SO3_TOLERANCE);
      expect(analysis.maxOrthoError).toBeLessThanOrEqual(SO3_TOLERANCE);
    }

    // (111) wafer matches Python CrystalOrientation.miller((1,-1,0), (1,1,1))
    const wafer111 = crystalRotationFromMiller([1, -1, 0], [1, 1, 1]);
    expect(wafer111.ok).toBe(true);
    if (wafer111.ok) {
      expect(wafer111.matrix[0][0]).toBeCloseTo(1 / Math.SQRT2, 12);
      expect(wafer111.matrix[0][1]).toBeCloseTo(-1 / Math.SQRT2, 12);
      expect(wafer111.matrix[1][0]).toBeCloseTo(1 / Math.sqrt(6), 12);
      expect(wafer111.matrix[1][1]).toBeCloseTo(1 / Math.sqrt(6), 12);
      expect(wafer111.matrix[1][2]).toBeCloseTo(-2 / Math.sqrt(6), 12);
      expect(wafer111.matrix[2][0]).toBeCloseTo(1 / Math.sqrt(3), 12);
    }

    // Rejects non-orthogonal Miller vectors
    expect(crystalRotationFromMiller([1, 0, 0], [1, 1, 0]).ok).toBe(false);

    // Rejects improper reflection det = -1 and orthogonality error > 1e-12
    const reflection = [
      [-1, 0, 0],
      [0, 1, 0],
      [0, 0, 1],
    ];
    expect(analyzeCrystalRotationSo3(reflection)).toMatchObject({
      valid: false,
      det: -1,
    });

    const noisy = [
      [0.7071, 0.7071, 0],
      [-0.7071, 0.7071, 0],
      [0, 0, 1],
    ];
    expect(analyzeCrystalRotationSo3(noisy).valid).toBe(false);
    const snapped = orthonormalizeRotationSo3(noisy);
    expect(snapped.ok).toBe(true);
    if (snapped.ok) {
      expect(analyzeCrystalRotationSo3(snapped.matrix).valid).toBe(true);
    }
  });

  it("validates Voigt-21 viscosity PSD via cyclic Jacobi, Akhiezer from_fQ, and Rayleigh from_Q_window", () => {
    // Zero viscosity is PSD
    expect(validateVoigt21Psd(new Array<number>(21).fill(0))).toEqual({
      ok: true,
      minEigenvalue: 0,
      frobeniusNorm: 0,
    });

    // Akhiezer congruence D C_V D on YIG cubic stiffness
    const yig = assembleVoigt6x6FromProperties({
      elastic_symmetry: "cubic",
      c11_pa: 269e9,
      c12_pa: 107.7e9,
      c44_pa: 76.4e9,
    });
    expect(yig.ok).toBe(true);
    if (yig.ok) {
      const fqL = 1.0e13;
      const fqT = 2.0e13;
      const resolved = resolveKelvinVoigtFromFQ(yig.matrix, fqL, fqT);
      expect(resolved.ok).toBe(true);
      if (resolved.ok) {
        expect(resolved.viscosityVoigtPaS[0]).toBeCloseTo(269e9 / (2 * Math.PI * fqL), 10);
        expect(resolved.viscosityVoigtPaS[15]).toBeCloseTo(76.4e9 / (2 * Math.PI * fqT), 10);
        const psd = validateVoigt21Psd(resolved.viscosityVoigtPaS);
        expect(psd.ok).toBe(true);
        if (psd.ok) expect(psd.minEigenvalue).toBeGreaterThan(0);
      }
    }

    // Non-PSD viscosity matrix with positive diagonals but off-diagonal > diagonal fails Jacobi PSD
    const nonPsd = new Array<number>(21).fill(0);
    for (const d of VOIGT21_DIAGONAL_INDICES) nonPsd[d] = 1.0;
    nonPsd[voigtUpperIndex(0, 1)] = 1.5; // eigenvalues 2.5 and -0.5
    const badPsd = validateVoigt21Psd(nonPsd);
    expect(badPsd.ok).toBe(false);
    if (!badPsd.ok) expect(badPsd.minEigenvalue).toBeCloseTo(-0.5, 10);

    // Rayleigh from Q window matches exact formula
    const ray = computeRayleighFromQWindow(1e9, 5e9, 1000);
    expect(ray.ok).toBe(true);
    if (ray.ok) {
      const w1 = 2 * Math.PI * 1e9;
      const w2 = 2 * Math.PI * 5e9;
      expect(ray.alphaRPerS).toBeCloseTo((w1 * w2) / (1000 * (w1 + w2)), 6);
      expect(ray.betaRS).toBeCloseTo(1 / (1000 * (w1 + w2)), 20);
    }
    expect(computeRayleighFromQWindow(0, 5e9, 1000).ok).toBe(false);
  });

  it("computes effective Voigt Poisson ratio and detects near-incompressible Taylor-Hood threshold nu_eff >= 0.499", () => {
    expect(NEAR_INCOMPRESSIBLE_POISSON_THRESHOLD).toBe(0.499);

    for (const nuTarget of [0.25, 0.4985, 0.499, 0.4999, 0.49999]) {
      const iso = assembleVoigt6x6FromProperties({
        elastic_symmetry: "isotropic",
        youngs_modulus_pa: 3e6,
        poissons_ratio: nuTarget,
      });
      expect(iso.ok).toBe(true);
      if (iso.ok) {
        const nuEff = computeEffectiveVoigtPoissonRatio(iso.matrix);
        expect(nuEff).not.toBeNull();
        expect(nuEff!).toBeCloseTo(nuTarget, 8);
        expect(isNearIncompressiblePoisson(nuEff)).toBe(nuTarget >= 0.499);
      }
    }

    const yig = assembleVoigt6x6FromProperties({
      elastic_symmetry: "cubic",
      c11_pa: 269e9,
      c12_pa: 107.7e9,
      c44_pa: 76.4e9,
    });
    expect(yig.ok).toBe(true);
    if (yig.ok) {
      const nuYig = computeEffectiveVoigtPoissonRatio(yig.matrix);
      expect(nuYig).not.toBeNull();
      expect(nuYig!).toBeGreaterThan(0.25);
      expect(nuYig!).toBeLessThan(0.35);
      expect(isNearIncompressiblePoisson(nuYig)).toBe(false);
    }
  });

  it("normalizes and validates Nanson surface normal shape_normal with zero-vector rejection and PlaneStress2D out-of-plane check", () => {
    expect(DEFAULT_SHAPE_NORMAL).toEqual([0, 0, 1]);

    const norm = normalizeShapeNormal([0, 3, 4]);
    expect(norm.ok).toBe(true);
    if (norm.ok) {
      expect(norm.norm).toBeCloseTo(5, 12);
      expect(norm.unit[0]).toBeCloseTo(0, 12);
      expect(norm.unit[1]).toBeCloseTo(0.6, 12);
      expect(norm.unit[2]).toBeCloseTo(0.8, 12);
    }

    const zero = normalizeShapeNormal([0, 0, 0]);
    expect(zero.ok).toBe(false);
    expect(validateShapeNormal([0, 0, 0], true)).toMatch(/non-zero/i);
    expect(validateShapeNormal([0, 0, 0], false)).toBeNull();
    expect(validateShapeNormal([1e-14, 0, 0], true)).toMatch(/non-zero/i);
    expect(validateShapeNormal([Number.NaN, 0, 1], false)).toMatch(/finite/i);

    expect(hasOutOfPlaneShapeNormalComponent([0, 0, 1])).toBe(true);
    expect(hasOutOfPlaneShapeNormalComponent([1, 0, 0])).toBe(false);
    expect(hasOutOfPlaneShapeNormalComponent([1, 1, 0])).toBe(false);
  });

  it("normalizes and validates v2.2 finite-strain Green-Lagrange kinematics and Neo-Hookean compatibility", () => {
    expect(normalizeElasticKinematics(undefined)).toBe("small_strain");
    expect(normalizeElasticKinematics("green_lagrange")).toBe("green_lagrange");
    expect(normalizeFiniteStrainConstitutiveModel(undefined)).toBe("saint_venant_kirchhoff");
    expect(normalizeFiniteStrainConstitutiveModel("neo_hookean")).toBe("neo_hookean");

    expect(
      validateFiniteStrainElasticityCompatibility("small_strain", "saint_venant_kirchhoff", "cubic"),
    ).toBeNull();
    expect(
      validateFiniteStrainElasticityCompatibility(
        "green_lagrange",
        "saint_venant_kirchhoff",
        "anisotropic",
      ),
    ).toBeNull();
    expect(
      validateFiniteStrainElasticityCompatibility("green_lagrange", "neo_hookean", "isotropic"),
    ).toBeNull();

    // Fail-closed: Neo-Hookean requires green_lagrange AND isotropic symmetry
    expect(
      validateFiniteStrainElasticityCompatibility("small_strain", "neo_hookean", "isotropic"),
    ).toMatch(/green–lagrange/i);
    expect(
      validateFiniteStrainElasticityCompatibility("green_lagrange", "neo_hookean", "cubic"),
    ).toMatch(/isotropic/i);
    expect(
      validateFiniteStrainElasticityCompatibility("green_lagrange", "neo_hookean", "trigonal_3m"),
    ).toMatch(/isotropic/i);
  });
});
