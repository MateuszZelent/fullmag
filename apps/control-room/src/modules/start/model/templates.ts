import { TEMPLATE_SCRIPTS_BY_SOLVER } from "./templateScripts";
import type { ComputeProbeState, SolverKind } from "./types";

export interface TemplateEstimate {
  /** Wall-clock minutes on the reference GPU (RTX 4090, 24 GB). */
  readonly gpuMinutes: number;
  readonly vramGb: number;
  /** Wall-clock minutes on the reference CPU run, at `CPU_REFERENCE_THREADS`. */
  readonly cpuMinutes: number;
}

export interface TemplateSolverVariant {
  readonly estimate: TemplateEstimate;
  readonly model: readonly { readonly label: string; readonly value: string }[];
  readonly note: string;
}

export const SUPPORTED_TEMPLATE_SOLVERS: readonly SolverKind[] = ["FDM", "FEM"];

export interface StudyTemplate {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  /** Recommended/default solver; every template also ships a validated alternate solver. */
  readonly solver: SolverKind;
  readonly supportedSolvers: readonly SolverKind[];
  readonly estimate: TemplateEstimate;
  readonly variants: Readonly<Record<SolverKind, TemplateSolverVariant>>;
  /** What the study reproduces, so a result can be checked against it. */
  readonly reference: string;
  /** The documentation page that explains it, relative to the docs root. */
  readonly docsPage: string;
  readonly model: readonly { readonly label: string; readonly value: string }[];
}

export const CPU_REFERENCE_THREADS = 32;

/**
 * The canonical Python for a template in the chosen discretization (defaulting
 * to the template's recommended solver), or null when none was validated.
 */
export function templateScript(
  template: StudyTemplate,
  solver: SolverKind = template.solver,
): string | null {
  if (!Object.hasOwn(TEMPLATE_SCRIPTS_BY_SOLVER, template.id)) return null;
  const variants = TEMPLATE_SCRIPTS_BY_SOLVER[template.id];
  return Object.hasOwn(variants, solver) ? variants[solver] : null;
}

/** The file name a template's script is saved under for the selected solver. */
export const templateScriptFileName = (
  template: StudyTemplate,
  solver: SolverKind = template.solver,
): string => (solver === template.solver ? `${template.id}.py` : `${template.id}-${solver.toLowerCase()}.py`);

export function templateVariant(
  template: StudyTemplate,
  solver: SolverKind = template.solver,
): TemplateSolverVariant {
  return template.variants[solver] ?? template.variants[template.solver];
}

function makeTemplate(spec: {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  readonly solver: SolverKind;
  readonly reference: string;
  readonly docsPage: string;
  readonly variants: Readonly<Record<SolverKind, TemplateSolverVariant>>;
}): StudyTemplate {
  const active = spec.variants[spec.solver];
  return {
    ...spec,
    supportedSolvers: SUPPORTED_TEMPLATE_SOLVERS,
    estimate: active.estimate,
    model: active.model,
  };
}

/**
 * The shipped set. Every study ships canonical FDM and FEM scripts with
 * solver-specific discretization facts and reference estimates. Estimates use a
 * matching available runtime lane and hardware reading when both exist, and
 * otherwise remain on the labelled reference machine.
 */
export const STUDY_TEMPLATES: readonly StudyTemplate[] = [
  makeTemplate({
    id: "umag-sp1",
    name: "µMAG Standard Problem #1",
    description:
      "Hysteresis of a 1 × 2 µm Permalloy rectangle. The canonical first check that a solver build is sane.",
    solver: "FDM",
    reference: "µMAG Standard Problem #1 (NIST), hysteresis loop of a thin Permalloy rectangle.",
    docsPage: "validation/mumag-standard-problems.html",
    variants: {
      FDM: {
        estimate: { gpuMinutes: 2, vramGb: 0.4, cpuMinutes: 25 },
        model: [
          { label: "Geometry", value: "1 × 2 µm × 20 nm rectangle" },
          { label: "Material", value: "Permalloy" },
          { label: "Grid", value: "10 × 10 × 20 nm regular cells" },
        ],
        note: "Regular finite-difference grid with FFT demagnetization.",
      },
      FEM: {
        estimate: { gpuMinutes: 8, vramGb: 1.5, cpuMinutes: 60 },
        model: [
          { label: "Geometry", value: "1 × 2 µm × 20 nm rectangle" },
          { label: "Material", value: "Permalloy" },
          { label: "Mesh", value: "10–25 nm tetrahedral mesh + airbox" },
        ],
        note: "Tetrahedral finite-element mesh with open Poisson-Robin airbox demagnetization.",
      },
    },
  }),
  makeTemplate({
    id: "umag-sp4",
    name: "µMAG Standard Problem #4",
    description:
      "Field-driven switching of a 500 × 125 × 3 nm Py strip; compare ⟨m⟩ zero crossing against the reference.",
    solver: "FDM",
    reference: "µMAG Standard Problem #4 (NIST), dynamic switching of a Permalloy strip.",
    docsPage: "validation/mumag-standard-problems.html",
    variants: {
      FDM: {
        estimate: { gpuMinutes: 1, vramGb: 0.3, cpuMinutes: 12 },
        model: [
          { label: "Geometry", value: "500 × 125 × 3 nm strip" },
          { label: "Material", value: "Permalloy" },
          { label: "Grid", value: "2.5 × 2.5 × 3 nm regular cells" },
        ],
        note: "Regular finite-difference grid matching the NIST SP4 discretization.",
      },
      FEM: {
        estimate: { gpuMinutes: 5, vramGb: 1.2, cpuMinutes: 40 },
        model: [
          { label: "Geometry", value: "500 × 125 × 3 nm strip" },
          { label: "Material", value: "Permalloy" },
          { label: "Mesh", value: "2.5–5 nm tetrahedral mesh + airbox" },
        ],
        note: "Tetrahedral finite-element strip with Poisson-Robin open airbox.",
      },
    },
  }),
  makeTemplate({
    id: "spin-wave-dispersion",
    name: "Spin-wave dispersion",
    description:
      "Sinc-excited YIG waveguide with a space-time FFT of m_y; gives ω(k) maps directly in the results viewer.",
    solver: "FDM",
    reference: "Magnetostatic spin-wave dispersion of a YIG waveguide.",
    docsPage: "python-api/outputs/dispersion-and-response.html",
    variants: {
      FDM: {
        estimate: { gpuMinutes: 25, vramGb: 6, cpuMinutes: 420 },
        model: [
          { label: "Material", value: "YIG" },
          { label: "Excitation", value: "sinc, fc = 20 GHz" },
          { label: "Grid", value: "5 × 5 × 10 nm cells · absorbing ends" },
        ],
        note: "Uniform waveguide grid with absorbing damping ends and FFT demag.",
      },
      FEM: {
        estimate: { gpuMinutes: 55, vramGb: 10, cpuMinutes: 600 },
        model: [
          { label: "Material", value: "YIG" },
          { label: "Excitation", value: "sinc, fc = 20 GHz" },
          { label: "Mesh", value: "8–15 nm conformal mesh + airbox" },
        ],
        note: "Conformal tetrahedral waveguide and source strip with Poisson-Robin airbox.",
      },
    },
  }),
  makeTemplate({
    id: "magnonic-crystal-bands",
    name: "Magnonic crystal bands",
    description:
      "Bloch-periodic eigenmode study of a 1D two-material stripe lattice along Γ–X–Γ; band edges and gaps are read from the dispersion.",
    solver: "FEM",
    reference: "Band structure of a one-dimensional magnonic crystal.",
    docsPage: "python-api/boundary-conditions/floquet-boundary-conditions.html",
    variants: {
      FEM: {
        estimate: { gpuMinutes: 90, vramGb: 10, cpuMinutes: 120 },
        model: [
          { label: "Study", value: "Bloch-periodic eigenmodes" },
          { label: "Demag", value: "not included" },
          { label: "Mesh", value: "10 nm conformal stripe · Floquet x_faces" },
        ],
        note: "Conformal finite-element unit cell with Floquet boundary pairs.",
      },
      FDM: {
        estimate: { gpuMinutes: 20, vramGb: 2, cpuMinutes: 45 },
        model: [
          { label: "Study", value: "Bloch-periodic eigenmodes" },
          { label: "Demag", value: "not included" },
          { label: "Grid", value: "5 × 5 × 10 nm cells · periodic x seams" },
        ],
        note: "Regular finite-difference unit cell with periodic Bloch seams.",
      },
    },
  }),
  makeTemplate({
    id: "skyrmion-phase-diagram",
    name: "Skyrmion phase diagram",
    description:
      "Relaxation series over the out-of-plane field at fixed interfacial DMI, with topological-charge tracking. Re-run at another D to add a row of the diagram.",
    solver: "FDM",
    reference: "Phase diagram of interfacial-DMI skyrmions in a thin film.",
    docsPage: "physics/interactions/dmi/interfacial.html",
    variants: {
      FDM: {
        estimate: { gpuMinutes: 60, vramGb: 8, cpuMinutes: 900 },
        model: [
          { label: "Sweep", value: "B_z series at fixed D" },
          { label: "Grid", value: "2 × 2 × 1 nm regular cells" },
        ],
        note: "Regular finite-difference grid for ultrathin interfacial-DMI film.",
      },
      FEM: {
        estimate: { gpuMinutes: 85, vramGb: 10, cpuMinutes: 1100 },
        model: [
          { label: "Sweep", value: "B_z series at fixed D" },
          { label: "Mesh", value: "2–4 nm tetrahedral mesh + airbox" },
        ],
        note: "Tetrahedral finite-element film with interfacial DMI and Poisson-Robin airbox.",
      },
    },
  }),
  makeTemplate({
    id: "broadband-fmr",
    name: "Broadband FMR",
    description:
      "Field-stepped linear response: relaxes the film at each bias field and solves the susceptibility tensor over a frequency list.",
    solver: "FDM",
    reference: "Field-swept ferromagnetic resonance absorption map.",
    docsPage: "python-api/studies/frequency-response.html",
    variants: {
      FDM: {
        estimate: { gpuMinutes: 20, vramGb: 4, cpuMinutes: 300 },
        model: [
          { label: "Study", value: "bias-field steps, susceptibility" },
          { label: "Grid", value: "5 × 5 × 5 nm regular cells" },
        ],
        note: "Regular finite-difference susceptibility solve across bias fields.",
      },
      FEM: {
        estimate: { gpuMinutes: 35, vramGb: 6, cpuMinutes: 360 },
        model: [
          { label: "Study", value: "bias-field steps, susceptibility" },
          { label: "Mesh", value: "5–10 nm tetrahedral mesh + airbox" },
        ],
        note: "Tetrahedral finite-element linear response with dynamic airbox demag.",
      },
    },
  }),
  makeTemplate({
    id: "domain-wall-motion",
    name: "Domain-wall motion",
    description:
      "Current-driven wall propagation with Zhang-Li STT and an absorbing boundary at the strip ends.",
    solver: "FDM",
    reference: "Current-driven domain-wall motion in a nanostrip (Zhang-Li).",
    docsPage: "python-api/interactions/spin-transfer-torque.html",
    variants: {
      FDM: {
        estimate: { gpuMinutes: 35, vramGb: 5, cpuMinutes: 520 },
        model: [
          { label: "Drive", value: "Zhang-Li spin-transfer torque" },
          { label: "Grid", value: "2 × 2 × 2 nm cells · absorbing ends" },
        ],
        note: "Regular finite-difference strip with Zhang-Li STT and absorbing ends.",
      },
      FEM: {
        estimate: { gpuMinutes: 60, vramGb: 8, cpuMinutes: 720 },
        model: [
          { label: "Drive", value: "Zhang-Li spin-transfer torque (v2)" },
          { label: "Mesh", value: "2–5 nm tetrahedral mesh + airbox" },
        ],
        note: "Tetrahedral finite-element strip using canonical FEM Zhang-Li STT.",
      },
    },
  }),
  makeTemplate({
    id: "vortex-gyration",
    name: "Vortex gyration",
    description:
      "Field-pulse excitation of a Py disc; ⟨m⟩(t) after the pulse gives the gyration frequency.",
    solver: "FEM",
    reference: "Gyrotropic mode of a magnetic vortex in a Permalloy disc.",
    docsPage: "python-api/studies/eigenmodes.html",
    variants: {
      FEM: {
        estimate: { gpuMinutes: 45, vramGb: 7, cpuMinutes: 240 },
        model: [
          { label: "Geometry", value: "Py disc" },
          { label: "Excitation", value: "field pulse" },
          { label: "Mesh", value: "3–8 nm conformal disc + airbox" },
        ],
        note: "Conformal tetrahedral mesh capturing the curved Permalloy disc boundary.",
      },
      FDM: {
        estimate: { gpuMinutes: 10, vramGb: 1.5, cpuMinutes: 90 },
        model: [
          { label: "Geometry", value: "Py disc" },
          { label: "Excitation", value: "field pulse" },
          { label: "Grid", value: "2.5 × 2.5 × 5 nm regular cells" },
        ],
        note: "Regular finite-difference grid sampling the cylindrical Permalloy disc.",
      },
    },
  }),
];

export interface EstimateLabel {
  readonly text: string;
  readonly basis: "gpu" | "cpu" | "reference";
  /** Why the figure reads the way it does, for a tooltip. */
  readonly note: string;
}

function duration(minutes: number): string {
  if (minutes < 90) return `~${Math.max(1, Math.round(minutes))} min`;
  const hours = minutes / 60;
  return `~${hours < 10 ? Math.round(hours * 10) / 10 : Math.round(hours)} h`;
}

const vram = (gb: number) => `${gb % 1 === 0 ? gb : gb.toFixed(1)} GB VRAM`;

function referenceEstimate(estimate: TemplateEstimate, note: string): EstimateLabel {
  return {
    text: `${duration(estimate.gpuMinutes)} · ${vram(estimate.vramGb)}`,
    basis: "reference",
    note,
  };
}

/**
 * Calibrate only against a hardware reading and a matching available solver
 * lane. Hardware presence alone never implies that the selected solver can run.
 */
export function estimateFor(
  template: StudyTemplate,
  compute: ComputeProbeState,
  solver: SolverKind = template.solver,
): EstimateLabel {
  const activeEstimate = templateVariant(template, solver).estimate;
  const { gpuMinutes, vramGb, cpuMinutes } = activeEstimate;
  if (!compute) {
    return referenceEstimate(
      activeEstimate,
      compute === undefined
        ? "Reference figure on an RTX 4090; this machine has not been probed."
        : "Reference figure on an RTX 4090; no host compute probe is available.",
    );
  }

  const gpuLane = compute.runtimeLanes?.find(
    (lane) => lane.backend === solver && lane.device === "GPU",
  );
  const cpuLane = compute.runtimeLanes?.find(
    (lane) => lane.backend === solver && lane.device === "CPU",
  );
  const gpu = compute.gpuProbeStatus === "unavailable" ? undefined : compute.gpus[0];
  const fits = gpu !== undefined && Number.isFinite(gpu.vramTotalBytes) &&
    gpu.vramTotalBytes > 0 && gpu.vramTotalBytes >= vramGb * 1e9;
  if (gpuLane?.availability === "available" && gpu && fits) {
    return {
      text: `${duration(gpuMinutes)} · ${vram(vramGb)}`,
      basis: "gpu",
      note: `Estimated for ${gpu.name}; the exact device is resolved for the run.`,
    };
  }

  const threads = Number.isFinite(compute.cpuThreads) ? Math.floor(compute.cpuThreads) : 0;
  if (cpuLane?.availability === "available" && threads > 0) {
    const scaled = (cpuMinutes * CPU_REFERENCE_THREADS) / threads;
    const note = gpu && gpuLane?.availability === "available"
      ? `${gpu.name} has less than the ${vram(vramGb)} this study needs; the estimate uses the available ${solver} CPU lane.`
      : `Estimated on the available ${solver} CPU lane using ${threads} reported logical CPUs; allocation is resolved for the run.`;
    return {
      text: `${duration(scaled)} · CPU ×${threads}`,
      basis: "cpu",
      note,
    };
  }

  const lane = gpuLane ?? cpuLane;
  const reason = lane?.reason ? `: ${lane.reason}` : "";
  const status = lane?.availability ?? "not reported";
  const device = lane?.device ?? "GPU";
  return referenceEstimate(
    activeEstimate,
    `${solver} ${device} runtime lane is ${status}${reason}; showing the reference estimate.`,
  );
}
