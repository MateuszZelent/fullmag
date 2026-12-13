import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { zstdDecompressSync } from "node:zlib";

import type { WorkerCompleteAttemptRequest } from "@testlab/contracts";
import {
  createSolverRunnerLoop,
  ProcessSolverTargetAdapter,
} from "../dist/index.js";

function vortexField(
  xRel: number,
  yRel: number,
  zRel: number,
  polarity = 1.0,
  chirality = 1.0,
): [number, number, number] {
  const coreR = 10.0e-9;
  const r2 = xRel * xRel + yRel * yRel;
  const denom = r2 + coreR * coreR;
  const mx = (chirality * (-2.0 * coreR * yRel)) / denom;
  const my = (chirality * (2.0 * coreR * xRel)) / denom;
  const mz = (polarity * (coreR * coreR - r2)) / denom;
  const twist = 0.04 * (zRel / 2.5e-9) * (r2 / denom);
  const ct = Math.cos(twist);
  const st = Math.sin(twist);
  const rx = mx * ct - my * st;
  const ry = mx * st + my * ct;
  const norm = Math.hypot(rx, ry, mz);
  return [rx / norm, ry / norm, mz / norm];
}

function makeVortexOvf2Binary8(params: {
  nx: number;
  ny: number;
  nz: number;
  lx: number;
  ly: number;
  lz: number;
  origin?: [number, number, number];
  polarity?: number;
  chirality?: number;
}): Buffer {
  const { nx, ny, nz, lx, ly, lz } = params;
  const [ox, oy, oz] = params.origin ?? [0.0, 0.0, 0.0];
  const dx = lx / nx;
  const dy = ly / ny;
  const dz = lz / nz;
  const cx = ox + 0.5 * lx;
  const cy = oy + 0.5 * ly;
  const cz = oz + 0.5 * lz;
  const totalCells = nx * ny * nz;

  const header = [
    "# OOMMF OVF 2.0",
    "# Segment count: 1",
    "# Begin: Segment",
    "# Begin: Header",
    "# Title: m",
    "# meshtype: rectangular",
    "# meshunit: m",
    `# xmin: ${ox}`,
    `# ymin: ${oy}`,
    `# zmin: ${oz}`,
    `# xmax: ${ox + lx}`,
    `# ymax: ${oy + ly}`,
    `# zmax: ${oz + lz}`,
    `# xbase: ${ox + 0.5 * dx}`,
    `# ybase: ${oy + 0.5 * dy}`,
    `# zbase: ${oz + 0.5 * dz}`,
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
    "# Begin: Data Binary 8",
    "",
  ].join("\n");

  const headerBuf = Buffer.from(header, "utf8");
  const payload = Buffer.alloc(8 * (1 + totalCells * 3));
  payload.writeDoubleLE(123456789012345.0, 0);
  let offset = 8;
  for (let iz = 0; iz < nz; iz += 1) {
    const z = oz + (iz + 0.5) * dz;
    for (let iy = 0; iy < ny; iy += 1) {
      const y = oy + (iy + 0.5) * dy;
      for (let ix = 0; ix < nx; ix += 1) {
        const x = ox + (ix + 0.5) * dx;
        const [mx, my, mz] = vortexField(
          x - cx,
          y - cy,
          z - cz,
          params.polarity ?? 1.0,
          params.chirality ?? 1.0,
        );
        payload.writeDoubleLE(mx, offset);
        payload.writeDoubleLE(my, offset + 8);
        payload.writeDoubleLE(mz, offset + 16);
        offset += 24;
      }
    }
  }
  const trailer = Buffer.from("\n# End: Data Binary 8\n# End: Segment\n", "utf8");
  return Buffer.concat([headerBuf, payload, trailer]);
}

function buildFemVortexScenarioScript(polarity = 1.0, chirality = 1.0): string {
  return [
    "import hashlib, json, math, os, struct, zlib",
    "from pathlib import Path",
    "",
    "out_dir = Path(os.environ['TESTLAB_OUTPUT_DIR']).resolve()",
    "scratch_dir = Path(os.environ['TESTLAB_SCRATCH_DIR']).resolve()",
    "stage_dir = scratch_dir / 'stage_0000'",
    "art_dir = stage_dir / 'artifacts'",
    "m_zarr = art_dir / 'fields' / 'm.zarr'",
    "m_zarr.mkdir(parents=True, exist_ok=True)",
    "",
    "nx, ny, nz = 20, 10, 2",
    "lx, ly, lz = 40.0e-9, 20.0e-9, 5.0e-9",
    "dx, dy, dz = lx / nx, ly / ny, lz / nz",
    "x0, y0, z0 = -0.5 * lx, -0.5 * ly, -0.5 * lz",
    "",
    "nodes = []",
    "idx_map = {}",
    "for iz in range(nz + 1):",
    "    for iy in range(ny + 1):",
    "        for ix in range(nx + 1):",
    "            idx_map[(ix, iy, iz)] = len(nodes)",
    "            nodes.append([x0 + ix * dx, y0 + iy * dy, z0 + iz * dz])",
    "",
    "cell_types, cell_offsets, cell_nodes, mesh_parts, markers = [], [0], [], [], []",
    "def add_tet(verts, mk, part):",
    "    cell_types.append('tet4')",
    "    cell_nodes.extend(verts)",
    "    cell_offsets.append(len(cell_nodes))",
    "    markers.append(mk)",
    "    mesh_parts.append(part)",
    "",
    "for iz in range(nz):",
    "    for iy in range(ny):",
    "        for ix in range(nx):",
    "            v000 = idx_map[(ix, iy, iz)]",
    "            v100 = idx_map[(ix + 1, iy, iz)]",
    "            v110 = idx_map[(ix + 1, iy + 1, iz)]",
    "            v010 = idx_map[(ix, iy + 1, iz)]",
    "            v001 = idx_map[(ix, iy, iz + 1)]",
    "            v101 = idx_map[(ix + 1, iy, iz + 1)]",
    "            v111 = idx_map[(ix + 1, iy + 1, iz + 1)]",
    "            v011 = idx_map[(ix, iy + 1, iz + 1)]",
    "            add_tet([v000, v100, v010, v001], 1, 'magnetic')",
    "            add_tet([v100, v110, v010, v111], 1, 'magnetic')",
    "            add_tet([v100, v010, v001, v111], 1, 'magnetic')",
    "            add_tet([v100, v001, v101, v111], 1, 'magnetic')",
    "            add_tet([v010, v001, v111, v011], 1, 'magnetic')",
    "",
    "mag_nodes = len(nodes)",
    "nodes.extend([[120e-9, 0.0, 0.0], [0.0, 60e-9, 0.0], [0.0, 0.0, 20e-9], [0.0, 0.0, -20e-9]])",
    "add_tet([mag_nodes, mag_nodes + 1, mag_nodes + 2, mag_nodes + 3], 0, 'far_air')",
    "",
    "n_elems = len(markers)",
    "payload = {",
    "    'nodes': nodes,",
    "    'cells': {",
    "        'types': cell_types,",
    "        'offsets': cell_offsets,",
    "        'nodes': cell_nodes,",
    "        'global_ordinals': list(range(n_elems)),",
    "        'mesh_parts': mesh_parts,",
    "    },",
    "    'element_markers': markers,",
    "    'facets': {'types': [], 'roles': [], 'offsets': [0], 'nodes': [], 'global_ordinals': []},",
    "    'boundary_markers': [],",
    "    'periodic_boundary_pairs': [],",
    "    'periodic_node_pairs': [],",
    "}",
    "enc = json.dumps(payload, separators=(',', ':'), ensure_ascii=False)",
    "fp = 'sha256:' + hashlib.sha256(b'fullmag:fem-mesh-topology-fingerprint:v2' + enc.encode()).hexdigest()",
    "mesh_doc = dict(payload, mesh_name='fem_vortex', topology_fingerprint=fp, region_ms_by_marker={'0': 0.0, '1': 8e5})",
    "(stage_dir / 'fem_mesh_ir.json').write_text(json.dumps(mesh_doc))",
    "meta = {",
    "    'status': 'completed',",
    "    'mesh': {'topology_fingerprint': fp, 'node_count': len(nodes), 'element_count': n_elems},",
    "    'artifact_layout': {'backend': 'fem', 'fe_order': 1, 'topology_fingerprint': fp, 'n_nodes': len(nodes), 'n_elements': n_elems},",
    "}",
    "(art_dir / 'metadata.json').write_text(json.dumps(meta))",
    "",
    `polarity = ${polarity}`,
    `chirality = ${chirality}`,
    "core_r = 10.0e-9",
    "xs, ys, zs = [], [], []",
    "for i, (px, py, pz) in enumerate(nodes):",
    "    if i >= mag_nodes:",
    "        xs.append(0.0); ys.append(0.0); zs.append(0.0)",
    "        continue",
    "    r2 = px * px + py * py",
    "    denom = r2 + core_r * core_r",
    "    mx = chirality * (-2.0 * core_r * py) / denom",
    "    my = chirality * (2.0 * core_r * px) / denom",
    "    mz = polarity * (core_r * core_r - r2) / denom",
    "    tw = 0.04 * (pz / 2.5e-9) * (r2 / denom)",
    "    rx = mx * math.cos(tw) - my * math.sin(tw)",
    "    ry = mx * math.sin(tw) + my * math.cos(tw)",
    "    nrm = math.hypot(rx, ry, mz)",
    "    xs.append(rx / nrm); ys.append(ry / nrm); zs.append(mz / nrm)",
    "",
    "(m_zarr / '.zattrs').write_text(json.dumps({'observable': 'm', 'unit': '1', 'axes': ['sample', 'component', 'cell'], 'component_order': ['x', 'y', 'z'], 'storage_layout': 'soa_component_major'}))",
    "(m_zarr / '.zarray').write_text(json.dumps({'zarr_format': 2, 'shape': [1, 3, len(nodes)], 'chunks': [1, 3, len(nodes)], 'dtype': '<f8', 'compressor': {'id': 'zlib', 'level': 6}, 'filters': None, 'order': 'C', 'dimension_separator': '.'}))",
    "(m_zarr / '0.0.0').write_bytes(zlib.compress(struct.pack(f'<{3 * len(nodes)}d', *(xs + ys + zs))))",
    "(out_dir / 'observables.json').write_text(json.dumps({'mx_final': 0.0, 'my_final': 0.0, 'mz_final': 0.1}))",
    "(out_dir / 'fullmag_execution.json').write_text(json.dumps({'run_id': 'run-fem-field3d-1', 'target_execution_id': 'run-fem-field3d-1', 'resolved_lane': 'fem_cpu', 'resolved_solver_spec': {'engine': 'fullmag', 'discretization': 'fem', 'device': 'cpu', 'precision': 'double'}, 'fidelity_status': 'verified', 'fidelity_checks': []}))",
  ].join("\n");
}

test("ProcessSolverTargetAdapter invokes fullmagvalid_field3d when field3d.close is present (local oracle-ovf-cache, Hub download fallback, and package reference OVF)", async () => {
  const tmpRoot = mkdtempSync(path.join(os.tmpdir(), "fmv-worker-field3d-"));
  const cacheDir = path.join(tmpRoot, "oracle-ovf-cache");
  mkdirSync(cacheDir, { recursive: true });

  const mx3CacheHit = "SetGridsize(40, 20, 5)\nSetCellsize(1e-9, 1e-9, 1e-9)\n// local cache hit\n";
  const mx3CacheHitSha = createHash("sha256").update(mx3CacheHit, "utf8").digest("hex");

  const mx3HubDownload = "SetGridsize(40, 20, 5)\nSetCellsize(1e-9, 1e-9, 1e-9)\n// hub download\n";
  const mx3HubDownloadSha = createHash("sha256").update(mx3HubDownload, "utf8").digest("hex");

  const refOvfBuf = makeVortexOvf2Binary8({
    nx: 40,
    ny: 20,
    nz: 5,
    lx: 40.0e-9,
    ly: 20.0e-9,
    lz: 5.0e-9,
    origin: [0.0, 0.0, 0.0],
  });
  const refOvfSha = createHash("sha256").update(refOvfBuf).digest("hex");

  // Populate ONLY mx3CacheHit in local oracle-ovf-cache; leave mx3HubDownload absent so worker must fetch from Hub!
  const localCachedOvf = path.join(cacheDir, mx3CacheHitSha, "final_m.ovf");
  mkdirSync(path.dirname(localCachedOvf), { recursive: true });
  writeFileSync(localCachedOvf, refOvfBuf);

  const uploadedByAttempt = new Map<string, Map<string, Buffer>>();
  const completions = new Map<string, WorkerCompleteAttemptRequest>();
  let hubOvfDownloadCount = 0;

  type AttemptCase = {
    attemptId: string;
    scenarioId: string;
    pkgSha: string;
    assertions: unknown[];
    inputs?: Array<{ path: string; sha256: string }>;
  };

  const queue: AttemptCase[] = [
    {
      attemptId: "att_local_cache",
      scenarioId: "sc-local-ovf-cache",
      pkgSha: "1".repeat(64),
      assertions: [
        {
          assertion_id: "f3d_vortex",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "none",
          interior_margin_cells: 2.0,
        },
      ],
    },
    {
      attemptId: "att_hub_download",
      scenarioId: "sc-hub-ovf-download",
      pkgSha: "2".repeat(64),
      assertions: [
        {
          assertion_id: "f3d_strict_fail",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "none",
          interior_margin_cells: 2.0,
        },
        {
          assertion_id: "f3d_discrete_pass",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "discrete_group",
          interior_margin_cells: 2.0,
        },
      ],
    },
    {
      attemptId: "att_pkg_ref",
      scenarioId: "sc-pkg-analytic-ovf",
      pkgSha: "3".repeat(64),
      inputs: [{ path: "references/analytic_vortex.ovf", sha256: refOvfSha }],
      assertions: [
        {
          assertion_id: "f3d_analytic",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "analytical",
          invariance: "none",
          interior_margin_cells: 2.0,
        },
      ],
    },
  ];

  // Build a text OVF for package string transport test (`pkg.files` carries UTF-8 text files)
  const textOvfLines = [
    "# OOMMF OVF 2.0",
    "# Segment count: 1",
    "# Begin: Segment",
    "# Begin: Header",
    "# Title: m",
    "# meshtype: rectangular",
    "# meshunit: nm",
    "# xmin: 0",
    "# ymin: 0",
    "# zmin: 0",
    "# xmax: 40",
    "# ymax: 20",
    "# zmax: 5",
    "# valuedim: 3",
    "# valuelabels: m_x m_y m_z",
    "# valueunits: 1 1 1",
    "# xnodes: 40",
    "# ynodes: 20",
    "# znodes: 5",
    "# xstepsize: 1",
    "# ystepsize: 1",
    "# zstepsize: 1",
    "# End: Header",
    "# Begin: Data Text",
  ];
  for (let iz = 0; iz < 5; iz += 1) {
    const z = (iz + 0.5) * 1e-9 - 2.5e-9;
    for (let iy = 0; iy < 20; iy += 1) {
      const y = (iy + 0.5) * 1e-9 - 10e-9;
      for (let ix = 0; ix < 40; ix += 1) {
        const x = (ix + 0.5) * 1e-9 - 20e-9;
        const [mx, my, mz] = vortexField(x, y, z);
        textOvfLines.push(`${mx} ${my} ${mz}`);
      }
    }
  }
  textOvfLines.push("# End: Data Text", "# End: Segment", "");
  const textOvfContent = textOvfLines.join("\n");

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const chunks: Buffer[] = [];
    for await (const chunk of req) {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
    }
    const rawBody = Buffer.concat(chunks);

    if (req.method === "POST" && url.pathname === "/api/workers/register") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ worker: { worker_id: "w-field3d" } }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/workers/claim") {
      const next = queue.shift();
      if (!next) {
        res.writeHead(204);
        res.end();
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          assignment: {
            attempt_id: next.attemptId,
            lab_run_id: `run_${next.attemptId}`,
            scenario_id: next.scenarioId,
            version_id: "v1",
            mode: "solver_headless",
            ui_scope: null,
            environment: {
              environment_id: "env-local",
              label: "Local",
              worker_type: "runner-solver",
              capabilities: ["python3", "cpu"],
            },
            requested_profile: "fullmag-fem-cpu",
            requested_solver_spec: {
              engine: "fullmag",
              discretization: "fem",
              device: "cpu",
              precision: "double",
            },
            timeout_s: 30,
            manifest: {
              schema_version: "testlab/v1",
              scenario_id: next.scenarioId,
              title: "Field3D Comparator Test",
              mode: "solver_headless",
              entrypoint: "scenario.py",
              target: "local",
              profile: "fullmag-fem-cpu",
              timeout_s: 30,
              inputs: next.inputs ?? [],
              steps: [{ step_id: "s1", action: "Run" }],
              assertions: next.assertions,
            },
            manifest_yaml: "",
            package_sha256: next.pkgSha,
            layout: "flat",
            required_resources: ["solver_compute"],
            lease_token: "lease_tok",
            lease_generation: 1,
            lease_expires_at: new Date(Date.now() + 120_000).toISOString(),
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname.startsWith("/api/workers/packages/")) {
      if (url.pathname.endsWith("1".repeat(64))) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            package: {
              package_sha256: "1".repeat(64),
              files: {
                "scenario.py": buildFemVortexScenarioScript(1.0, 1.0),
                "reference.mx3": mx3CacheHit,
              },
            },
          }),
        );
        return;
      }
      if (url.pathname.endsWith("2".repeat(64))) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            package: {
              package_sha256: "2".repeat(64),
              files: {
                // Opposite polarity & chirality to verify discrete_group vs none in multi-assertion report
                "scenario.py": buildFemVortexScenarioScript(-1.0, -1.0),
                "reference.mx3": mx3HubDownload,
              },
            },
          }),
        );
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          package: {
            package_sha256: "3".repeat(64),
            files: {
              "scenario.py": buildFemVortexScenarioScript(1.0, 1.0),
              "references/analytic_vortex.ovf": textOvfContent,
            },
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/studies/sc-hub-ovf-download/oracle-reference") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          scenario_id: "sc-hub-ovf-download",
          version_id: "v1",
          script_sha256: mx3HubDownloadSha,
          found: true,
          lab_run_id: "run_oracle_99",
          attempt_id: "att_oracle_99",
          status: "completed",
          verdict: "passed",
          observables: {},
          observable_artifact: null,
          ovf_summary: {
            file: "final_m.ovf",
            sha256: refOvfSha,
            format: "Binary 8",
            valuedim: 3,
            grid_nodes: [40, 20, 5],
            cell_size_m: [1e-9, 1e-9, 1e-9],
            total_cells: 4000,
            active_cells: 4000,
            active_fraction: 1,
            ovf_masked_geometry: false,
            ovf_mx_final: 0,
            ovf_my_final: 0,
            ovf_mz_final: 0,
            ovf_m_norm_final: 0,
            ovf_grid_mx_final: 0,
            ovf_grid_my_final: 0,
            ovf_grid_mz_final: 0,
            ovf_m_rms_x: 0,
            ovf_m_rms_y: 0,
            ovf_m_rms_z: 0,
            ovf_m_norm_max_err: 0,
          },
          inflight_run: null,
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/attempts/att_oracle_99/artifacts/final_m.ovf") {
      hubOvfDownloadCount += 1;
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": refOvfBuf.length,
        ETag: `"${refOvfSha}"`,
      });
      res.end(refOvfBuf);
      return;
    }

    const streamMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts-stream$/);
    if (req.method === "PUT" && streamMatch) {
      const attemptId = decodeURIComponent(streamMatch[1]!);
      const relPath = url.searchParams.get("path") ?? "";
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt.get(attemptId)!.set(relPath, rawBody);
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          artifact: {
            artifact_id: `art_${relPath}`,
            attempt_id: attemptId,
            relative_path: relPath,
            size_bytes: rawBody.length,
            sha256: createHash("sha256").update(rawBody).digest("hex"),
          },
        }),
      );
      return;
    }
    const artMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
    if (req.method === "POST" && artMatch) {
      const attemptId = decodeURIComponent(artMatch[1]!);
      const parsed = JSON.parse(rawBody.toString("utf8")) as {
        relative_path: string;
        content_base64: string;
      };
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt
        .get(attemptId)!
        .set(parsed.relative_path, Buffer.from(parsed.content_base64, "base64"));
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ artifact: { relative_path: parsed.relative_path } }));
      return;
    }
    const completeMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
    if (req.method === "POST" && completeMatch) {
      const attemptId = decodeURIComponent(completeMatch[1]!);
      completions.set(attemptId, JSON.parse(rawBody.toString("utf8")) as WorkerCompleteAttemptRequest);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ run: { lab_run_id: `run_${attemptId}` } }));
      return;
    }

    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ attempt: { cancel_requested: false }, events: [], logs: [], stage: {} }));
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const port = (server.address() as { port: number }).port;
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    const adapter = new ProcessSolverTargetAdapter({
      samplePeriodMs: 50,
      mumax3: { oracleOvfCacheDir: cacheDir },
    });
    const loop = createSolverRunnerLoop({
      baseUrl,
      workerId: "w-field3d",
      gpuDevices: [],
      adapter,
    });

    while (await loop.runOnce()) {
      // drain all 3 attempts
    }

    // 1. Verify local oracle-ovf-cache attempt
    const localFiles = uploadedByAttempt.get("att_local_cache")!;
    assert.ok(localFiles, "Expected artifacts for att_local_cache");
    assert.equal(completions.get("att_local_cache")?.status, "completed");
    for (const reqFile of [
      "field3d_comparison.json",
      "field3d_slice_xy.png",
      "field3d_slice_xz.png",
      "field3d_slice_yz.png",
    ]) {
      assert.equal(localFiles.has(reqFile), true, `Missing ${reqFile} on att_local_cache`);
    }
    for (const rel of localFiles.keys()) {
      assert.equal(rel.includes(".zarr"), false, `Raw Zarr leaked: ${rel}`);
    }

    const totalField3dBytes =
      localFiles.get("field3d_comparison.json")!.length +
      localFiles.get("field3d_slice_xy.png")!.length +
      localFiles.get("field3d_slice_xz.png")!.length +
      localFiles.get("field3d_slice_yz.png")!.length;
    assert.ok(totalField3dBytes < 500 * 1024, `Expected < 500 KiB, got ${totalField3dBytes}`);

    for (const sliceName of ["field3d_slice_xy.png", "field3d_slice_xz.png", "field3d_slice_yz.png"]) {
      const pngBuf = localFiles.get(sliceName)!;
      assert.deepEqual(pngBuf.subarray(0, 8), Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
    }

    const localReport = JSON.parse(
      localFiles.get("field3d_comparison.json")!.toString("utf8"),
    ) as Record<string, unknown>;
    assert.ok((localReport.volume_overlap_ratio as number) > 0.999);
    assert.ok((localReport.rel_l2_global as number) < 0.02);
    assert.ok((localReport.rel_l2_interior as number) < 0.01);
    assert.ok((localReport.max_unit_norm_defect as number) < 1e-10);

    // 2. Verify Hub download fallback + multi-assertion keying
    assert.equal(hubOvfDownloadCount, 1, "Expected Hub final_m.ovf download on cache miss");
    assert.equal(
      existsSync(path.join(cacheDir, mx3HubDownloadSha, "final_m.ovf")),
      true,
      "Expected downloaded OVF to be persisted in local oracle-ovf-cache",
    );
    const hubFiles = uploadedByAttempt.get("att_hub_download")!;
    assert.equal(hubFiles.has("field3d_comparison.json"), true);
    const hubReport = JSON.parse(hubFiles.get("field3d_comparison.json")!.toString("utf8")) as {
      by_assertion: Record<string, { rel_l2_global: number }>;
    };
    assert.ok(hubReport.by_assertion.f3d_strict_fail!.rel_l2_global > 1.0);
    assert.ok(hubReport.by_assertion.f3d_discrete_pass!.rel_l2_global < 0.02);

    // 3. Verify package reference OVF resolution (`references/analytic_vortex.ovf`)
    const pkgFiles = uploadedByAttempt.get("att_pkg_ref")!;
    assert.equal(pkgFiles.has("field3d_comparison.json"), true);
    const pkgReport = JSON.parse(pkgFiles.get("field3d_comparison.json")!.toString("utf8")) as {
      rel_l2_global: number;
      volume_overlap_ratio: number;
    };
    assert.ok(pkgReport.volume_overlap_ratio > 0.999);
    assert.ok(pkgReport.rel_l2_global < 0.02);
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});

function buildFemVortexScenarioScriptWithSpans(
  lx = 40.0e-9,
  ly = 20.0e-9,
  lz = 5.0e-9,
  polarity = 1.0,
  chirality = 1.0,
): string {
  return buildFemVortexScenarioScript(polarity, chirality).replace(
    "lx, ly, lz = 40.0e-9, 20.0e-9, 5.0e-9",
    `lx, ly, lz = ${lx}, ${ly}, ${lz}`,
  );
}

function collectContainerOutputFiles(
  outDir: string,
  curDir = outDir,
): Array<{ path: string; content_base64: string }> {
  if (!existsSync(curDir)) return [];
  const entries: Array<{ path: string; content_base64: string }> = [];
  for (const name of readdirSync(curDir).sort()) {
    const full = path.join(curDir, name);
    const st = lstatSync(full);
    if (st.isSymbolicLink()) continue;
    if (st.isDirectory()) {
      if (name.toLowerCase().endsWith(".zarr")) continue;
      entries.push(...collectContainerOutputFiles(outDir, full));
      continue;
    }
    if (!st.isFile()) continue;
    const rel = path.relative(outDir, full).replace(/\\/g, "/");
    const parts = rel.split("/");
    if (parts.some((p) => p.toLowerCase().endsWith(".zarr"))) continue;
    if (
      parts.length > 1 &&
      ![".json", ".csv", ".txt", ".log", ".png", ".svg"].includes(path.extname(name).toLowerCase())
    ) {
      continue;
    }
    if (st.size > 2 * 1024 * 1024) continue;
    entries.push({ path: rel, content_base64: readFileSync(full).toString("base64") });
  }
  return entries;
}

test("ProcessSolverTargetAdapter container exec_solver path enforces 10 MiB exec_payload cap via zlib staging, resolves per-assertion OVF + baseline scratch directories, and isolates FIELD3D_COMPARATOR_FAILED from solver exitCode", async () => {
  const tmpRoot = mkdtempSync(path.join(os.tmpdir(), "fmv-container-field3d-"));
  const cacheDir = path.join(tmpRoot, "oracle-ovf-cache");
  const baselineScratchDir = path.join(tmpRoot, "baseline-fem-scratch");
  const baselineOutDir = path.join(tmpRoot, "baseline-fem-out");
  const containerSimRoot = path.join(tmpRoot, "sim-container-fs");
  mkdirSync(cacheDir, { recursive: true });
  mkdirSync(baselineScratchDir, { recursive: true });
  mkdirSync(baselineOutDir, { recursive: true });
  mkdirSync(containerSimRoot, { recursive: true });

  // Populate baselineScratchDir with a real FEM Zarr stage (polarity=-1, chirality=-1)
  const genBaselinePy = path.join(tmpRoot, "_gen_baseline.py");
  writeFileSync(genBaselinePy, buildFemVortexScenarioScript(-1.0, -1.0), "utf8");
  execFileSync("python3", ["-B", genBaselinePy], {
    env: {
      PATH: process.env.PATH ?? "/usr/bin:/bin",
      TESTLAB_OUTPUT_DIR: baselineOutDir,
      TESTLAB_SCRATCH_DIR: baselineScratchDir,
    },
  });

  // 1. >10 MiB raw Binary 8 OVF (160 x 80 x 36 = 460,800 cells * 24 B = 11,059,200 B > 10 MiB!)
  // Smooth vortex values compress with zlib well below 10 MiB.
  const mx3LargeCompressible = "SetGridsize(160, 80, 36)\n// >10 MiB raw Binary 8 OVF\n";
  const mx3LargeCompressibleSha = createHash("sha256")
    .update(mx3LargeCompressible, "utf8")
    .digest("hex");
  const largeOvfBuf = makeVortexOvf2Binary8({
    nx: 160,
    ny: 80,
    nz: 36,
    lx: 40.0e-9,
    ly: 20.0e-9,
    lz: 5.0e-9,
    origin: [0.0, 0.0, 0.0],
  });
  assert.ok(
    largeOvfBuf.byteLength > 10 * 1024 * 1024,
    `Expected >10 MiB raw OVF, got ${largeOvfBuf.byteLength}`,
  );
  const largeCachedOvf = path.join(cacheDir, mx3LargeCompressibleSha, "final_m.ovf");
  mkdirSync(path.dirname(largeCachedOvf), { recursive: true });
  writeFileSync(largeCachedOvf, largeOvfBuf);

  // 2. Small OVF for fail-closed bbox mismatch test inside container
  const mx3Small = "SetGridsize(40, 20, 5)\n// small ref\n";
  const mx3SmallSha = createHash("sha256").update(mx3Small, "utf8").digest("hex");
  const smallOvfBuf = makeVortexOvf2Binary8({
    nx: 40,
    ny: 20,
    nz: 5,
    lx: 40.0e-9,
    ly: 20.0e-9,
    lz: 5.0e-9,
    origin: [0.0, 0.0, 0.0],
  });
  const smallCachedOvf = path.join(cacheDir, mx3SmallSha, "final_m.ovf");
  mkdirSync(path.dirname(smallCachedOvf), { recursive: true });
  writeFileSync(smallCachedOvf, smallOvfBuf);

  // 3. >10 MiB incompressible pseudo-random bytes so even compressed .zz > 10 MiB
  const mx3Incompressible = "SetGridsize(512, 512, 4)\n// incompressible >10 MiB\n";
  const mx3IncompressibleSha = createHash("sha256")
    .update(mx3Incompressible, "utf8")
    .digest("hex");
  const incompressibleCachedOvf = path.join(cacheDir, mx3IncompressibleSha, "final_m.ovf");
  mkdirSync(path.dirname(incompressibleCachedOvf), { recursive: true });
  writeFileSync(incompressibleCachedOvf, randomBytes(10_600_000));

  const uploadedByAttempt = new Map<string, Map<string, Buffer>>();
  const completions = new Map<string, WorkerCompleteAttemptRequest>();
  const provisionJobs = new Map<
    string,
    { status: "ready" | "failed"; result: Record<string, unknown> | null; error: string | null }
  >();
  let jobCounter = 0;
  let execSolver400Count = 0;

  type ContainerAttemptCase = {
    attemptId: string;
    scenarioId: string;
    pkgSha: string;
    assertions: unknown[];
  };
  const queue: ContainerAttemptCase[] = [
    {
      attemptId: "att_container_multi",
      scenarioId: "sc-container-multi-ref",
      pkgSha: "a".repeat(64),
      assertions: [
        {
          assertion_id: "f3d_large_ovf",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "none",
          interior_margin_cells: 2.0,
        },
        {
          assertion_id: "f3d_baseline_dir",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "baseline_variant",
          invariance: "discrete_group",
          interior_margin_cells: 2.0,
        },
      ],
    },
    {
      attemptId: "att_container_fail_closed",
      scenarioId: "sc-container-bbox-mismatch",
      pkgSha: "b".repeat(64),
      assertions: [
        {
          assertion_id: "f3d_bbox_fail",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "none",
          interior_margin_cells: 2.0,
        },
      ],
    },
    {
      attemptId: "att_container_incompressible",
      scenarioId: "sc-container-incompressible",
      pkgSha: "c".repeat(64),
      assertions: [
        {
          assertion_id: "f3d_incompressible",
          kind: "field3d.close",
          quantity: "m",
          baseline_source: "oracle_mumax3",
          invariance: "none",
          interior_margin_cells: 2.0,
        },
      ],
    },
  ];

  const EXEC_SOLVER_SAFE_ENV_RE =
    /^(?:FULLMAGVALID_[A-Z0-9_]+|TESTLAB_[A-Z0-9_]+|CUDA_VISIBLE_DEVICES|NVIDIA_VISIBLE_DEVICES|PYTHONUNBUFFERED)$/;

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const chunks: Buffer[] = [];
    for await (const chunk of req) {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
    }
    const rawBody = Buffer.concat(chunks);

    if (req.method === "POST" && url.pathname === "/api/workers/register") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ worker: { worker_id: "w-container-field3d" } }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/workers/claim") {
      const next = queue.shift();
      if (!next) {
        res.writeHead(204);
        res.end();
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          assignment: {
            attempt_id: next.attemptId,
            lab_run_id: `run_${next.attemptId}`,
            scenario_id: next.scenarioId,
            version_id: "v1",
            mode: "solver_headless",
            ui_scope: null,
            target_checkout: "master",
            evidence_tier: "runtime_solver",
            environment: {
              environment_id: "env-docker-fullmag",
              label: "Fullmag Docker",
              worker_type: "runner-solver",
              capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
            },
            requested_profile: "fullmag-fem-cpu",
            requested_solver_spec: {
              engine: "fullmag",
              discretization: "fem",
              device: "cpu",
              precision: "double",
            },
            timeout_s: 30,
            manifest: {
              schema_version: "testlab/v1",
              scenario_id: next.scenarioId,
              title: "Container Field3D Test",
              mode: "solver_headless",
              entrypoint: "scenario.py",
              target: "local",
              profile: "fullmag-fem-cpu",
              timeout_s: 30,
              inputs: [],
              steps: [{ step_id: "s1", action: "Run" }],
              assertions: next.assertions,
            },
            manifest_yaml: "",
            package_sha256: next.pkgSha,
            layout: "flat",
            required_resources: ["solver_compute"],
            lease_token: "lease_tok",
            lease_generation: 1,
            lease_expires_at: new Date(Date.now() + 120_000).toISOString(),
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname.startsWith("/api/workers/packages/")) {
      if (url.pathname.endsWith("a".repeat(64))) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            package: {
              package_sha256: "a".repeat(64),
              files: {
                "scenario.py": buildFemVortexScenarioScript(1.0, 1.0),
                "reference.mx3": mx3LargeCompressible,
              },
            },
          }),
        );
        return;
      }
      if (url.pathname.endsWith("b".repeat(64))) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            package: {
              package_sha256: "b".repeat(64),
              // Intentional 48 nm span vs 40 nm reference OVF -> fail-closed ValueError inside container!
              files: {
                "scenario.py": buildFemVortexScenarioScriptWithSpans(48.0e-9, 20.0e-9, 5.0e-9),
                "reference.mx3": mx3Small,
              },
            },
          }),
        );
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          package: {
            package_sha256: "c".repeat(64),
            files: {
              "scenario.py": buildFemVortexScenarioScript(1.0, 1.0),
              "reference.mx3": mx3Incompressible,
            },
          },
        }),
      );
      return;
    }

    const provPostMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/provision$/);
    if (req.method === "POST" && provPostMatch) {
      const attemptId = decodeURIComponent(provPostMatch[1]!);
      const body = JSON.parse(rawBody.toString("utf8")) as {
        mode?: string;
        checkout_id?: string;
        exec_payload?: {
          script_rel_path?: string;
          files?: Array<{ path: string; content_base64: string }>;
          env?: Record<string, string>;
          timeout_s?: number;
        };
      };
      jobCounter += 1;
      const jobId = `pjob_${jobCounter}`;
      const ephDir = path.join(containerSimRoot, attemptId);

      if (body.mode === "reuse_or_build" || body.mode === "rebuild") {
        mkdirSync(ephDir, { recursive: true });
        provisionJobs.set(jobId, {
          status: "ready",
          error: null,
          result: {
            checkout_id: body.checkout_id ?? "master",
            branch: "master",
            commit_sha: "224567c6d85b4cde4b8cb84ebfcd385019dbde6d",
            compose_project: "fullmag-master",
            reused_running_group: true,
            target_url: "http://127.0.0.1:18080",
            backend_api_url: "http://127.0.0.1:18080",
            backend_container: "fullmag-master-backend-1",
            ephemeral_dir: ephDir,
            results_dir: path.join(ephDir, "results"),
            temp_dir: path.join(ephDir, "temp"),
          },
        });
        res.writeHead(202, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ job: { job_id: jobId, status: "ready" } }));
        return;
      }

      if (body.mode === "cleanup") {
        rmSync(ephDir, { recursive: true, force: true });
        provisionJobs.set(jobId, {
          status: "ready",
          error: null,
          result: { cleaned: true, detached_network: false },
        });
        res.writeHead(202, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ job: { job_id: jobId, status: "ready" } }));
        return;
      }

      if (body.mode === "exec_solver") {
        // Mirror exact Hub server.ts:3848-3873 validation!
        const rawFiles = Array.isArray(body.exec_payload?.files) ? body.exec_payload!.files! : [];
        if (rawFiles.length === 0 || rawFiles.length > 256) {
          execSolver400Count += 1;
          res.writeHead(400, { "Content-Type": "application/json" });
          res.end(
            JSON.stringify({
              error: {
                code: "VALIDATION_ERROR",
                message: `exec_payload.files musi zawierać 1..256 plików (otrzymano ${rawFiles.length}).`,
              },
            }),
          );
          return;
        }
        let totalDecoded = 0;
        for (const f of rawFiles) {
          const buf = Buffer.from(f.content_base64, "base64");
          totalDecoded += buf.byteLength;
          if (totalDecoded > 10 * 1024 * 1024) {
            execSolver400Count += 1;
            res.writeHead(400, { "Content-Type": "application/json" });
            res.end(
              JSON.stringify({
                error: {
                  code: "VALIDATION_ERROR",
                  message: "Łączny rozmiar plików w exec_payload przekracza 10 MiB.",
                },
              }),
            );
            return;
          }
        }

        // Stage files into isolated container ephemeral root
        for (const f of rawFiles) {
          const dest = path.join(ephDir, f.path);
          mkdirSync(path.dirname(dest), { recursive: true });
          writeFileSync(dest, Buffer.from(f.content_base64, "base64"));
        }
        const outDir = path.join(ephDir, "output");
        const tempDir = path.join(ephDir, "temp");
        mkdirSync(outDir, { recursive: true });
        mkdirSync(tempDir, { recursive: true });

        const cleanEnv: Record<string, string> = {
          PATH: process.env.PATH ?? "/usr/bin:/bin",
        };
        for (const [k, v] of Object.entries(body.exec_payload?.env ?? {})) {
          if (!EXEC_SOLVER_SAFE_ENV_RE.test(k)) continue;
          if (typeof v !== "string" || v.length > 8192 || v.includes("\0")) continue;
          if (k === "TESTLAB_OUTPUT_DIR" || k === "TESTLAB_PACKAGE_DIR" || k === "TESTLAB_FIXTURES_DIR") {
            continue;
          }
          cleanEnv[k] = v;
        }
        cleanEnv.HOME = ephDir;
        cleanEnv.TMPDIR = tempDir;
        cleanEnv.TESTLAB_OUTPUT_DIR = outDir;
        cleanEnv.TESTLAB_PACKAGE_DIR = path.join(ephDir, "package");
        cleanEnv.TESTLAB_FIXTURES_DIR = path.join(ephDir, "package", "fixtures");
        cleanEnv.PYTHONUNBUFFERED = "1";

        let simExitCode = 0;
        let simStdout = "";
        let simStderr = "";
        try {
          simStdout = execFileSync(
            "python3",
            [
              "-B",
              path.join(ephDir, "_testlab_supervisor.py"),
              path.join(ephDir, "package", body.exec_payload?.script_rel_path ?? "scenario.py"),
              path.join(ephDir, "_rusage.json"),
            ],
            { cwd: outDir, env: cleanEnv, encoding: "utf8", timeout: 30_000 },
          );
        } catch (err: unknown) {
          const e = err as { status?: number; stdout?: string; stderr?: string; message?: string };
          simExitCode = typeof e.status === "number" ? e.status : 1;
          simStdout = e.stdout ?? "";
          simStderr = e.stderr ?? e.message ?? "";
        }

        const rusagePath = path.join(ephDir, "_rusage.json");
        const rusage = existsSync(rusagePath)
          ? (JSON.parse(readFileSync(rusagePath, "utf8")) as Record<string, unknown>)
          : null;
        const outputFiles = collectContainerOutputFiles(outDir);

        provisionJobs.set(jobId, {
          status: "ready",
          error: null,
          result: {
            exit_code: simExitCode,
            duration_ms: 25,
            target_confirmed_stopped: true,
            stdout: simStdout,
            stderr: simStderr,
            rusage,
            output_files: outputFiles,
          },
        });
        res.writeHead(202, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ job: { job_id: jobId, status: "ready" } }));
        return;
      }
    }

    const provGetMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/provision\/([^/]+)$/);
    if (req.method === "GET" && provGetMatch) {
      const jobId = decodeURIComponent(provGetMatch[2]!);
      const job = provisionJobs.get(jobId);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          job: {
            job_id: jobId,
            status: job?.status ?? "failed",
            result: job?.result ?? null,
            error: job?.error ?? null,
          },
        }),
      );
      return;
    }

    const streamMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts-stream$/);
    if (req.method === "PUT" && streamMatch) {
      const attemptId = decodeURIComponent(streamMatch[1]!);
      const relPath = url.searchParams.get("path") ?? "";
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt.get(attemptId)!.set(relPath, rawBody);
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          artifact: {
            artifact_id: `art_${relPath}`,
            attempt_id: attemptId,
            relative_path: relPath,
            size_bytes: rawBody.length,
            sha256: createHash("sha256").update(rawBody).digest("hex"),
          },
        }),
      );
      return;
    }
    const artMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
    if (req.method === "POST" && artMatch) {
      const attemptId = decodeURIComponent(artMatch[1]!);
      const parsed = JSON.parse(rawBody.toString("utf8")) as {
        relative_path: string;
        content_base64: string;
      };
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt
        .get(attemptId)!
        .set(parsed.relative_path, Buffer.from(parsed.content_base64, "base64"));
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ artifact: { relative_path: parsed.relative_path } }));
      return;
    }
    const completeMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
    if (req.method === "POST" && completeMatch) {
      const attemptId = decodeURIComponent(completeMatch[1]!);
      completions.set(attemptId, JSON.parse(rawBody.toString("utf8")) as WorkerCompleteAttemptRequest);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ run: { lab_run_id: `run_${attemptId}` } }));
      return;
    }

    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ attempt: { cancel_requested: false }, events: [], logs: [], stage: {} }));
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const port = (server.address() as { port: number }).port;
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    const adapter = new ProcessSolverTargetAdapter({
      samplePeriodMs: 50,
      baselineScratchDir,
      mumax3: { oracleOvfCacheDir: cacheDir },
    });
    const loop = createSolverRunnerLoop({
      baseUrl,
      workerId: "w-container-field3d",
      gpuDevices: [],
      adapter,
    });

    while (await loop.runOnce()) {
      // drain all 3 container attempts
    }

    assert.equal(execSolver400Count, 0, "exec_solver must never violate Hub's 10 MiB / 256-file cap");

    // 1. Multi-assertion (>10 MiB raw compressible OVF + baseline Zarr scratch directory)
    const multiComp = completions.get("att_container_multi");
    assert.ok(multiComp, "Expected completion for att_container_multi");
    assert.equal(multiComp.status, "completed");
    assert.equal(multiComp.solver_completed, true);
    const multiFiles = uploadedByAttempt.get("att_container_multi")!;
    assert.ok(multiFiles?.has("field3d_comparison.json"), "Missing field3d_comparison.json in container multi");
    for (const slice of ["field3d_slice_xy.png", "field3d_slice_xz.png", "field3d_slice_yz.png"]) {
      assert.equal(multiFiles.has(slice), true, `Missing ${slice} in container multi`);
    }
    for (const rel of multiFiles.keys()) {
      assert.equal(rel.includes(".zarr"), false, `Raw Zarr leaked: ${rel}`);
      assert.equal(rel.startsWith("_field3d_"), false, `Internal file leaked: ${rel}`);
    }
    const multiDoc = JSON.parse(multiFiles.get("field3d_comparison.json")!.toString("utf8")) as {
      by_assertion: Record<
        string,
        { rel_l2_global: number; reference_kind: string; volume_overlap_ratio: number }
      >;
    };
    assert.equal(multiDoc.by_assertion.f3d_large_ovf?.reference_kind, "ovf2");
    assert.ok((multiDoc.by_assertion.f3d_large_ovf?.rel_l2_global ?? 1) < 0.02);
    assert.equal(multiDoc.by_assertion.f3d_baseline_dir?.reference_kind, "fem");
    assert.ok((multiDoc.by_assertion.f3d_baseline_dir?.rel_l2_global ?? 1) < 1e-10);

    // 2. Fail-closed comparator error inside container preserves solverCompleted=true and records FIELD3D_COMPARATOR_FAILED
    const failComp = completions.get("att_container_fail_closed");
    assert.ok(failComp, "Expected completion for att_container_fail_closed");
    assert.equal(failComp.solver_completed, true, "Comparator error must not corrupt solver exitCode");
    assert.equal(failComp.fidelity_status, "diverged");
    assert.equal(
      (failComp.fidelity_checks ?? []).some((c) => c.check_id === "FIELD3D_COMPARATOR_FAILED" && c.passed === false),
      true,
      "Expected FIELD3D_COMPARATOR_FAILED fidelity check on container comparator failure",
    );
    const failFiles = uploadedByAttempt.get("att_container_fail_closed")!;
    assert.equal(failFiles.has("_field3d_error.json"), false);

    // 3. Incompressible >10 MiB invalid reference does not trigger HTTP 400 on exec_solver; records FIELD3D_COMPARATOR_FAILED cleanly
    const incComp = completions.get("att_container_incompressible");
    assert.ok(incComp, "Expected completion for att_container_incompressible");
    assert.equal(incComp.solver_completed, true);
    assert.equal(incComp.fidelity_status, "diverged");
    assert.equal(
      (incComp.fidelity_checks ?? []).some((c) => c.check_id === "FIELD3D_COMPARATOR_FAILED" && c.passed === false),
      true,
      "Expected FIELD3D_COMPARATOR_FAILED when incompressible reference cannot be compared",
    );
    const incFiles = uploadedByAttempt.get("att_container_incompressible")!;
    for (const rel of incFiles.keys()) {
      assert.equal(rel.includes(".zarr"), false);
      assert.equal(rel.startsWith("_field3d_"), false);
    }
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});

test("container exec_solver preserves final_field.zarr.tar.zst on exit_code != 0 with retain_raw_field_archive='on_failure' and on 'always', without leaking on clean 'on_failure' or 'never'", async () => {
  const provisionerModUrl = new URL(
    "../../../adapters/fullmag-provisioner/server.mjs",
    import.meta.url,
  ).href;
  const { EXEC_SOLVER_STAGE_SCRIPT, EXEC_SOLVER_COLLECT_SCRIPT } = (await import(
    provisionerModUrl
  )) as {
    EXEC_SOLVER_STAGE_SCRIPT: string;
    EXEC_SOLVER_COLLECT_SCRIPT: string;
  };

  const tmpRoot = mkdtempSync(path.join(os.tmpdir(), "fmv-cont-retain-zarr-"));
  const cacheDir = path.join(tmpRoot, "oracle-ovf-cache");
  const containerSimRoot = path.join(tmpRoot, "sim-container-fs");
  mkdirSync(cacheDir, { recursive: true });
  mkdirSync(containerSimRoot, { recursive: true });

  const mx3Small = "SetGridsize(40, 20, 5)\n// container retain test\n";
  const mx3SmallSha = createHash("sha256").update(mx3Small, "utf8").digest("hex");
  const smallOvfBuf = makeVortexOvf2Binary8({
    nx: 40,
    ny: 20,
    nz: 5,
    lx: 40.0e-9,
    ly: 20.0e-9,
    lz: 5.0e-9,
    origin: [0.0, 0.0, 0.0],
  });
  const smallCachedOvf = path.join(cacheDir, mx3SmallSha, "final_m.ovf");
  mkdirSync(path.dirname(smallCachedOvf), { recursive: true });
  writeFileSync(smallCachedOvf, smallOvfBuf);

  const uploadedByAttempt = new Map<string, Map<string, Buffer>>();
  const completions = new Map<string, WorkerCompleteAttemptRequest>();
  const provisionJobs = new Map<
    string,
    { status: "ready" | "failed"; result: Record<string, unknown> | null; error: string | null }
  >();
  let jobCounter = 0;

  type RetainCase = {
    attemptId: string;
    retainPolicy: "never" | "on_failure" | "always";
    failExit: boolean;
  };
  const queue: RetainCase[] = [
    { attemptId: "att_cont_retain_never_err", retainPolicy: "never", failExit: true },
    { attemptId: "att_cont_retain_on_fail_ok", retainPolicy: "on_failure", failExit: false },
    { attemptId: "att_cont_retain_on_fail_err", retainPolicy: "on_failure", failExit: true },
    { attemptId: "att_cont_retain_always_ok", retainPolicy: "always", failExit: false },
  ];

  const EXEC_SOLVER_SAFE_ENV_RE =
    /^(?:FULLMAGVALID_[A-Z0-9_]+|TESTLAB_[A-Z0-9_]+|CUDA_VISIBLE_DEVICES|NVIDIA_VISIBLE_DEVICES|PYTHONUNBUFFERED)$/;

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const chunks: Buffer[] = [];
    for await (const chunk of req) {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
    }
    const rawBody = Buffer.concat(chunks);

    if (req.method === "POST" && url.pathname === "/api/workers/register") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ worker: { worker_id: "w-cont-retain" } }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/workers/claim") {
      const next = queue.shift();
      if (!next) {
        res.writeHead(204);
        res.end();
        return;
      }
      const pkgSha = next.failExit ? "e".repeat(64) : "d".repeat(64);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          assignment: {
            attempt_id: next.attemptId,
            lab_run_id: `run_${next.attemptId}`,
            scenario_id: "sc-cont-retain",
            version_id: "v1",
            mode: "solver_headless",
            ui_scope: null,
            target_checkout: "master",
            evidence_tier: "runtime_solver",
            environment: {
              environment_id: "env-docker-fullmag",
              label: "Fullmag Docker",
              worker_type: "runner-solver",
              capabilities: ["python3", "cpu", "fullmag-checkout-provision"],
            },
            requested_profile: "fullmag-fem-cpu",
            requested_solver_spec: {
              engine: "fullmag",
              discretization: "fem",
              device: "cpu",
              precision: "double",
            },
            timeout_s: 30,
            manifest: {
              schema_version: "testlab/v1",
              scenario_id: "sc-cont-retain",
              title: "Container Retain Raw Field Archive",
              mode: "solver_headless",
              entrypoint: "scenario.py",
              target: "local",
              profile: "fullmag-fem-cpu",
              timeout_s: 30,
              inputs: [],
              steps: [{ step_id: "s1", action: "Run" }],
              assertions: [
                {
                  assertion_id: "f3d_retain",
                  kind: "field3d.close",
                  quantity: "m",
                  baseline_source: "oracle_mumax3",
                  invariance: "none",
                  max_rel_l2_interior: 0.05,
                  interior_margin_cells: 1.0,
                  retain_raw_field_archive: next.retainPolicy,
                },
              ],
            },
            manifest_yaml: "",
            package_sha256: pkgSha,
            layout: "flat",
            required_resources: ["solver_compute"],
            lease_token: "lease_tok",
            lease_generation: 1,
            lease_expires_at: new Date(Date.now() + 120_000).toISOString(),
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname.startsWith("/api/workers/packages/")) {
      const isFail = url.pathname.endsWith("e".repeat(64));
      const baseScript = buildFemVortexScenarioScript(1.0, 1.0);
      const scenarioPy = isFail
        ? `${baseScript}\nimport sys as _sys\n_sys.exit(2)\n`
        : baseScript;
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          package: {
            package_sha256: isFail ? "e".repeat(64) : "d".repeat(64),
            files: {
              "scenario.py": scenarioPy,
              "reference.mx3": mx3Small,
            },
          },
        }),
      );
      return;
    }
    const provPostMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/provision$/);
    if (req.method === "POST" && provPostMatch) {
      const attemptId = decodeURIComponent(provPostMatch[1]!);
      const body = JSON.parse(rawBody.toString("utf8")) as {
        mode?: string;
        checkout_id?: string;
        exec_payload?: {
          script_rel_path?: string;
          files?: Array<{ path: string; content_base64: string }>;
          env?: Record<string, string>;
        };
      };
      jobCounter += 1;
      const jobId = `pjob_ret_${jobCounter}`;
      const ephDir = path.join(containerSimRoot, attemptId);

      if (body.mode === "reuse_or_build" || body.mode === "rebuild") {
        mkdirSync(ephDir, { recursive: true });
        provisionJobs.set(jobId, {
          status: "ready",
          error: null,
          result: {
            checkout_id: body.checkout_id ?? "master",
            branch: "master",
            commit_sha: "224567c6d85b4cde4b8cb84ebfcd385019dbde6d",
            compose_project: "fullmag-master",
            reused_running_group: true,
            target_url: "http://127.0.0.1:18080",
            backend_api_url: "http://127.0.0.1:18080",
            backend_container: "fullmag-master-backend-1",
            ephemeral_dir: ephDir,
            results_dir: path.join(ephDir, "results"),
            temp_dir: path.join(ephDir, "temp"),
          },
        });
        res.writeHead(202, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ job: { job_id: jobId, status: "ready" } }));
        return;
      }
      if (body.mode === "cleanup") {
        rmSync(ephDir, { recursive: true, force: true });
        provisionJobs.set(jobId, {
          status: "ready",
          error: null,
          result: { cleaned: true, detached_network: false },
        });
        res.writeHead(202, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ job: { job_id: jobId, status: "ready" } }));
        return;
      }
      if (body.mode === "exec_solver") {
        execFileSync("python3", ["-B", "-c", EXEC_SOLVER_STAGE_SCRIPT, ephDir], {
          input: JSON.stringify({ files: body.exec_payload?.files ?? [] }),
          encoding: "utf8",
          timeout: 15_000,
          maxBuffer: 16 * 1024 * 1024,
        });
        const outDir = path.join(ephDir, "output");
        const cleanEnv: Record<string, string> = {
          PATH: process.env.PATH ?? "/usr/bin:/bin",
        };
        for (const [k, v] of Object.entries(body.exec_payload?.env ?? {})) {
          if (!EXEC_SOLVER_SAFE_ENV_RE.test(k)) continue;
          if (typeof v !== "string" || v.length > 8192 || v.includes("\0")) continue;
          if (k === "TESTLAB_OUTPUT_DIR" || k === "TESTLAB_PACKAGE_DIR" || k === "TESTLAB_FIXTURES_DIR") {
            continue;
          }
          cleanEnv[k] = v;
        }
        cleanEnv.HOME = ephDir;
        cleanEnv.TMPDIR = path.join(ephDir, "temp");
        cleanEnv.TESTLAB_OUTPUT_DIR = outDir;
        cleanEnv.TESTLAB_PACKAGE_DIR = path.join(ephDir, "package");
        cleanEnv.TESTLAB_FIXTURES_DIR = path.join(ephDir, "package", "fixtures");
        cleanEnv.PYTHONUNBUFFERED = "1";

        let simExitCode = 0;
        let simStdout = "";
        let simStderr = "";
        try {
          simStdout = execFileSync(
            "python3",
            [
              "-B",
              path.join(ephDir, "_testlab_supervisor.py"),
              path.join(ephDir, "package", body.exec_payload?.script_rel_path ?? "scenario.py"),
              path.join(ephDir, "_rusage.json"),
            ],
            { cwd: outDir, env: cleanEnv, encoding: "utf8", timeout: 30_000 },
          );
        } catch (err: unknown) {
          const e = err as { status?: number; stdout?: string; stderr?: string; message?: string };
          simExitCode = typeof e.status === "number" ? e.status : 1;
          simStdout = e.stdout ?? "";
          simStderr = e.stderr ?? e.message ?? "";
        }

        const rawCollect = execFileSync(
          "python3",
          ["-B", "-c", EXEC_SOLVER_COLLECT_SCRIPT, ephDir],
          { encoding: "utf8", timeout: 15_000, maxBuffer: 16 * 1024 * 1024 },
        );
        const collected = JSON.parse(rawCollect) as {
          rusage: Record<string, unknown> | null;
          output_files: Array<{ path: string; content_base64: string }>;
        };
        // Immediately destroy ephemeralDir before worker processes outputFiles (mirrors container isolation!)
        rmSync(ephDir, { recursive: true, force: true });

        provisionJobs.set(jobId, {
          status: "ready",
          error: null,
          result: {
            exit_code: simExitCode,
            duration_ms: 20,
            target_confirmed_stopped: true,
            stdout: simStdout,
            stderr: simStderr,
            rusage: collected.rusage,
            output_files: collected.output_files,
          },
        });
        res.writeHead(202, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ job: { job_id: jobId, status: "ready" } }));
        return;
      }
    }
    const provGetMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/provision\/([^/]+)$/);
    if (req.method === "GET" && provGetMatch) {
      const jobId = decodeURIComponent(provGetMatch[2]!);
      const job = provisionJobs.get(jobId);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          job: {
            job_id: jobId,
            status: job?.status ?? "failed",
            result: job?.result ?? null,
            error: job?.error ?? null,
          },
        }),
      );
      return;
    }
    const streamMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts-stream$/);
    if (req.method === "PUT" && streamMatch) {
      const attemptId = decodeURIComponent(streamMatch[1]!);
      const relPath = url.searchParams.get("path") ?? "";
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt.get(attemptId)!.set(relPath, rawBody);
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          artifact: {
            artifact_id: `art_${relPath}`,
            attempt_id: attemptId,
            relative_path: relPath,
            size_bytes: rawBody.length,
            sha256: createHash("sha256").update(rawBody).digest("hex"),
          },
        }),
      );
      return;
    }
    const artMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
    if (req.method === "POST" && artMatch) {
      const attemptId = decodeURIComponent(artMatch[1]!);
      const parsed = JSON.parse(rawBody.toString("utf8")) as {
        relative_path: string;
        content_base64: string;
      };
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt
        .get(attemptId)!
        .set(parsed.relative_path, Buffer.from(parsed.content_base64, "base64"));
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ artifact: { relative_path: parsed.relative_path } }));
      return;
    }
    const completeMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
    if (req.method === "POST" && completeMatch) {
      const attemptId = decodeURIComponent(completeMatch[1]!);
      completions.set(attemptId, JSON.parse(rawBody.toString("utf8")) as WorkerCompleteAttemptRequest);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ run: { lab_run_id: `run_${attemptId}` } }));
      return;
    }
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ attempt: { cancel_requested: false }, events: [], logs: [], stage: {} }));
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const baseUrl = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
  try {
    const adapter = new ProcessSolverTargetAdapter({
      samplePeriodMs: 50,
      mumax3: { oracleOvfCacheDir: cacheDir },
    });
    const loop = createSolverRunnerLoop({
      baseUrl,
      workerId: "w-cont-retain",
      gpuDevices: [],
      adapter,
    });
    while (await loop.runOnce()) {
      // drain all 4 container retention cases
    }

    assert.equal(
      uploadedByAttempt.get("att_cont_retain_never_err")?.has("final_field.zarr.tar.zst"),
      false,
      "retain_raw_field_archive='never' must not upload final_field.zarr.tar.zst",
    );
    assert.equal(
      uploadedByAttempt.get("att_cont_retain_on_fail_ok")?.has("final_field.zarr.tar.zst"),
      false,
      "retain_raw_field_archive='on_failure' on clean exit_code=0 must not upload final_field.zarr.tar.zst",
    );
    assert.equal(
      uploadedByAttempt.get("att_cont_retain_on_fail_err")?.has("final_field.zarr.tar.zst"),
      true,
      "Expected final_field.zarr.tar.zst on container exit_code!=0 with retain_raw_field_archive='on_failure'",
    );
    assert.equal(
      uploadedByAttempt.get("att_cont_retain_always_ok")?.has("final_field.zarr.tar.zst"),
      true,
      "Expected final_field.zarr.tar.zst on container exit_code=0 with retain_raw_field_archive='always'",
    );

    for (const retainedId of ["att_cont_retain_on_fail_err", "att_cont_retain_always_ok"]) {
      const files = uploadedByAttempt.get(retainedId)!;
      const tarZst = files.get("final_field.zarr.tar.zst")!;
      const tarText = zstdDecompressSync(tarZst).toString("latin1");
      assert.ok(tarText.includes(".zarray"), `Expected .zarray inside ${retainedId} archive`);
      assert.ok(tarText.includes("fem_mesh_ir.json"), `Expected fem_mesh_ir.json inside ${retainedId} archive`);
      assert.ok(tarText.includes("metadata.json"), `Expected metadata.json inside ${retainedId} archive`);
      for (const rel of files.keys()) {
        assert.equal(rel.startsWith("_retained_"), false, `Internal staging archive leaked: ${rel}`);
      }
    }
    assert.equal(completions.get("att_cont_retain_on_fail_err")?.status, "failed");
    assert.equal(completions.get("att_cont_retain_always_ok")?.status, "completed");
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});

test("ProcessSolverTargetAdapter baseline_variant campaign automatically retains final_field.zarr.tar.zst on baseline attempt and downloads/extracts it from Hub on candidate variants", async () => {
  const tmpRoot = mkdtempSync(path.join(os.tmpdir(), "fmv-bv-hub-transport-"));
  const uploadedByAttempt = new Map<string, Map<string, Buffer>>();
  const completions = new Map<string, WorkerCompleteAttemptRequest>();

  const queue = [
    {
      attemptId: "att_bv_baseline",
      labRunId: "run_bv_baseline",
      variantId: "fem-cpu-base",
      isBaseline: true,
      pkgSha: "1".repeat(64),
    },
    {
      attemptId: "att_bv_candidate",
      labRunId: "run_bv_candidate",
      variantId: "fem-gpu-cand",
      isBaseline: false,
      pkgSha: "2".repeat(64),
    },
  ];

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const chunks: Buffer[] = [];
    for await (const chunk of req) {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
    }
    const rawBody = Buffer.concat(chunks);

    if (req.method === "POST" && url.pathname === "/api/workers/register") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ worker: { worker_id: "w-bv-hub" } }));
      return;
    }
    if (req.method === "POST" && url.pathname === "/api/workers/claim") {
      const next = queue.shift();
      if (!next) {
        res.writeHead(204);
        res.end();
        return;
      }
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          assignment: {
            attempt_id: next.attemptId,
            lab_run_id: next.labRunId,
            scenario_id: "sc-bv-hub-field3d",
            version_id: "v1",
            campaign_id: "camp_bv_1",
            campaign_baseline_run_id: "run_bv_baseline",
            is_campaign_baseline: next.isBaseline,
            mode: "solver_headless",
            ui_scope: null,
            environment: {
              environment_id: "env-local",
              label: "Local",
              worker_type: "runner-solver",
              capabilities: ["python3", "cpu"],
            },
            requested_profile: "fullmag-fem-cpu",
            requested_solver_spec: {
              engine: "fullmag",
              variant_id: next.variantId,
              discretization: "fem",
              device: "cpu",
              precision: "double",
            },
            timeout_s: 30,
            manifest: {
              schema_version: "testlab/v1",
              scenario_id: "sc-bv-hub-field3d",
              title: "Baseline Variant Hub Field3D Transport",
              mode: "solver_headless",
              entrypoint: "scenario.py",
              target: "local",
              profile: "fullmag-fem-cpu",
              timeout_s: 30,
              inputs: [],
              steps: [{ step_id: "s1", action: "Run" }],
              assertions: [
                {
                  assertion_id: "f3d_bv_parity",
                  kind: "field3d.close",
                  quantity: "m",
                  baseline_source: "baseline_variant",
                  invariance: "discrete_group",
                  max_rel_l2_interior: 0.01,
                  interior_margin_cells: 1.0,
                  retain_raw_field_archive: "never",
                },
              ],
            },
            manifest_yaml: "",
            package_sha256: next.pkgSha,
            layout: "flat",
            required_resources: ["solver_compute"],
            lease_token: "lease_tok",
            lease_generation: 1,
            lease_expires_at: new Date(Date.now() + 120_000).toISOString(),
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname.startsWith("/api/workers/packages/")) {
      const isBase = url.pathname.endsWith("1".repeat(64));
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          package: {
            package_sha256: isBase ? "1".repeat(64) : "2".repeat(64),
            files: {
              // Baseline has polarity=+1, chirality=+1; candidate has opposite polarity=-1, chirality=-1 (matched via discrete_group!)
              "scenario.py": isBase
                ? buildFemVortexScenarioScript(1.0, 1.0)
                : buildFemVortexScenarioScript(-1.0, -1.0),
            },
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/runs/run_bv_baseline") {
      const baseFiles = uploadedByAttempt.get("att_bv_baseline") ?? new Map<string, Buffer>();
      const artifacts = [...baseFiles.entries()].map(([rel, buf]) => ({
        artifact_id: `art_${rel}`,
        attempt_id: "att_bv_baseline",
        relative_path: rel,
        content_type: "application/octet-stream",
        size_bytes: buf.length,
        sha256: createHash("sha256").update(buf).digest("hex"),
        producer: "worker",
        created_at: new Date().toISOString(),
      }));
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          run: {
            lab_run_id: "run_bv_baseline",
            status: "completed",
            verdict: "passed",
            attempts: [
              {
                attempt_id: "att_bv_baseline",
                lab_run_id: "run_bv_baseline",
                attempt_number: 1,
                status: "completed",
                verdict: "passed",
                artifacts,
              },
            ],
          },
        }),
      );
      return;
    }
    if (req.method === "GET" && url.pathname === "/api/attempts/att_bv_baseline/artifacts") {
      const baseFiles = uploadedByAttempt.get("att_bv_baseline") ?? new Map<string, Buffer>();
      const artifacts = [...baseFiles.entries()].map(([rel, buf]) => ({
        artifact_id: `art_${rel}`,
        attempt_id: "att_bv_baseline",
        relative_path: rel,
        content_type: "application/octet-stream",
        size_bytes: buf.length,
        sha256: createHash("sha256").update(buf).digest("hex"),
        producer: "worker",
        created_at: new Date().toISOString(),
      }));
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ artifacts }));
      return;
    }
    const getArtMatch = url.pathname.match(/^\/api\/attempts\/([^/]+)\/artifacts\/(.+)$/);
    if (req.method === "GET" && getArtMatch) {
      const attId = decodeURIComponent(getArtMatch[1]!);
      const relPath = decodeURIComponent(getArtMatch[2]!);
      const buf = uploadedByAttempt.get(attId)?.get(relPath);
      if (!buf) {
        res.writeHead(404, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: "Not found" }));
        return;
      }
      res.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Length": buf.length,
      });
      res.end(buf);
      return;
    }
    const streamMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts-stream$/);
    if (req.method === "PUT" && streamMatch) {
      const attemptId = decodeURIComponent(streamMatch[1]!);
      const relPath = url.searchParams.get("path") ?? "";
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt.get(attemptId)!.set(relPath, rawBody);
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          artifact: {
            artifact_id: `art_${relPath}`,
            attempt_id: attemptId,
            relative_path: relPath,
            size_bytes: rawBody.length,
            sha256: createHash("sha256").update(rawBody).digest("hex"),
          },
        }),
      );
      return;
    }
    const artMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/artifacts$/);
    if (req.method === "POST" && artMatch) {
      const attemptId = decodeURIComponent(artMatch[1]!);
      const parsed = JSON.parse(rawBody.toString("utf8")) as {
        relative_path: string;
        content_base64: string;
      };
      if (!uploadedByAttempt.has(attemptId)) uploadedByAttempt.set(attemptId, new Map());
      uploadedByAttempt
        .get(attemptId)!
        .set(parsed.relative_path, Buffer.from(parsed.content_base64, "base64"));
      res.writeHead(201, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ artifact: { relative_path: parsed.relative_path } }));
      return;
    }
    const completeMatch = url.pathname.match(/^\/api\/workers\/attempts\/([^/]+)\/complete$/);
    if (req.method === "POST" && completeMatch) {
      const attemptId = decodeURIComponent(completeMatch[1]!);
      completions.set(attemptId, JSON.parse(rawBody.toString("utf8")) as WorkerCompleteAttemptRequest);
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ run: { lab_run_id: `run_${attemptId}` } }));
      return;
    }
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ attempt: { cancel_requested: false }, events: [], logs: [], stage: {} }));
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
  const baseUrl = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
  try {
    const adapter = new ProcessSolverTargetAdapter({
      samplePeriodMs: 50,
      hubBaseUrl: baseUrl,
    });
    const loop = createSolverRunnerLoop({
      baseUrl,
      workerId: "w-bv-hub",
      gpuDevices: [],
      adapter,
    });
    while (await loop.runOnce()) {
      // run baseline then candidate
    }

    // 1. Baseline attempt retained & uploaded final_field.zarr.tar.zst (even though retain_raw_field_archive='never' and exitCode=0!)
    const baseUploads = uploadedByAttempt.get("att_bv_baseline")!;
    assert.ok(
      baseUploads?.has("final_field.zarr.tar.zst"),
      "Baseline variant attempt must automatically upload final_field.zarr.tar.zst for field3d.close",
    );
    assert.equal(baseUploads.has("field3d_comparison.json"), false);
    assert.equal(completions.get("att_bv_baseline")?.status, "completed");
    assert.notEqual(completions.get("att_bv_baseline")?.fidelity_status, "diverged");

    // 2. Candidate attempt downloaded final_field.zarr.tar.zst from Hub, extracted .zarr + fem_mesh_ir.json + metadata.json,
    // compared via fullmagvalid_field3d.py, and did NOT re-upload final_field.zarr.tar.zst (retain_raw_field_archive='never')!
    const candUploads = uploadedByAttempt.get("att_bv_candidate")!;
    assert.equal(
      candUploads?.has("field3d_comparison.json"),
      true,
      "Candidate variant attempt must produce field3d_comparison.json from Hub baseline_variant Zarr archive",
    );
    assert.equal(candUploads.has("final_field.zarr.tar.zst"), false);
    for (const slice of ["field3d_slice_xy.png", "field3d_slice_xz.png", "field3d_slice_yz.png"]) {
      assert.equal(candUploads.has(slice), true, `Missing ${slice} on candidate variant`);
    }
    const report = JSON.parse(candUploads.get("field3d_comparison.json")!.toString("utf8")) as {
      candidate_kind: string;
      reference_kind: string;
      rel_l2_global: number;
      rel_l2_interior: number;
      volume_overlap_ratio: number;
    };
    assert.equal(report.candidate_kind, "fem");
    assert.equal(report.reference_kind, "fem");
    assert.ok(report.rel_l2_global < 1.0e-10, `Expected near-zero FEM vs FEM Zarr error, got ${report.rel_l2_global}`);
    assert.ok(report.volume_overlap_ratio > 0.999);
    assert.equal(completions.get("att_bv_candidate")?.status, "completed");
    assert.notEqual(completions.get("att_bv_candidate")?.fidelity_status, "diverged");
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});
