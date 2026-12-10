import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import {
  buildSafeFinalStateEpilogue,
  findFinalMagnetizationOvf,
  Mumax3OracleAdapter,
  parseExpectOutputs,
  parseFmvScalarOutputs,
  parseMumax3TableTxt,
  parseOvf2Buffer,
} from "../dist/index.js";

function buildOvf2BinaryBuffer(params: {
  nodes: [number, number, number];
  steps: [number, number, number];
  vectors: ReadonlyArray<[number, number, number]>;
  bytesPerFloat: 4 | 8;
  bigEndian?: boolean;
  corruptMagic?: boolean;
  truncateBytes?: number;
}): Buffer {
  const [nx, ny, nz] = params.nodes;
  const [dx, dy, dz] = params.steps;
  const header = [
    "# OOMMF OVF 2.0",
    "# Segment count: 1",
    "# Begin: Segment",
    "# Begin: Header",
    "# Title: m",
    "# meshtype: rectangular",
    "# meshunit: m",
    "# xmin: 0",
    "# ymin: 0",
    "# zmin: 0",
    `# xmax: ${nx * dx}`,
    `# ymax: ${ny * dy}`,
    `# zmax: ${nz * dz}`,
    "# valuedim: 3",
    "# valuelabels: m_x m_y m_z",
    "# valueunits: 1 1 1",
    `# xnodes: ${nx}`,
    `# ynodes: ${ny}`,
    `# znodes: ${nz}`,
    `# xstepsize: ${dx}`,
    `# ystepsize: ${dy}`,
    `# zstepsize: ${dz}`,
    "# End: Header",
    `# Begin: Data Binary ${params.bytesPerFloat}`,
    "",
  ].join("\n");
  const headerBuf = Buffer.from(header, "ascii");
  const totalFloats = 1 + params.vectors.length * 3;
  const dataBuf = Buffer.alloc(totalFloats * params.bytesPerFloat);
  const be = Boolean(params.bigEndian);
  const writeVal = (offset: number, val: number) => {
    if (params.bytesPerFloat === 4) {
      if (be) dataBuf.writeFloatBE(val, offset);
      else dataBuf.writeFloatLE(val, offset);
    } else {
      if (be) dataBuf.writeDoubleBE(val, offset);
      else dataBuf.writeDoubleLE(val, offset);
    }
  };
  const magic = params.corruptMagic
    ? 999999.0
    : params.bytesPerFloat === 4
      ? 1234567.0
      : 123456789012345.0;
  writeVal(0, magic);
  let pos = params.bytesPerFloat;
  for (const [vx, vy, vz] of params.vectors) {
    writeVal(pos, vx);
    pos += params.bytesPerFloat;
    writeVal(pos, vy);
    pos += params.bytesPerFloat;
    writeVal(pos, vz);
    pos += params.bytesPerFloat;
  }
  const trailer = Buffer.from(`\n# End: Data Binary ${params.bytesPerFloat}\n# End: Segment\n`, "ascii");
  const full = Buffer.concat([headerBuf, dataBuf, trailer]);
  if (params.truncateBytes && params.truncateBytes > 0) {
    return full.subarray(0, headerBuf.length + dataBuf.length - params.truncateBytes);
  }
  return full;
}

test("MuMax3 expectation output keeps named checks separate from physical final channels", () => {
  const oracle = parseExpectOutputs([
    "//mx : 2e-18 OK",
    "//mx_final : 229 OK",
    "//Relative energy non-conservation: : 0.01 OK",
    "//Relative energy non-conservation: : have: +Inf want: -2.0 ± 0.1",
    "//<m>[0] : 0.3 OK",
    "//expect dE0/dE1 : 5e-7 (want 0 +/- 1e-6): OK",
  ].join("\n"));
  assert.equal(oracle.checks.length, 6);
  assert.equal(oracle.checks[2]!.label, "MuMax3 expect(Relative energy non-conservation:)");
  assert.equal(oracle.checks[3]!.observed, "+Inf");
  assert.equal(oracle.checks[3]!.passed, false);
  assert.equal(oracle.observables.mx_final, undefined);
  assert.equal(oracle.observables.mx, undefined);
  assert.equal(oracle.observables["expect:mx"], 2e-18);
  assert.equal(oracle.observables["expect:mx_final"], 229);
  assert.equal(oracle.observables["expect:<m>[0]"], 0.3);
  assert.equal(oracle.observables.dE0_dE1, 5e-7);
});

test("MuMax3 table distinguishes inclusive exchange from pure exchange and carries anisotropy in joules", () => {
  const table = "# t (s)\tE_exch (J)\tE_anis (J)\n1e-9\t3e-18\t2e-18";
  for (const source of [undefined, "Dind=1e-3", "Dbulk.SetRegion(1,1e-3)", "ext_InterDind(0,1,1e-3)"]) {
    const data = parseMumax3TableTxt(table, source);
    assert.deepEqual(data?.channels.e_exch?.values, [3e-18]);
    assert.equal(data?.channels.e_ex, undefined);
    assert.deepEqual(data?.channels.e_ani, { unit: "J", values: [2e-18] });
  }
  assert.deepEqual(parseMumax3TableTxt(table, "Run(1e-9)")?.channels.e_ex?.values, [3e-18]);
});

test("parseOvf2Buffer parses Binary 4 (LE & BE), Binary 8, Text, masked SetGeom, and rejects corrupt/truncated buffers fail-closed", () => {
  // 1. Binary 4 LE unmasked
  const bin4Le = buildOvf2BinaryBuffer({
    nodes: [2, 1, 1],
    steps: [4e-9, 4e-9, 4e-9],
    vectors: [
      [1, 0, 0],
      [0, 1, 0],
    ],
    bytesPerFloat: 4,
  });
  const res4Le = parseOvf2Buffer(bin4Le);
  assert.equal(res4Le.format, "Binary 4");
  assert.equal(res4Le.endianness, "little");
  assert.deepEqual(res4Le.grid_nodes, [2, 1, 1]);
  assert.equal(res4Le.total_cells, 2);
  assert.equal(res4Le.active_cells, 2);
  assert.equal(res4Le.ovf_masked_geometry, false);
  assert.ok(Math.abs(res4Le.ovf_mx_final - 0.5) < 1e-6);
  assert.ok(Math.abs(res4Le.ovf_my_final - 0.5) < 1e-6);
  assert.ok(Math.abs(res4Le.ovf_mz_final - 0.0) < 1e-6);
  assert.ok(Math.abs(res4Le.ovf_m_norm_final - Math.SQRT1_2) < 1e-6);
  assert.ok(res4Le.ovf_m_norm_max_err < 1e-6);

  // 2. Binary 4 BE masked (2 active cells + 2 vacuum cells = 50% active)
  const bin4BeMasked = buildOvf2BinaryBuffer({
    nodes: [2, 2, 1],
    steps: [5e-9, 5e-9, 5e-9],
    vectors: [
      [0, 0, 1],
      [0, 0, 0],
      [0, 0, 1],
      [0, 0, 0],
    ],
    bytesPerFloat: 4,
    bigEndian: true,
  });
  const resMasked = parseOvf2Buffer(bin4BeMasked);
  assert.equal(resMasked.endianness, "big");
  assert.equal(resMasked.total_cells, 4);
  assert.equal(resMasked.active_cells, 2);
  assert.equal(resMasked.active_fraction, 0.5);
  assert.equal(resMasked.ovf_masked_geometry, true);
  assert.ok(Math.abs(resMasked.ovf_mz_final - 1.0) < 1e-6);
  assert.ok(Math.abs(resMasked.ovf_grid_mz_final - 0.5) < 1e-6);

  // 3. Binary 8 LE
  const bin8Le = buildOvf2BinaryBuffer({
    nodes: [1, 1, 1],
    steps: [2e-9, 2e-9, 2e-9],
    vectors: [[0.6, 0.8, 0.0]],
    bytesPerFloat: 8,
  });
  const res8 = parseOvf2Buffer(bin8Le);
  assert.equal(res8.format, "Binary 8");
  assert.ok(Math.abs(res8.ovf_mx_final - 0.6) < 1e-12);
  assert.ok(Math.abs(res8.ovf_my_final - 0.8) < 1e-12);

  const declaredUnits = (unit: string, type = "rectangular") => Buffer.from(
    buildOvf2BinaryBuffer({ nodes: [1, 1, 1], steps: [4, 4, 4], vectors: [[1, 0, 0]], bytesPerFloat: 4 })
      .toString("latin1").replace("# meshunit: m\n", `# meshunit: ${unit}\n`)
      .replace("# meshtype: rectangular", `# meshtype: ${type}`), "latin1",
  );
  assert.deepEqual(parseOvf2Buffer(declaredUnits("nm")).cell_size_m, [4e-9, 4e-9, 4e-9]);
  assert.deepEqual(parseOvf2Buffer(declaredUnits("nm ## cell dimensions")).cell_size_m, [4e-9, 4e-9, 4e-9]);
  assert.throws(() => parseOvf2Buffer(declaredUnits("pixels")), /meshunit/i);
  assert.throws(() => parseOvf2Buffer(declaredUnits("m", "irregular")), /meshtype/i);

  // SaveAs preserves the actual quantity and units in the MuMax3 header.
  const fieldInTesla = Buffer.from(declaredUnits("m").toString("latin1")
    .replace("# Title: m", "# Title: B_ext").replace("# valueunits: 1 1 1", "# valueunits: T T T"), "latin1");
  assert.throws(() => parseOvf2Buffer(fieldInTesla), /magnetization|valueunits/i);

  // 4. Text OVF 2.0
  const textOvf = Buffer.from(
    [
      "# OOMMF OVF 2.0",
      "# Begin: Header",
      "# Title: m",
      "# valuelabels: m_x m_y m_z",
      "# meshtype: rectangular",
      "# meshunit: m",
      "# valueunits: 1 1 1",
      "# valuedim: 3",
      "# xnodes: 2",
      "# ynodes: 1",
      "# znodes: 1",
      "# xstepsize: 4e-9",
      "# ystepsize: 4e-9",
      "# zstepsize: 4e-9",
      "# End: Header",
      "# Begin: Data Text",
      "0.0 0.0 1.0",
      "0.0 0.0 -1.0",
      "# End: Data Text",
    ].join("\n"),
    "utf8",
  );
  const resText = parseOvf2Buffer(textOvf);
  assert.equal(resText.format, "Text");
  assert.equal(resText.active_cells, 2);
  assert.ok(Math.abs(resText.ovf_mz_final) < 1e-12);
  assert.ok(Math.abs(resText.ovf_m_rms_z - 1.0) < 1e-12);

  // 5. Fail-closed on corrupt magic check value or truncated payload
  assert.throws(
    () =>
      parseOvf2Buffer(
        buildOvf2BinaryBuffer({
          nodes: [2, 1, 1],
          steps: [4e-9, 4e-9, 4e-9],
          vectors: [
            [1, 0, 0],
            [1, 0, 0],
          ],
          bytesPerFloat: 4,
          corruptMagic: true,
        }),
      ),
    /check value|magic|endian/i,
  );
  assert.throws(
    () =>
      parseOvf2Buffer(
        buildOvf2BinaryBuffer({
          nodes: [2, 1, 1],
          steps: [4e-9, 4e-9, 4e-9],
          vectors: [
            [1, 0, 0],
            [1, 0, 0],
          ],
          bytesPerFloat: 4,
          truncateBytes: 8,
        }),
      ),
    /truncated|short|length/i,
  );
});

test("buildSafeFinalStateEpilogue and parseFmvScalarOutputs capture Relax() state without mutating Save(m) and respect DMI", () => {
  // Relax() with TableAutoSave STILL needs TableSave() + SaveAs(m, "__fmv_final_m") + energy prints
  const relaxOnly = [
    "SetGridsize(16, 16, 1)",
    "SetCellsize(4e-9, 4e-9, 4e-9)",
    "TableAutoSave(1e-12)",
    "Relax()",
  ].join("\n");
  const epi1 = buildSafeFinalStateEpilogue(relaxOnly);
  assert.ok(epi1.appendedLines.includes("TableSave()"));
  const average = epi1.appendedLines.find((line) => line.includes("__FMV_M_AVERAGE_"));
  for (const component of [0, 1, 2]) assert.ok(average?.includes(`m.Comp(${component}).Average()`));
  assert.ok(epi1.appendedLines.some((l) => l.startsWith('SaveAs(m, "__fmv_final_m_')));
  assert.ok(epi1.appendedLines.some((l) => l.includes("__FMV_SCALAR__:e_total=")));
  assert.ok(epi1.script.startsWith(relaxOnly));

  // Keep an authored final row, but independently bind the OVF to the execution epilogue.
  const alreadySaved = `${relaxOnly}\nTableSave()\nSave(m)\n`;
  const epi2 = buildSafeFinalStateEpilogue(alreadySaved);
  assert.ok(!epi2.appendedLines.includes("TableSave()"));
  assert.ok(epi2.appendedLines.some((line) => line.includes("SaveAs(m,")));
  const mutated = buildSafeFinalStateEpilogue(`${alreadySaved}m = Uniform(0, 1, 0)\n`);
  assert.ok(mutated.appendedLines.includes("TableSave()"));
  const custom = buildSafeFinalStateEpilogue(`${relaxOnly}\nSaveAs(m, "equilibrium")\n`);
  assert.ok(custom.appendedLines.some((line) => line.includes("SaveAs(m,")));
  assert.ok(epi2.appendedLines.some((l) => l.includes("__FMV_SCALAR__:e_total=")));

  // __FMV_SCALAR__ parser extracts SI energies and respects DMI guard
  const stdout = [
    "//__FMV_SCALAR__:e_total= -1.25e-17",
    "//__FMV_SCALAR__:e_exch= 4.5e-18",
    "//__FMV_SCALAR__:e_demag= 3.0e-18",
    "//__FMV_SCALAR__:e_anis= 0",
    "//__FMV_SCALAR__:e_ext= -2.0e-17",
  ].join("\n");
  const noDmi = parseFmvScalarOutputs(stdout, relaxOnly);
  assert.equal(noDmi.e_total_final, -1.25e-17);
  assert.equal(noDmi.e_exch_final, 4.5e-18);
  assert.equal(noDmi.e_ex_final, 4.5e-18);
  assert.equal(noDmi.e_demag_final, 3.0e-18);
  assert.equal(noDmi.e_ani_final, 0);
  assert.equal(noDmi.e_ext_final, -2.0e-17);

  const withDmi = parseFmvScalarOutputs(stdout, `${relaxOnly}\nDind = 3e-3\n`);
  assert.equal(withDmi.e_exch_final, 4.5e-18);
  assert.equal(withDmi.e_ex_final, undefined);
});

test("findFinalMagnetizationOvf only accepts the dedicated final capture from this output directory", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-ovf-find-"));
  try {
    const outDir = path.join(dir, "study_oracle.out");
    mkdirSync(outDir, { recursive: true });
    writeFileSync(path.join(outDir, "B_ext000000.ovf"), "dummy");
    writeFileSync(path.join(outDir, "H_demag000005.ovf"), "dummy");
    writeFileSync(path.join(outDir, "m000002.ovf"), "dummy");
    writeFileSync(path.join(outDir, "m000010.ovf"), "dummy");
    writeFileSync(path.join(outDir, "equilibrium.ovf"), "custom magnetization after earlier numbered output");
    writeFileSync(path.join(outDir, "custom_field.ovf"), "other vector quantity");
    writeFileSync(path.join(dir, "__fmv_final_m.ovf"), "another directory");
    assert.equal(findFinalMagnetizationOvf(outDir, "__fmv_final_m.ovf"), null);

    writeFileSync(path.join(outDir, "__fmv_final_m.ovf"), "dummy");
    assert.equal(path.basename(findFinalMagnetizationOvf(outDir, "__fmv_final_m.ovf")!), "__fmv_final_m.ovf");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

type CaptureFormat = "ovf2" | "zarr_v2" | "hdf5" | "missing";
async function verifyGeometryAverage(
  table: string, printed: string, expected: number | undefined, source: string, capture: CaptureFormat = "ovf2",
) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "fmv-oracle-ovf-e2e-"));
  try {
    const pkgDir = path.join(dir, "pkg");
    const workDir = path.join(dir, "work");
    const outDir = path.join(dir, "out");
    mkdirSync(pkgDir, { recursive: true });
    mkdirSync(workDir, { recursive: true });
    mkdirSync(outDir, { recursive: true });

    const mx3Raw = "SetGridsize(2, 2, 1)\nSetCellsize(4e-9, 4e-9, 4e-9)\nRelax()\n";
    writeFileSync(path.join(pkgDir, "reference.mx3"), mx3Raw, "utf8");

    const ovfBuf = buildOvf2BinaryBuffer({
      nodes: [2, 2, 1],
      steps: [4e-9, 4e-9, 4e-9],
      vectors: [
        [0, 0, 1],
        [0, 0, 0],
        [0, 0, -1],
        [0, 0, 0],
      ],
      bytesPerFloat: 4,
    });
    const ovfB64 = ovfBuf.toString("base64");

    const epilogue = buildSafeFinalStateEpilogue(mx3Raw);
    const stem = epilogue.ovfFilename!.slice(0, -4);
    const captureFiles: Record<CaptureFormat, string[]> = {
      ovf2: [`printf '%s' '${ovfB64}' | base64 -d > "$OUT_DIR/${stem}.ovf"`],
      zarr_v2: [
        `mkdir -p "$OUT_DIR/${stem}"`,
        `printf '%s' '{"zarr_format":2,"shape":[1,1,2,2,3]}' > "$OUT_DIR/${stem}/.zarray"`,
      ],
      hdf5: [
        `mkdir -p "$OUT_DIR/${stem}"`,
        `printf '%s' 'iUhERg0KGgo=' | base64 -d > "$OUT_DIR/${stem}/${stem}.h5"`,
      ],
      missing: [],
    };
    const fakeMumax = path.join(dir, "fake-mumax3.sh");
    writeFileSync(
      fakeMumax,
      [
        "#!/usr/bin/env bash",
        "set -euo pipefail",
        'if [ "${1:-}" = "-v" ]; then echo "mumax 3.10-mock"; exit 0; fi',
        'OUT_DIR=""',
        'while [ "$#" -gt 0 ]; do',
        '  if [ "$1" = "-o" ]; then OUT_DIR="$2"; shift 2; else shift; fi',
        "done",
        'mkdir -p "$OUT_DIR"',
        ...captureFiles[capture],
        ...(table === "missing" ? [] : ['printf "# t (s)\\tmx ()\\tmy ()\\tmz ()\\n1e-9\\t0\\t0\\t0.6\\n" > "$OUT_DIR/table.txt"']),
        ...(table === "invalid_final" ? ['printf "2e-9\\tNaN\\t0\\t0\\n" >> "$OUT_DIR/table.txt"'] : []),
        ...(printed ? [`echo "//${buildSafeFinalStateEpilogue(mx3Raw).averageMarker} ${printed}"`] : []),
        'echo "//Using CUDA 0: NVIDIA RTX 4090 (mock)"',
        'echo "//__FMV_SCALAR__:e_total= -5.2e-18"',
        'echo "//__FMV_SCALAR__:e_demag= 1.1e-18"',
      ].join("\n") + "\n",
      "utf8",
    );
    chmodSync(fakeMumax, 0o755);

    const uploaded = new Map<string, Buffer>();
    const adapter = new Mumax3OracleAdapter({
      dockerImage: null,
      mumax3Bin: fakeMumax,
      samplePeriodMs: 50,
    });
    const result = await adapter.executeAttempt({
      assignment: {
        attempt_id: "att_ovf_1",
        lab_run_id: "run_ovf_1",
        scenario_id: "ovf-relax-test",
        version_id: "ver_1",
        mode: "solver_headless",
        requested_profile: "mumax3-cuda-fp32",
        timeout_s: 30,
        requested_solver_spec: {
          engine: "mumax3",
          discretization: "fdm",
          device: "gpu",
          precision: "single",
          script_path: "reference.mx3",
        },
      } as never,
      packageDir: pkgDir,
      workDir,
      outputDir: outDir,
      signal: new AbortController().signal,
      isCancelled: () => false,
      isTimedOut: () => false,
      appendLog: () => {},
      flushLogs: async () => {},
      updateStage: async () => {},
      setTargetExecutionId: async () => {},
      uploadArtifact: async (relPath, content) => {
        uploaded.set(relPath, Buffer.isBuffer(content) ? content : Buffer.from(content));
      },
      uploadFile: async (relPath, filePath) => {
        const { readFileSync } = await import("node:fs");
        uploaded.set(relPath, readFileSync(filePath));
      },
    } as never);

    assert.equal(result.status, "completed");
    assert.equal(result.fidelityStatus, expected === undefined ? "warning" : "verified");
    assert.ok(uploaded.has("observables.json"));
    assert.equal(uploaded.has("ovf_summary.json"), capture === "ovf2");
    assert.equal(uploaded.has("final_m.ovf"), capture === "ovf2");

    const obs = JSON.parse(uploaded.get("observables.json")!.toString("utf8")) as Record<string, number>;
    // Two opposite spins have geometry fractions 1 and 0.25 (plus two vacuum cells).
    assert.equal(obs.ovf_mz_final, capture === "ovf2" ? 0 : undefined);
    assert.equal(obs.ovf_grid_mz_final, capture === "ovf2" ? 0 : undefined);
    assert.equal(obs.mz_final, expected);
    if (expected !== undefined) {
      assert.equal(obs.m_norm_final, Math.hypot(obs.mx_final!, obs.my_final!, expected));
    } else {
      for (const key of ["mx_final", "my_final", "m_norm_final"]) assert.equal(obs[key], undefined);
    }
    if (table === "valid") assert.equal(obs.table_mz_final, 0.6);
    assert.equal(obs.e_total_final, -5.2e-18);
    assert.equal(obs.e_demag_final, 1.1e-18);

    if (capture === "ovf2") {
      const ovfSum = JSON.parse(uploaded.get("ovf_summary.json")!.toString("utf8")) as {
        ovf_masked_geometry: boolean;
        active_cells: number;
        total_cells: number;
      };
      assert.equal(ovfSum.ovf_masked_geometry, true);
      assert.equal(ovfSum.active_cells, 2);
      assert.equal(ovfSum.total_cells, 4);
    }

    const execMeta = JSON.parse(uploaded.get("oracle_execution.json")!.toString("utf8")) as {
      final_m_capture: { format: string; source_path: string | null };
      magnetization_average_source: string;
      oracle_capture_version: string;
      auto_capture_epilogue: string[];
      script_sha256: string;
      executed_script_sha256: string;
    };
    assert.equal(execMeta.final_m_capture.format, capture);
    assert.equal(execMeta.final_m_capture.source_path, capture === "missing" ? null :
      `study_oracle.out/${stem}${capture === "ovf2" ? ".ovf" : capture === "zarr_v2" ? "/.zarray" : `/${stem}.h5`}`);
    assert.equal(execMeta.magnetization_average_source, source);
    assert.equal(execMeta.oracle_capture_version, "ovf_epilogue_v2");
    assert.ok(execMeta.auto_capture_epilogue.length >= 2);
    assert.notEqual(execMeta.script_sha256, execMeta.executed_script_sha256);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

for (const [table, printed, expected, source] of [
  ["valid", "0 0 0.625", 0.6, "mumax3_table"],
  ["missing", "0.3 0.4 0.6", 0.6, "mumax3_component_average"],
  ["missing", "0.3 0.4", undefined, "unavailable"],
  ["missing", "", undefined, "unavailable"],
  ["invalid_final", "0 0 0.625", 0.625, "mumax3_component_average"],
] as const) {
  test(`MuMax3 preserves the geometry-weighted average (${table} table, '${printed}' report)`, () =>
    verifyGeometryAverage(table, printed, expected, source));
}

for (const capture of ["zarr_v2", "hdf5", "missing"] as const) {
  test(`MuMax3 records ${capture} output independently of its terminal average`, () =>
    verifyGeometryAverage("missing", "0.3 0.4 0.6", 0.6, "mumax3_component_average", capture));
}
