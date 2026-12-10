import {
  autocompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import type { Extension } from "@codemirror/state";
import { hoverTooltip, type Tooltip } from "@codemirror/view";

interface DslEntry {
  readonly label: string;
  readonly owner: string;
  readonly kind: "function" | "method" | "property" | "class" | "constant";
  readonly signature: string;
  readonly unit?: string;
  readonly physicsSymbol?: string;
  readonly summary: string;
  readonly apply?: string;
}

const FULLMAG_DSL_ENTRIES: readonly DslEntry[] = [
  // fm.* top-level builders & shapes
  {
    label: "study",
    owner: "fm",
    kind: "function",
    signature: 'fm.study(name: str) -> StudyBuilder',
    summary: "Create a canonical Fullmag micromagnetic study workspace.",
    apply: 'study("my_study")',
  },
  {
    label: "Box",
    owner: "fm",
    kind: "class",
    signature: "fm.Box(lx, ly, lz) | fm.Box(size=(lx, ly, lz), name=...)",
    unit: "m",
    summary: "Axis-aligned rectangular prism geometry in SI meters.",
    apply: "Box(128.0e-9, 128.0e-9, 4.0e-9)",
  },
  {
    label: "Cylinder",
    owner: "fm",
    kind: "class",
    signature: "fm.Cylinder(radius, height, axis=(0, 0, 1))",
    unit: "m",
    summary: "Cylindrical solid geometry in SI meters.",
  },
  {
    label: "Sphere",
    owner: "fm",
    kind: "class",
    signature: "fm.Sphere(radius)",
    unit: "m",
    summary: "Spherical solid geometry in SI meters.",
  },
  {
    label: "init",
    owner: "fm",
    kind: "property",
    signature: "fm.init.UniformMagnetization(...) | fm.init.SampledMagnetization(...)",
    summary: "Initial magnetization state constructors.",
  },
  {
    label: "texture",
    owner: "fm",
    kind: "property",
    signature: "fm.texture.uniform(mx, my, mz) | vortex(...) | skyrmion(...) | random(seed=0)",
    summary: "Analytical magnetic texture initializers.",
  },
  {
    label: "FourierProjection",
    owner: "fm",
    kind: "class",
    signature: "fm.FourierProjection.line(direction, k_min, k_max, count, ...)",
    unit: "rad/m",
    summary: "Dense spatial Fourier projection descriptor for dispersion spectra.",
  },
  {
    label: "UniformMagnetization",
    owner: "fm.init",
    kind: "class",
    signature: "fm.init.UniformMagnetization((mx, my, mz))",
    unit: "1",
    summary: "Uniform unit-normalized magnetization vector field.",
    apply: "UniformMagnetization((1.0, 0.0, 0.0))",
  },
  {
    label: "SampledMagnetization",
    owner: "fm.init",
    kind: "class",
    signature: "fm.init.SampledMagnetization(vectors)",
    unit: "1",
    summary: "Cell- or node-sampled initial magnetization vector list.",
  },

  // study.* canonical methods
  {
    label: "engine",
    owner: "study",
    kind: "method",
    signature: 'study.engine("fdm" | "fem")',
    summary: "Select spatial discretization engine (FDM structured grid or FEM/MFEM tetrahedral mesh).",
    apply: 'engine("fem")',
  },
  {
    label: "device",
    owner: "study",
    kind: "method",
    signature: 'study.device("gpu" | "cpu", precision="double" | "single")',
    summary: "Select compute device and floating-point precision (no silent GPU->CPU fallback).",
    apply: 'device("gpu", precision="double")',
  },
  {
    label: "mode",
    owner: "study",
    kind: "method",
    signature: 'study.mode("strict" | "auto")',
    summary: "Set runtime execution legality mode (strict forbids silent backend/precision fallback).",
    apply: 'mode("strict")',
  },
  {
    label: "universe",
    owner: "study",
    kind: "method",
    signature: 'study.universe(mode="manual", size=(Lx, Ly, Lz), center=(0,0,0), padding=(0,0,0))',
    unit: "m",
    summary: "Define simulation domain / open airbox bounding volume in SI meters.",
  },
  {
    label: "mesh",
    owner: "study.universe",
    kind: "method",
    signature: 'study.universe.mesh(maximum_element_size=..., growth_rate=1.35, grading="geometric")',
    unit: "m",
    physicsSymbol: "h_max",
    summary: "Configure FEM airbox exterior Gmsh element grading.",
  },
  {
    label: "cell",
    owner: "study",
    kind: "method",
    signature: "study.cell(dx, dy, dz)",
    unit: "m",
    summary: "Set FDM structured grid cell spacing in SI meters.",
    apply: "cell(4.0e-9, 4.0e-9, 4.0e-9)",
  },
  {
    label: "pbc",
    owner: "study",
    kind: "method",
    signature: 'study.pbc(x=False, y=False, z=False, demag="open", images=(0, 0, 0))',
    summary: "Configure periodic boundary conditions along x, y, z.",
  },
  {
    label: "geometry",
    owner: "study",
    kind: "method",
    signature: 'film = study.geometry(fm.Box(...), name="film")',
    summary: "Add a ferromagnetic geometry body to the study and return its MagnetHandle.",
    apply: 'geometry(fm.Box(128.0e-9, 128.0e-9, 4.0e-9), name="film")',
  },
  {
    label: "b_ext",
    owner: "study",
    kind: "method",
    signature: "study.b_ext(bx, by, bz)",
    unit: "T",
    physicsSymbol: "B_ext",
    summary: "Apply uniform external magnetic flux density B_ext in Tesla.",
  },
  {
    label: "exchange",
    owner: "study",
    kind: "method",
    signature: "study.exchange()",
    summary: "Enable Heisenberg exchange interaction.",
    apply: "exchange()",
  },
  {
    label: "demag",
    owner: "study",
    kind: "method",
    signature: 'study.demag(realization="poisson_robin" | "poisson_dirichlet" | "fredkin_koehler")',
    summary: "Enable magnetostatic demagnetization (FFT for FDM, Poisson-Robin/Dirichlet/Fredkin-Koehler for FEM).",
    apply: 'demag(realization="poisson_robin")',
  },
  {
    label: "disable_demag",
    owner: "study",
    kind: "method",
    signature: "study.disable_demag()",
    summary: "Explicitly disable magnetostatic demagnetization.",
    apply: "disable_demag()",
  },
  {
    label: "fem_demag_solver",
    owner: "study",
    kind: "method",
    signature: 'study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)',
    summary: "Configure MFEM/Hypre linear solver for the FEM magnetostatic scalar potential.",
    apply: 'fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)',
  },
  {
    label: "solver",
    owner: "study",
    kind: "method",
    signature: 'study.solver(integrator="rk4", fix_dt=20.0e-15, gamma=2.211e5)',
    unit: "s",
    physicsSymbol: "Δt",
    summary: "Configure LLG time integrator, fixed timestep, and gyromagnetic ratio.",
  },
  {
    label: "build_domain_mesh",
    owner: "study",
    kind: "method",
    signature: "study.build_domain_mesh()",
    summary: "Generate the coupled Gmsh tetrahedral mesh for bodies and FEM airbox.",
    apply: "build_domain_mesh()",
  },
  {
    label: "save",
    owner: "study",
    kind: "method",
    signature: 'study.save("E_total" | "E_ani" | "E_ex" | "m" | "spectrum" | "mode", every=...)',
    summary: "Register scalar, field, spectrum, or eigenmode outputs.",
  },
  {
    label: "stages",
    owner: "study",
    kind: "property",
    signature: "study.stages.add_run(...) | add_relax(...) | add_minimize(...) | add_eigenmodes(...)",
    summary: "Stage pipeline builder for sequential relaxation, time evolution, and modal analysis.",
  },

  // study.stages.*
  {
    label: "add_run",
    owner: "study.stages",
    kind: "method",
    signature: 'study.stages.add_run(until_s, stage_id="stage_1")',
    unit: "s",
    summary: "Append a time-domain LLG integration stage of duration until_s [s].",
    apply: 'add_run(1.0e-9, stage_id="stage_1")',
  },
  {
    label: "add_relax",
    owner: "study.stages",
    kind: "method",
    signature: 'study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=6000, tolT=1.0e-6)',
    unit: "T",
    physicsSymbol: "tol_B",
    summary: "Append an equilibrium energy relaxation stage.",
    apply: 'add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=6000, tolT=1.0e-6)',
  },
  {
    label: "add_minimize",
    owner: "study.stages",
    kind: "method",
    signature: 'study.stages.add_minimize(stage_id="minimize", tolT=1.0e-6, max_steps=50000)',
    unit: "T",
    summary: "Append a direct energy minimization stage.",
  },
  {
    label: "add_eigenmodes",
    owner: "study.stages",
    kind: "method",
    signature: 'study.stages.add_eigenmodes(stage_id="eigenmodes", count=64, target="frequency_window", ...)',
    unit: "Hz",
    summary: "Append a linearized spin-wave eigenmode solve stage.",
  },

  // MagnetHandle (film / body / rod) properties & methods
  {
    label: "Ms",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.Ms = 800.0e3",
    unit: "A/m",
    physicsSymbol: "M_s",
    summary: "Saturation magnetization M_s in A/m.",
  },
  {
    label: "Aex",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.Aex = 13.0e-12",
    unit: "J/m",
    physicsSymbol: "A_ex",
    summary: "Exchange stiffness constant A_ex in J/m.",
  },
  {
    label: "Ku1",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.Ku1 = 500.0e3",
    unit: "J/m³",
    physicsSymbol: "K_u1",
    summary: "First-order uniaxial magnetocrystalline anisotropy constant in J/m³.",
  },
  {
    label: "anisU",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.anisU = (0.0, 0.0, 1.0)",
    unit: "1",
    summary: "Uniaxial anisotropy easy-axis unit direction vector.",
  },
  {
    label: "alpha",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.alpha = 0.01",
    unit: "1",
    physicsSymbol: "α",
    summary: "Dimensionless Gilbert damping constant α.",
  },
  {
    label: "Dind",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.Dind = 1.0e-3",
    unit: "J/m²",
    physicsSymbol: "D_ind",
    summary: "Interfacial Dzyaloshinskii-Moriya interaction constant in J/m².",
  },
  {
    label: "Dbulk",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.Dbulk = 1.0e-3",
    unit: "J/m²",
    physicsSymbol: "D_bulk",
    summary: "Bulk Dzyaloshinskii-Moriya interaction constant in J/m².",
  },
  {
    label: "m",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))",
    unit: "1",
    summary: "Magnetization unit-vector state assignment for this body.",
  },
  {
    label: "add_region",
    owner: "MagnetHandle",
    kind: "method",
    signature: 'region = film.add_region("region_1", shape); region.material.Ms = ...',
    summary: "Define a named spatial sub-region with local material overrides via region.material.<param>.",
  },
  {
    label: "mesh",
    owner: "MagnetHandle",
    kind: "property",
    signature: "film.mesh.configure(minimum_element_size=..., maximum_element_size=..., order=1)",
    unit: "m",
    summary: "Per-body Gmsh FEM mesh sizing controls.",
  },
  {
    label: "configure",
    owner: "GeometryMeshHandle",
    kind: "method",
    signature: "film.mesh.configure(minimum_element_size=..., maximum_element_size=..., order=1)",
    unit: "m",
    physicsSymbol: "h_max",
    summary: "Configure universal Gmsh FEM tetrahedral mesh sizing for any 3D magnetic geometry.",
  },
  {
    label: "thin_film",
    owner: "GeometryMeshHandle",
    kind: "method",
    signature: 'film.mesh.thin_film(minimum_element_size=..., maximum_element_size=..., interface_maximum_element_size=..., layers=1, order=1, topology="tetrahedral")',
    unit: "m",
    physicsSymbol: "h_xy",
    summary: "Configure layered tetrahedral FEM mesh sizing for a thin magnetic film.",
  },
];

function inferSymbolOwners(docText: string): { fmAlias: string; varTypes: Map<string, string> } {
  let fmAlias = "fm";
  const importAlias = /^\s*import\s+fullmag\s+as\s+([A-Za-z_]\w*)/m.exec(docText);
  if (importAlias?.[1]) fmAlias = importAlias[1];
  else if (/^\s*import\s+fullmag\b/m.test(docText)) fmAlias = "fullmag";

  const varTypes = new Map<string, string>();
  const studyRe = new RegExp(`^\\s*([A-Za-z_]\\w*)\\s*=\\s*${fmAlias}\\.study\\s*\\(`, "gm");
  for (const m of docText.matchAll(studyRe)) {
    if (m[1]) varTypes.set(m[1], "study");
  }
  const studyNames = [...varTypes.entries()].filter(([, t]) => t === "study").map(([n]) => n);
  const studyAlt = studyNames.length > 0 ? studyNames.join("|") : "study";
  const bodyRe = new RegExp(`^\\s*([A-Za-z_]\\w*)\\s*=\\s*(?:${studyAlt})\\.geometry\\s*\\(`, "gm");
  for (const m of docText.matchAll(bodyRe)) {
    if (m[1]) varTypes.set(m[1], "MagnetHandle");
  }
  return { fmAlias, varTypes };
}

function resolveOwner(receiver: string, docText: string): string {
  const { fmAlias, varTypes } = inferSymbolOwners(docText);
  const parts = receiver.split(".").filter(Boolean);
  if (parts.length === 0) return "";
  const head = parts[0]!;
  const tail = parts.slice(1);
  if (head === fmAlias || head === "fm" || head === "fullmag") {
    return ["fm", ...tail].join(".");
  }
  const kind = varTypes.get(head);
  if (kind === "study" || head === "study") {
    return ["study", ...tail].join(".");
  }
  if (kind === "MagnetHandle") {
    if (tail[0] === "mesh") return "GeometryMeshHandle";
    return "MagnetHandle";
  }
  return receiver;
}

function fullmagCompletionSource(context: CompletionContext): CompletionResult | null {
  const dotted = context.matchBefore(/([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*)\.([A-Za-z_]\w*)?$/);
  if (!dotted) return null;
  const full = dotted.text;
  const dotIdx = full.lastIndexOf(".");
  const rawReceiver = full.slice(0, dotIdx);
  const prefix = full.slice(dotIdx + 1);
  const owner = resolveOwner(rawReceiver, context.state.sliceDoc());

  const matches = FULLMAG_DSL_ENTRIES.filter((entry) => entry.owner === owner);
  if (matches.length === 0) return null;

  const options: Completion[] = matches.map((entry) => ({
    label: entry.label,
    type: entry.kind,
    detail: entry.unit ? `[${entry.unit}]` : entry.signature,
    info: `${entry.signature}\n\n${entry.summary}`,
    apply: entry.apply ?? entry.label,
  }));

  return {
    from: dotted.to - prefix.length,
    options,
    validFor: /^[A-Za-z_]\w*$/,
  };
}

const fullmagHoverTooltip = hoverTooltip((view, pos): Tooltip | null => {
  const line = view.state.doc.lineAt(pos);
  const offset = pos - line.from;
  const text = line.text;

  // Find dotted identifier chain spanning cursor
  let start = offset;
  while (start > 0 && /[A-Za-z0-9_.]/.test(text[start - 1]!)) start -= 1;
  let end = offset;
  while (end < text.length && /[A-Za-z0-9_]/.test(text[end]!)) end += 1;

  const token = text.slice(start, end);
  if (!token) return null;

  const dotIdx = token.lastIndexOf(".");
  let entry: DslEntry | undefined;
  if (dotIdx >= 0) {
    const owner = resolveOwner(token.slice(0, dotIdx), view.state.sliceDoc());
    const member = token.slice(dotIdx + 1);
    entry = FULLMAG_DSL_ENTRIES.find((e) => e.owner === owner && e.label === member);
  }
  if (!entry) {
    const bare = dotIdx >= 0 ? token.slice(dotIdx + 1) : token;
    entry = FULLMAG_DSL_ENTRIES.find((e) => e.label === bare);
  }
  if (!entry) return null;

  return {
    pos: line.from + start,
    end: line.from + end,
    above: true,
    create() {
      const dom = document.createElement("div");
      dom.className = "cm-fm-hover-tooltip";

      const header = document.createElement("div");
      header.className = "cm-fm-hover-header";
      const title = document.createElement("span");
      title.className = "cm-fm-hover-title";
      title.textContent = entry.physicsSymbol
        ? `${entry.label} (${entry.physicsSymbol})`
        : entry.label;
      header.appendChild(title);

      if (entry.unit) {
        const unitEl = document.createElement("span");
        unitEl.className = "cm-fm-hover-unit";
        unitEl.textContent = `[${entry.unit}]`;
        header.appendChild(unitEl);
      }
      dom.appendChild(header);

      const sig = document.createElement("div");
      sig.className = "cm-fm-hover-signature";
      sig.textContent = entry.signature;
      dom.appendChild(sig);

      const summary = document.createElement("div");
      summary.className = "cm-fm-hover-summary";
      summary.textContent = entry.summary;
      dom.appendChild(summary);

      return { dom };
    },
  };
});

export function createFullmagDslExtension(): Extension {
  return [
    autocompletion({
      override: [fullmagCompletionSource],
      activateOnTyping: true,
    }),
    fullmagHoverTooltip,
  ];
}
