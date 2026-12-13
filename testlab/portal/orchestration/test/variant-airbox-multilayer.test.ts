import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";
import type { FemAirboxConfig } from "@testlab/contracts";
import {
  computeCoupledAirboxSweepParams,
  generateVariantScript,
  getPlannerCapabilityMatrix,
} from "../dist/study-codegen.js";

function assertValidPythonSyntax(code: string, label: string): void {
  execFileSync(
    "python3",
    ["-c", "import ast, sys\nsrc = sys.stdin.read()\ncompile(ast.parse(src), sys.argv[1], 'exec')", label],
    { input: code, encoding: "utf8" },
  );
  assert.ok(code.length > 0, `${label} should not be empty`);
}

test("scales FEM airbox radius with beta 1/2 for robin and 2/3 for dirichlet without h_air floor", () => {
  const base = { mode: "manual" as const, h_min_nm: 4.0, h_max_nm: 24.0, padding_factor: 3.0 };
  const robinS4 = computeCoupledAirboxSweepParams(base, 4.0, "robin");
  assert.ok(Math.abs(robinS4.hBodyM - 1.0e-9) < 1e-18);
  assert.ok(Math.abs(robinS4.hAirM - 6.0e-9) < 1e-18);
  assert.ok(Math.abs(robinS4.paddingFactor - 3.0 * Math.pow(4.0, 0.5)) < 1e-12); // 6.0

  const dirichletS8 = computeCoupledAirboxSweepParams(base, 8.0, "dirichlet");
  assert.ok(Math.abs(dirichletS8.paddingFactor - 3.0 * Math.pow(8.0, 2 / 3)) < 1e-12); // 12.0
});

test("accepts canonical FemAirboxConfig spelling (hmin_nm, hmax_nm, poisson_robin, poisson_dirichlet) without casts", () => {
  const robinCfg: FemAirboxConfig = {
    mode: "manual",
    padding_factor: 3.0,
    boundary: "poisson_robin",
    hmax_nm: 24.0,
    hmin_nm: 4.0,
    growth_rate: 1.35,
  };
  const robinRes = computeCoupledAirboxSweepParams(robinCfg, 4.0, robinCfg.boundary);
  assert.ok(Math.abs(robinRes.hBodyM - 1.0e-9) < 1e-18);
  assert.ok(Math.abs(robinRes.hAirM - 6.0e-9) < 1e-18);
  assert.ok(Math.abs(robinRes.paddingFactor - 6.0) < 1e-12);

  const dirichletCfg: FemAirboxConfig = {
    ...robinCfg,
    boundary: "poisson_dirichlet",
  };
  const dirichletRes = computeCoupledAirboxSweepParams(dirichletCfg, 8.0);
  assert.ok(Math.abs(dirichletRes.hBodyM - 0.5e-9) < 1e-18);
  assert.ok(Math.abs(dirichletRes.hAirM - 3.0e-9) < 1e-18);
  assert.ok(Math.abs(dirichletRes.paddingFactor - 12.0) < 1e-12);
});

test("supports fdm_multilayer legality and rewrites relaxation algorithm in variant script", () => {
  const matrix = getPlannerCapabilityMatrix();
  const mlCpu64 = matrix.find(
    (c) => c.discretization === "fdm_multilayer" && c.device === "cpu" && c.precision === "double",
  );
  const mlCpu32 = matrix.find(
    (c) => c.discretization === "fdm_multilayer" && c.device === "cpu" && c.precision === "single",
  );
  const mlGpu64 = matrix.find(
    (c) => c.discretization === "fdm_multilayer" && c.device === "gpu" && c.precision === "double",
  );
  const mlGpu32 = matrix.find(
    (c) => c.discretization === "fdm_multilayer" && c.device === "gpu" && c.precision === "single",
  );
  assert.equal(mlCpu64?.supported, true);
  assert.equal(mlCpu32?.supported, false);
  assert.equal(mlGpu64?.supported, true);
  assert.equal(mlGpu32?.supported, true);

  const basePy = `import fullmag as fm\nstudy = fm.study("s")\nstudy.relax()\n`;
  const out = generateVariantScript(basePy, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "poisson_robin",
    relaxation: "nonlinear_cg",
  });
  assert.match(out, /nonlinear_cg/);
});

test("rewrites add_relax, fm.relax, and relax_stage across all four relaxation algorithms and strips LLG-only kwargs for direct minimizers", () => {
  const multistagePy = [
    "import fullmag as fm",
    'study = fm.study("relax_rewrite")',
    'study.engine("fdm")',
    'study.device("cpu", precision="double")',
    'study.mode("strict")',
    'film = study.geometry(fm.Box(40e-9, 40e-9, 4e-9), name="film")',
    "film.Ms = 800e3",
    "film.Aex = 13e-12",
    "film.m = fm.texture.uniform(1.0, 0.2, 0.1)",
    "study.exchange()",
    "study.demag()",
    'study.stages.add_relax(stage_id="relax_1", algorithm="llg_overdamped", solver="rk23", dt_min=1e-15, dt_max=1e-11, max_err=1e-5, max_steps=4000, tolT=1e-6)',
    'fm.relax(algorithm="llg_overdamped", dt=1e-13, tolT=1e-5)',
    's2 = fm.relax_stage(algorithm="projected_gradient_bb", tolT=1e-6)',
  ].join("\n");

  const tpiOut = generateVariantScript(multistagePy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
    relaxation: "tangent_plane_implicit",
  });
  assert.match(tpiOut, /study\.stages\.add_relax\([^)]*algorithm="tangent_plane_implicit"/);
  assert.doesNotMatch(tpiOut, /dt_min=1e-15/);
  assert.match(tpiOut, /fm\.relax\([^)]*algorithm="tangent_plane_implicit"/);
  assert.doesNotMatch(tpiOut, /dt=1e-13/);
  assert.match(tpiOut, /fm\.relax_stage\([^)]*algorithm="tangent_plane_implicit"/);

  const overdampedOut = generateVariantScript(tpiOut, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
    relaxation: "llg_overdamped",
  });
  assert.match(overdampedOut, /study\.stages\.add_relax\([^)]*algorithm="llg_overdamped"/);
  assert.match(overdampedOut, /study\.stages\.add_relax\([^)]*dt_min=/);
  assert.match(overdampedOut, /fm\.relax\([^)]*algorithm="llg_overdamped"/);
});

test("applies coupled airbox scaling across Box, Cylinder, Sphere, and Ellipsoid spatial sweeps without 30 nm floor and preserves prism6/tet4 thin-film layers", () => {
  const shapes: ReadonlyArray<{
    readonly name: string;
    readonly expr: string;
    readonly expectedSizeAtS4Robin: string;
  }> = [
    {
      name: "box",
      expr: "fm.Box(40.0e-9, 40.0e-9, 40.0e-9)",
      expectedSizeAtS4Robin: "size=(2.4e-7, 2.4e-7, 2.4e-7)",
    },
    {
      name: "cylinder",
      expr: "fm.Cylinder(20.0e-9, 40.0e-9)",
      expectedSizeAtS4Robin: "size=(2.4e-7, 2.4e-7, 2.4e-7)",
    },
    {
      name: "sphere",
      expr: "fm.Sphere(20.0e-9)",
      expectedSizeAtS4Robin: "size=(2.4e-7, 2.4e-7, 2.4e-7)",
    },
    {
      name: "ellipsoid",
      expr: "fm.Ellipsoid(20.0e-9, 15.0e-9, 10.0e-9)",
      expectedSizeAtS4Robin: "size=(2.4e-7, 1.8e-7, 1.2e-7)",
    },
  ];

  for (const shape of shapes) {
    const baseStudy = [
      "import fullmag as fm",
      `study = fm.study("sweep_${shape.name}")`,
      'study.engine("fdm")',
      'study.device("cpu", precision="double")',
      'study.mode("strict")',
      "study.cell(4.0e-9, 4.0e-9, 4.0e-9)",
      `body = study.geometry(${shape.expr}, name="body")`,
      "body.Ms = 800.0e3",
      "body.Aex = 13.0e-12",
      "body.m = fm.texture.uniform(1.0, 0.0, 0.0)",
      "study.exchange()",
      "study.demag()",
      'study.stages.add_relax(stage_id="relax_1", algorithm="projected_gradient_bb", tolT=1.0e-6)',
    ].join("\n");

    // Spatial sweep nx=40 on 40 nm extent -> h_k = 1.0 nm, s_k = 4.0 nm / 1.0 nm = 4.0.
    // Even though 0.25 * min(airboxDims) = 0.25 * 240 nm = 60 nm (and at s=1 was 30 nm),
    // h_air MUST refine to 24 nm / 4 = 6.0e-9 without any 30 nm / 0.25*span floor!
    const femRobinS4 = generateVariantScript(baseStudy, {
      engine: "fullmag",
      discretization: "fem",
      device: "cpu",
      precision: "double",
      fem_demag: "poisson_robin",
      fem_airbox: {
        mode: "manual",
        padding_factor: 3.0,
        boundary: "poisson_robin",
        hmax_nm: 24.0,
        hmin_nm: 4.0,
        growth_rate: 1.35,
      },
      sweep_param_name: "nx",
      sweep_param_value: "40",
      sweep_param_numeric: 40,
      sweep_param_unit: "cells",
    });

    assert.match(femRobinS4, new RegExp(shape.expectedSizeAtS4Robin.replace(/[().,]/g, "\\$&")), `expected scaled airbox extent for ${shape.name}`);
    assert.match(femRobinS4, /study\.universe\.mesh\(\s*maximum_element_size=6e-9,/m, `expected h_air=6e-9 without 30 nm floor for ${shape.name}`);
    assert.match(femRobinS4, /body\.mesh\(\s*minimum_element_size=1e-9,\s*maximum_element_size=1e-9,/m, `expected h_body=1e-9 for ${shape.name}`);

    // FDM 3D spatial sweep scales (hx, hy, hz) isotropically in 3D
    const fdmS4 = generateVariantScript(baseStudy, {
      engine: "fullmag",
      discretization: "fdm",
      device: "cpu",
      precision: "double",
      sweep_param_name: "nx",
      sweep_param_value: "40",
      sweep_param_numeric: 40,
      sweep_param_unit: "cells",
    });
    assert.match(fdmS4, /study\.cell\(1e-9, 1e-9, 1e-9\)/, `expected isotropic 3D cell scaling for ${shape.name}`);
  }

  // Verify thin-film prism6 (topology="prismatic") and tet4 (topology="tetrahedral") layer preservation under spatial sweep
  const prism6ThinFilm = [
    "import fullmag as fm",
    'study = fm.study("thin_prism6")',
    'study.engine("fem")',
    'study.device("gpu", precision="double")',
    'study.mode("strict")',
    "study.cell(4.0e-9, 4.0e-9, 2.0e-9)",
    'disk = study.geometry(fm.Cylinder(40.0e-9, 2.0e-9), name="disk")',
    "disk.Ms = 800.0e3",
    "disk.Aex = 13.0e-12",
    "disk.m = fm.texture.uniform(1.0, 0.0, 0.0)",
    "disk.mesh.thin_film(",
    "    minimum_element_size=4.0e-9,",
    "    maximum_element_size=4.0e-9,",
    "    layers=2,",
    "    order=1,",
    '    topology="prismatic",',
    "    exact_layers=True,",
    '    transition="pyramid_to_tetrahedra",',
    ")",
    "study.exchange()",
    'study.demag(realization="poisson_dirichlet")',
    'study.stages.add_relax(stage_id="relax_1", algorithm="projected_gradient_bb", tolT=1.0e-6)',
  ].join("\n");

  const sweptPrism6 = generateVariantScript(prism6ThinFilm, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_dirichlet",
    fem_airbox: {
      mode: "manual",
      padding_factor: 3.0,
      boundary: "poisson_dirichlet",
      hmax_nm: 24.0,
      hmin_nm: 4.0,
      growth_rate: 1.35,
    },
    sweep_param_name: "h",
    sweep_param_value: "0.5 nm",
    sweep_param_numeric: 0.5,
    sweep_param_unit: "nm",
  });
  // s_k = 4.0 nm / 0.5 nm = 8.0 -> dirichlet padding = 3.0 * 8^(2/3) = 12.0, h_air = 24 / 8 = 3e-9, h_body = 0.5e-9 = 5e-10
  assert.match(sweptPrism6, /disk\.mesh\.thin_film\(/);
  assert.match(sweptPrism6, /topology="prismatic"/);
  assert.match(sweptPrism6, /layers=2/);
  assert.match(sweptPrism6, /exact_layers=True/);
  assert.match(sweptPrism6, /transition="pyramid_to_tetrahedra"/);
  assert.match(sweptPrism6, /minimum_element_size=5e-10/);
  assert.match(sweptPrism6, /maximum_element_size=5e-10/);
  assert.match(sweptPrism6, /study\.universe\.mesh\(\s*maximum_element_size=3e-9,/m);
  // Cylinder(40 nm, 2 nm) -> diameter 80 nm; at pad = 12 -> 80e-9 * 12 = 9.6e-7
  assert.match(sweptPrism6, /size=\(9\.6e-7, 9\.6e-7,/);
});

test("emits canonical multilayer_convolution configuration for fdm_multilayer and round-trips back to fdm", () => {
  const basePy = [
    "import fullmag as fm",
    'study = fm.study("ml_test")',
    'study.engine("fdm")',
    'study.device("cpu", precision="double")',
    'study.mode("strict")',
    "study.cell(4.0e-9, 4.0e-9, 1.0e-9)",
    'layer1 = study.geometry(fm.Box(80.0e-9, 80.0e-9, 1.0e-9), name="layer1")',
    "layer1.Ms = 800.0e3",
    "layer1.Aex = 13.0e-12",
    "layer1.m = fm.texture.uniform(1.0, 0.0, 0.0)",
    "study.exchange()",
    "study.demag()",
    'study.stages.add_run(1.0e-11, stage_id="s1")',
  ].join("\n");

  const mlPy = generateVariantScript(basePy, {
    engine: "fullmag",
    discretization: "fdm_multilayer",
    device: "gpu",
    precision: "single",
  });
  assert.match(mlPy, /study\.engine\("fdm"\)/);
  assert.match(mlPy, /study\.device\("gpu", precision="single"\)/);
  assert.match(mlPy, /study\.fdm\(.*strategy="multilayer_convolution"/);
  assert.doesNotMatch(mlPy, /^\s*study\.cell\(/m);

  const backToFdm = generateVariantScript(mlPy, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
  });
  assert.match(backToFdm, /study\.cell\(4(?:\.0)?e-9, 4(?:\.0)?e-9, 1(?:\.0)?e-9\)/);
  assert.doesNotMatch(backToFdm, /multilayer_convolution/);
});

test("rewrites multiline relax and thin_film calls with inline and standalone comments into valid Python without duplicate kwargs", () => {
  const commentedPy = [
    "import fullmag as fm",
    'study = fm.study("commented_calls")',
    'study.engine("fem")',
    'study.device("cpu", precision="double")',
    'study.mode("strict")',
    "study.cell(4.0e-9, 4.0e-9, 2.0e-9)",
    'disk = study.geometry(fm.Cylinder(40.0e-9, 2.0e-9), name="disk")',
    'disk.add_region("center_patch", fm.Box(10.0e-9, 10.0e-9, 2.0e-9))',
    "disk.Ms = 800.0e3",
    "disk.Aex = 13.0e-12",
    "disk.m = fm.texture.uniform(1.0, 0.0, 0.0)",
    "disk.mesh.thin_film(",
    "    minimum_element_size=4.0e-9,  # base hmin",
    "    maximum_element_size=4.0e-9,  # base hmax",
    "    # preserve authored two-layer prism6 stack",
    "    layers=2,  # vertical layers",
    "    order=1,",
    '    topology="prismatic",  # wedge elements',
    "    exact_layers=True,",
    '    transition="pyramid_to_tetrahedra"  # trailing comment without comma',
    ")",
    "study.exchange()",
    'study.demag(realization="poisson_robin")',
    "study.stages.add_relax(",
    '    stage_id="relax_1",  # stage identifier',
    "    tolA=1e-6,  # torque tolerance (max_dm_dt)",
    "    max_steps=100_000,  # step limit",
    '    algorithm="llg_overdamped",  # relaxation algorithm',
    "    # MuMax's relax() uses an internal overdamped controller",
    "    relax_alpha=1.0,",
    "    dt_min=1e-16,  # adaptive min dt",
    "    dt_max=1e-11,",
    "    max_err=1e-5  # trailing comment without comma",
    ")",
    "study.stages.add_relax(",
    '    stage_id="relax_2",',
    '    algorithm="projected_gradient_bb",',
    "    tolT=1e-6  # stop tolerance without comma before closing paren",
    ")",
  ].join("\n");

  const ncgFem = generateVariantScript(commentedPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: {
      mode: "manual",
      padding_factor: 3.0,
      boundary: "poisson_robin",
      hmax_nm: 24.0,
      hmin_nm: 4.0,
      growth_rate: 1.35,
    },
    relaxation: "nonlinear_cg",
    sweep_param_name: "h",
    sweep_param_value: "1.0 nm",
    sweep_param_numeric: 1.0,
    sweep_param_unit: "nm",
  });

  assertValidPythonSyntax(ncgFem, "ncgFem");
  assert.equal((ncgFem.match(/\balgorithm\s*=/g) ?? []).length, 2);
  assert.doesNotMatch(ncgFem, /llg_overdamped/);
  assert.doesNotMatch(ncgFem, /relax_alpha\s*=/);
  assert.doesNotMatch(ncgFem, /dt_min\s*=/);
  assert.equal((ncgFem.match(/\blayers\s*=/g) ?? []).length, 1);
  assert.match(ncgFem, /layers=2/);
  assert.equal((ncgFem.match(/\btopology\s*=/g) ?? []).length, 1);
  assert.match(ncgFem, /topology="prismatic"/);
  // Airbox sized from disk Cylinder(40 nm, 2 nm) -> diameter 80 nm * (3 * sqrt(4)) = 480 nm (4.8e-7), not sub-region 10 nm Box!
  assert.match(ncgFem, /size=\(4\.8e-7, 4\.8e-7,/);

  const llgFdm = generateVariantScript(commentedPy, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
    relaxation: "llg_overdamped",
  });
  assertValidPythonSyntax(llgFdm, "llgFdm");
  assert.equal((llgFdm.match(/\balgorithm\s*=/g) ?? []).length, 2);
  assert.doesNotMatch(llgFdm, /projected_gradient_bb/);
});

test("handles multi-body 2-layer fdm_multilayer <-> fem <-> fdm round-trips and per-layer cell_size scaling", () => {
  const twoLayerMultilayerPy = [
    "import fullmag as fm",
    'study = fm.study("bimeron_film_upper_cylinder_relax")',
    'study.engine("fdm")',
    'study.device("gpu", precision="double")',
    'study.mode("strict")',
    "study.universe(",
    '    mode="manual",',
    "    size=(600e-9, 600e-9, 65e-9),",
    "    center=(0.0, 0.0, 27.5e-9),",
    "    padding=(0.0, 0.0, 0.0),",
    ")",
    "film = study.geometry(",
    '    fm.Box(size=(600e-9, 600e-9, 10e-9)), name="bimeron_film", object_id="bimeron-film"',
    ")",
    "film.Ms = 580000.0",
    "film.Aex = 15e-12",
    "film.mesh(cell_size=(4.0e-9, 4.0e-9, 2.5e-9))",
    "film.m = fm.texture.uniform(0.0, 0.0, 1.0)",
    "cylinder = study.geometry(",
    "    fm.Cylinder(radius=50e-9, height=30e-9).translate((0, 0, 25e-9)),",
    '    name="upper_cylinder", object_id="upper-cylinder",',
    ")",
    "cylinder.Ms = 1.3e6",
    "cylinder.Aex = 10e-12",
    "cylinder.mesh(cell_size=(4.0e-9, 4.0e-9, 2.5e-9))",
    "cylinder.m = fm.texture.uniform(-1.0, 0.0, 0.0)",
    "study.fdm(",
    "    default_cell=(4.0e-9, 4.0e-9, 2.5e-9),",
    "    demag=fm.FDMDemag(",
    '        strategy="multilayer_convolution",',
    '        mode="three_d",',
    "        common_cell_size=(4.0e-9, 4.0e-9, 2.5e-9),",
    "    ),",
    ")",
    "study.exchange()",
    "study.demag()",
    'study.stages.add_relax(stage_id="joint_relax", algorithm="projected_gradient_bb", tolT=1e-5)',
  ].join("\n");

  // 1. fdm_multilayer preserves per-layer cell_size on both film and cylinder and scales on spatial sweep
  const mlSwept = generateVariantScript(twoLayerMultilayerPy, {
    engine: "fullmag",
    discretization: "fdm_multilayer",
    device: "gpu",
    precision: "double",
    sweep_param_name: "s_k",
    sweep_param_value: "2",
    sweep_param_numeric: 2,
  });
  assertValidPythonSyntax(mlSwept, "mlSwept");
  assert.match(mlSwept, /film\.mesh\(cell_size=\(2e-9, 2e-9, 1\.25e-9\)\)/);
  assert.match(mlSwept, /cylinder\.mesh\(cell_size=\(2e-9, 2e-9, 1\.25e-9\)\)/);
  assert.match(mlSwept, /default_cell=\(2e-9, 2e-9, 1\.25e-9\)/);
  assert.match(mlSwept, /common_cell_size=\(2e-9, 2e-9, 1\.25e-9\)/);

  // 2. fdm_multilayer -> fem (manual airbox) strips cell_size on BOTH bodies and emits FEM mesh on BOTH bodies
  const femManual = generateVariantScript(twoLayerMultilayerPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "cpu",
    precision: "double",
    fem_demag: "poisson_robin",
    fem_airbox: {
      mode: "manual",
      padding_factor: 3.0,
      boundary: "poisson_robin",
      hmax_nm: 24.0,
      hmin_nm: 4.0,
      growth_rate: 1.35,
    },
  });
  assertValidPythonSyntax(femManual, "femManual");
  assert.doesNotMatch(femManual, /cell_size\s*=/);
  assert.match(femManual, /film\.mesh(?:\.thin_film)?\([\s\S]*?maximum_element_size=/);
  assert.match(femManual, /cylinder\.mesh\([\s\S]*?maximum_element_size=/);

  // 3. fem -> fdm_multilayer strips FEM mesh directives from BOTH film AND cylinder
  const backToMl = generateVariantScript(femManual, {
    engine: "fullmag",
    discretization: "fdm_multilayer",
    device: "gpu",
    precision: "single",
  });
  assertValidPythonSyntax(backToMl, "backToMl");
  assert.doesNotMatch(backToMl, /maximum_element_size\s*=/);
  assert.doesNotMatch(backToMl, /minimum_element_size\s*=/);
  assert.doesNotMatch(backToMl, /\.mesh\.thin_film\s*\(/);
  assert.doesNotMatch(backToMl, /\.mesh\.optimize\s*\(/);
  assert.match(backToMl, /study\.fdm\(.*strategy="multilayer_convolution"/);

  // 4. fdm_multilayer (with per-layer cell_size) -> single-grid fdm strips per-layer cell_size on all bodies
  const singleGridFdm = generateVariantScript(twoLayerMultilayerPy, {
    engine: "fullmag",
    discretization: "fdm",
    device: "cpu",
    precision: "double",
  });
  assertValidPythonSyntax(singleGridFdm, "singleGridFdm");
  assert.doesNotMatch(singleGridFdm, /cell_size\s*=/);
  assert.doesNotMatch(singleGridFdm, /multilayer_convolution/);
  assert.match(singleGridFdm, /study\.cell\(/);

  // 5. fdm_multilayer -> fem (automesh mode) applies mesh + mesh.auto(True) across BOTH film and cylinder
  const femAuto = generateVariantScript(twoLayerMultilayerPy, {
    engine: "fullmag",
    discretization: "fem",
    device: "gpu",
    precision: "double",
    fem_demag: "poisson_robin",
  });
  assertValidPythonSyntax(femAuto, "femAuto");
  assert.doesNotMatch(femAuto, /cell_size\s*=/);
  assert.match(femAuto, /film\.mesh\.auto\(True\)/);
  assert.match(femAuto, /cylinder\.mesh\.auto\(True\)/);

  // 6. Symbolic CELL tuple constant (`CELL = (2.5 * NM, ...)`, `study.cell(*CELL)`, `film.mesh(cell_size=CELL)`, `**relax_kwargs`)
  const symbolicCellPy = [
    "import fullmag as fm",
    "NM = 1e-9",
    "CELL = (2.5 * NM, 2.5 * NM, 2.5 * NM)",
    'relax_kwargs = {"solver": "rk45", "dt": "auto", "dt_min": 1e-16, "dt_max": 1e-11}',
    'study = fm.study("symbolic_bimeron")',
    'study.engine("fdm")',
    'study.device("gpu", precision="double")',
    'study.mode("strict")',
    "study.cell(*CELL)",
    'film = study.geometry(fm.Box(size=(600 * NM, 600 * NM, 10 * NM)), name="film")',
    "film.Ms = 580000.0",
    "film.mesh(cell_size=CELL)",
    "film.m = fm.texture.uniform(0.0, 0.0, 1.0)",
    'cylinder = study.geometry(fm.Cylinder(radius=50 * NM, height=30 * NM).translate((0, 0, 25 * NM)), name="cyl")',
    "cylinder.Ms = 1.3e6",
    "cylinder.mesh(cell_size=CELL)",
    "cylinder.m = fm.texture.uniform(-1.0, 0.0, 0.0)",
    'study.fdm(default_cell=CELL, demag=fm.FDMDemag(strategy="multilayer_convolution", common_cell_size=CELL))',
    "study.demag()",
    "study.stages.add_relax(",
    '    stage_id="relax",',
    '    algorithm="llg_overdamped",',
    "    # comment before relax_alpha and **relax_kwargs",
    "    relax_alpha=1.0,",
    "    **relax_kwargs,",
    ")",
  ].join("\n");

  const symbolicBb = generateVariantScript(symbolicCellPy, {
    engine: "fullmag",
    discretization: "fdm_multilayer",
    device: "gpu",
    precision: "double",
    relaxation: "projected_gradient_bb",
    sweep_param_name: "s_k",
    sweep_param_value: "2",
    sweep_param_numeric: 2,
  });
  assertValidPythonSyntax(symbolicBb, "symbolicBb");
  assert.match(symbolicBb, /film\.mesh\(cell_size=\(1\.25e-9, 1\.25e-9, 1\.25e-9\)\)/);
  assert.match(symbolicBb, /cylinder\.mesh\(cell_size=\(1\.25e-9, 1\.25e-9, 1\.25e-9\)\)/);
  assert.match(symbolicBb, /default_cell=\(1\.25e-9, 1\.25e-9, 1\.25e-9\)/);
  assert.match(symbolicBb, /common_cell_size=\(1\.25e-9, 1\.25e-9, 1\.25e-9\)/);
  assert.doesNotMatch(symbolicBb, /relax_alpha/);
  assert.doesNotMatch(symbolicBb, /\*\*relax_kwargs/);
});
