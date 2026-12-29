import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import {
  STUDY_TEMPLATES,
  SUPPORTED_TEMPLATE_SOLVERS,
  estimateFor,
  templateScript,
  templateScriptFileName,
  templateVariant,
} from "./templates";
import { TEMPLATE_SCRIPTS, TEMPLATE_SCRIPTS_BY_SOLVER } from "./templateScripts";
import type { ComputeEnvironment } from "./types";

const template = (id: string) => {
  const found = STUDY_TEMPLATES.find((t) => t.id === id);
  if (!found) throw new Error(`missing template ${id}`);
  return found;
};

const gpuHost = (vramGb: number): ComputeEnvironment => ({
  gpus: [{ name: "RTX 4090", vramTotalBytes: vramGb * 1e9, vramFreeBytes: vramGb * 1e9 }],
  cpuThreads: 32,
  preferredBackend: "cuda",
  warnings: [],
  runtimeLanes: [
    { backend: "FDM", device: "GPU", availability: "available", precisions: ["double"] },
    { backend: "FDM", device: "CPU", availability: "available", precisions: ["double"] },
  ],
});

const cpuHost = (threads: number): ComputeEnvironment => ({
  gpus: [],
  cpuThreads: threads,
  preferredBackend: "cpu",
  warnings: [],
  runtimeLanes: [
    { backend: "FDM", device: "CPU", availability: "available", precisions: ["double"] },
  ],
});

describe("STUDY_TEMPLATES", () => {
  it("ships the eight studies with unique ids", () => {
    expect(STUDY_TEMPLATES).toHaveLength(8);
    expect(new Set(STUDY_TEMPLATES.map((t) => t.id)).size).toBe(8);
  });
});

describe("template documentation links", () => {
  // The links are only worth showing while the page exists in the docs source.
  const docsSource = new URL("../../../../../../public_docs/site/", import.meta.url);

  it("point at pages that exist in the Sphinx source", () => {
    for (const t of STUDY_TEMPLATES) {
      expect(t.docsPage.endsWith(".html"), t.id).toBe(true);
      const source = new URL(t.docsPage.replace(/\.html$/, ".md"), docsSource);
      expect(existsSync(source), `${t.id} -> ${t.docsPage}`).toBe(true);
    }
  });
});

describe("estimateFor", () => {
  it("reads GPU figures on a GPU host with enough memory", () => {
    const label = estimateFor(template("spin-wave-dispersion"), gpuHost(24));
    expect(label).toMatchObject({ basis: "gpu", text: "~25 min · 6 GB VRAM" });
  });

  it("does not infer a usable GPU route from hardware detection alone", () => {
    const detectedOnly = { ...gpuHost(24), runtimeLanes: undefined };
    const label = estimateFor(template("spin-wave-dispersion"), detectedOnly);
    expect(label.basis).toBe("reference");
    expect(label.note).toContain("FDM GPU runtime lane");
  });

  it("does not borrow another solver's available GPU lane", () => {
    const label = estimateFor(template("magnonic-crystal-bands"), gpuHost(24));
    expect(label.basis).toBe("reference");
    expect(label.note).toContain("FEM GPU runtime lane");
  });

  it("switches to CPU figures on a machine without a GPU", () => {
    const label = estimateFor(template("spin-wave-dispersion"), cpuHost(32));
    expect(label).toMatchObject({ basis: "cpu", text: "~7 h · CPU ×32" });
    expect(label.note).toContain("available FDM CPU lane");
  });

  it("scales the CPU figure to the thread count", () => {
    expect(estimateFor(template("umag-sp1"), cpuHost(8)).text).toBe("~1.7 h · CPU ×8");
  });

  it("falls back to the CPU figure when the GPU is too small", () => {
    const label = estimateFor(template("skyrmion-phase-diagram"), gpuHost(4));
    expect(label.basis).toBe("cpu");
    expect(label.note).toContain("less than");
  });

  it("uses a reference estimate when neither matching solver lane is available", () => {
    const host = {
      ...gpuHost(24),
      runtimeLanes: [
        { backend: "FDM" as const, device: "GPU" as const, availability: "unavailable" as const, precisions: [], reason: "runtime missing" },
        { backend: "FDM" as const, device: "CPU" as const, availability: "unknown" as const, precisions: [] },
      ],
    };
    const label = estimateFor(template("spin-wave-dispersion"), host);
    expect(label.basis).toBe("reference");
    expect(label.note).toContain("runtime missing");
  });

  it("uses the labelled reference figure when the machine was not probed", () => {
    const label = estimateFor(template("umag-sp4"), null);
    expect(label.basis).toBe("reference");
    expect(label.text).toBe("~1 min · 0.3 GB VRAM");
    expect(estimateFor(template("umag-sp4"), undefined).basis).toBe("reference");
  });
  it("calibrates estimates independently when switching a template between FDM and FEM", () => {
    const sp4 = template("umag-sp4");
    const fdmEstimate = estimateFor(sp4, gpuHost(24), "FDM");
    const femEstimate = estimateFor(sp4, gpuHost(24), "FEM");
    expect(fdmEstimate.basis).toBe("gpu");
    expect(femEstimate.basis).toBe("reference");
    expect(femEstimate.note).toContain("FEM GPU runtime lane");
    expect(templateVariant(sp4, "FDM").estimate.gpuMinutes).not.toBe(
      templateVariant(sp4, "FEM").estimate.gpuMinutes,
    );
  });
});

describe("template scripts", () => {
  it("ship validated FDM and FEM scripts for every template and none for an unknown id", () => {
    expect(Object.keys(TEMPLATE_SCRIPTS).sort()).toEqual(STUDY_TEMPLATES.map((t) => t.id).sort());
    expect(Object.keys(TEMPLATE_SCRIPTS_BY_SOLVER).sort()).toEqual(
      STUDY_TEMPLATES.map((t) => t.id).sort(),
    );
    for (const t of STUDY_TEMPLATES) {
      expect(t.supportedSolvers).toEqual(["FDM", "FEM"]);
      expect(templateScript(t), t.id).toBe(TEMPLATE_SCRIPTS[t.id]);
      expect(templateScriptFileName(t)).toBe(`${t.id}.py`);
      for (const solver of SUPPORTED_TEMPLATE_SOLVERS) {
        expect(templateScript(t, solver), `${t.id}:${solver}`).toBe(
          TEMPLATE_SCRIPTS_BY_SOLVER[t.id][solver],
        );
        const expectedFile = solver === t.solver ? `${t.id}.py` : `${t.id}-${solver.toLowerCase()}.py`;
        expect(templateScriptFileName(t, solver)).toBe(expectedFile);
      }
    }
    expect(templateScript({ ...STUDY_TEMPLATES[0], id: "constructor" })).toBeNull();
  });

  it("use the stage-first study API with declared FDM and FEM engines and no retired builder", () => {
    for (const t of STUDY_TEMPLATES) {
      for (const solver of SUPPORTED_TEMPLATE_SOLVERS) {
        const script = templateScript(t, solver) ?? "";
        expect(script, `${t.id}:${solver}`).toContain("import fullmag as fm");
        expect(script, `${t.id}:${solver}`).toContain("fm.study(");
        expect(script, `${t.id}:${solver}`).toContain(`study.engine("${solver.toLowerCase()}")`);
        expect(script, `${t.id}:${solver}`).not.toContain("fm.Problem");
        // Requested intent stays visible; the resolved device is recorded at run time.
        expect(script, `${t.id}:${solver}`).toContain('study.device("auto", precision="double")');
        expect(script, `${t.id}:${solver}`).toMatch(/study\.stages\.add_/);
      }
    }
  });
});

// Optional: execute each script against the repository's Python package (loader only,
// no solver). Set FULLMAG_PYTHON to an interpreter.
const python = process.env.FULLMAG_PYTHON;
describe.runIf(Boolean(python))("template scripts against the Python package", () => {
  for (const t of STUDY_TEMPLATES) {
    for (const solver of SUPPORTED_TEMPLATE_SOLVERS) {
      it(`${t.id} (${solver}) compiles and lowers to ProblemIR`, () => {
        const dir = mkdtempSync(join(tmpdir(), "fullmag-template-"));
        try {
          const path = join(dir, templateScriptFileName(t, solver));
          writeFileSync(path, templateScript(t, solver) ?? "", "utf8");
          const env = {
            ...process.env,
            PYTHONPATH: fileURLToPath(new URL("../../../../../../packages/fullmag-py/src", import.meta.url)),
          };
          const load = spawnSync(
            python as string,
            ["-m", "fullmag.runtime.helper", "export-run-config", "--skip-geometry-assets", "--script", path],
            { env, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
          );
          expect(load.status, load.stderr.slice(-800)).toBe(0);
        } finally {
          rmSync(dir, { recursive: true, force: true });
        }
      }, 60_000);
    }
  }
});
