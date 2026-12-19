import { STUDY_TEMPLATES } from "../model/templates";
import { studyCaption } from "./TemplatesSection.model";

export interface Guide {
  readonly id: string;
  readonly title: string;
  readonly group: string;
  readonly heading: string;
  readonly summary: string;
  readonly sections: readonly (readonly [string, string])[];
  readonly page: string;
  readonly studyId?: string;
}

export const GUIDES: readonly Guide[] = [
  {
    id: "getting-started", title: "Getting started", group: "Essentials", heading: "Your first study",
    summary: "Choose an example with a known geometry, inspect its device policy and keep the original script with the results.",
    page: "getting-started/index.html", studyId: "umag-sp4",
    sections: [
      ["Start from a template", "Open Templates and select µMAG Standard Problem #4. The example uses a regular FDM grid for a Permalloy strip. Check its dimensions and read the complete study in the Python tab."],
      ["Create a project", "Select Use template and review the file in the confirmation dialog. Fullmag runs the script to read its model only after you confirm. Check any reported differences between the model and its source."],
      ["Inspect the result", "Keep the study script and its .zarr result directory together. Analyze Studio can open saved results independently of a simulation session."],
    ],
  },
  {
    id: "workspace", title: "Files and sessions", group: "Essentials", heading: "Files and sessions",
    summary: "Recent work groups projects, scripts and results. Each item has its own opening action.",
    page: "frontend/control-room/start-screen.html",
    sections: [
      ["Projects and scripts", "A .fms file can represent a project or a session archive. Import identifies which opening path applies. Review Python before allowing execution."],
      ["Active simulations", "Choose an active session from Overview to return to the workspace. Check the current stage and solver status before continuing."],
      ["Recent files", "Removing a recent entry clears it from the index. The file stays in its original location."],
    ],
  },
  {
    id: "python", title: "Python API", group: "Authoring", heading: "Python study API",
    summary: "A Fullmag script describes the study, geometry, interactions and requested outputs in SI units.",
    page: "python-api/index.html", studyId: "vortex-gyration",
    sections: [
      ["Create a study", "The excerpt comes from the vortex gyration template. It selects FEM and requests automatic device selection with double precision."],
      ["Read the stages", "The example relaxes a disc, applies a field pulse and records the subsequent motion. Stage IDs identify the steps in the script and the saved timeline."],
      ["Save the source", "Choose Inspect template, then Save .py to keep an editable copy of the complete script. Check the execution record for the device actually used."],
    ],
  },
  {
    id: "solvers", title: "Solvers and precision", group: "Authoring", heading: "Solvers and precision",
    summary: "Choose a spatial discretization for your geometry, then check whether the device supports the full study.",
    page: "getting-started/choosing-a-solver.html", studyId: "magnonic-crystal-bands",
    sections: [
      ["Finite differences", "FDM samples the model on a regular grid. Check the cell size at material boundaries and along the thickness of a thin film."],
      ["Finite elements", "FEM uses a domain mesh. Check element sizes near curved edges and refine the mesh where the field changes rapidly."],
      ["Device availability", "Check FDM CPU, FDM GPU, FEM CPU and FEM GPU separately. Detecting a GPU alone cannot establish that the study can run on it. A forced GPU request requires a compatible GPU path."],
    ],
  },
  {
    id: "formats", title: "Import formats", group: "Authoring", heading: "Bring an existing model into Fullmag",
    summary: "Import recognizes project files, session archives, Python studies and geometry. Inspect the proposed changes before continuing.",
    page: "getting-started/control-room.html",
    sections: [
      ["Fullmag files", "Check whether a .fms file is a project or an exported session. An archive has its own restore flow."],
      ["Scripts", "Python requires a trust decision. Inspect the conversion report for imported .mx3 files, especially skipped terms and unsupported operations."],
      ["Geometry", "For an STL surface, verify scale and length units. Choose the material and physical interactions explicitly after importing the geometry."],
    ],
  },
  {
    id: "results", title: "Saved results", group: "Analysis", heading: "Inspect saved results",
    summary: "Analyze Studio opens a result folder, trajectory or a batch of related runs.",
    page: "python-api/runtime/results.html", studyId: "spin-wave-dispersion",
    sections: [
      ["Choose a source", "Select a recent result, a path or a project and run ID. For an archived run, restore a local copy first."],
      ["Compare traces", "Choose a common quantity and compatible units. Check the time of each frame before comparing two series."],
      ["Read the data", "Look up the sampling interval and recorded quantities in the study script. Keep the metadata with the results so you can retrace the calculation."],
    ],
  },
  {
    id: "benchmarks", title: "µMAG benchmarks", group: "Validation", heading: "µMAG standard problems",
    summary: "Use the shipped studies to inspect geometry and compare expected observables.",
    page: "validation/mumag-standard-problems.html", studyId: "umag-sp1",
    sections: [
      ["Standard Problem #1", "A field sweep on a Permalloy rectangle produces a hysteresis curve. Check dimensions and field direction when comparing studies."],
      ["Standard Problem #4", "A thin Permalloy strip undergoes field-driven switching. The reference study follows the average magnetization."],
      ["Reproducibility", "Keep the input script, solver and device settings, software build and results together. A visual match alone cannot establish numerical agreement."],
    ],
  },
  {
    id: "changelog", title: "Changelog", group: "Reference", heading: "Documentation changelog",
    summary: "Open the full documentation to see the release entries for your version.",
    page: "changelog/index.html",
    sections: [
      ["Identify the version", "Check the API build and date in About. Confirm that the reference applies to that build."],
      ["Offline reader", "The quick guides and template summaries are part of Control Room. The full release history is available in the bundled reference or the published documentation."],
    ],
  },
  ...STUDY_TEMPLATES.map((study): Guide => ({
    id: study.id, title: study.name, group: "Study reference", heading: study.name,
    summary: studyCaption(study), page: study.docsPage, studyId: study.id,
    sections: [
      ["Study", study.description],
      ["Model", study.model.map(({ label, value }) => `${label} · ${value}`).join(" · ")],
      ["Reference", study.reference],
    ],
  })),
];

export function matchingGuides(query: string, bookmarks: readonly string[], onlySaved: boolean) {
  const term = query.trim().toLowerCase();
  return GUIDES.filter((guide) =>
    (!onlySaved || bookmarks.includes(guide.id)) &&
    [guide.title, guide.group, guide.id, guide.heading, guide.summary, ...guide.sections.flat()]
      .join(" ").toLowerCase().includes(term),
  );
}

// Each guide retains the canonical Sphinx page as its base, including shared benchmark pages.
export const guideRoute = (guide: Pick<Guide, "page" | "id">) => `${guide.page}?guide=${guide.id}`;

export function guideForRoute(path: string) {
  if (path === "index.html") return GUIDES[0];
  return GUIDES.find((guide) => guideRoute(guide) === path);
}
