import type { SolverKind } from "../model/types";

export interface LessonStepVariant {
  readonly title?: string;
  readonly body?: string;
  readonly question?: string;
  readonly choices?: readonly string[];
  readonly correct?: string;
  readonly explanation?: string;
}

export interface LessonStep {
  readonly title: string;
  readonly body: string;
  readonly question: string;
  readonly choices: readonly string[];
  readonly correct: string;
  readonly explanation: string;
  /** Solver-specific adjustments so every lesson stays accurate in both FDM and FEM. */
  readonly bySolver?: Readonly<Partial<Record<SolverKind, LessonStepVariant>>>;
}

export interface Lesson {
  readonly id: string;
  readonly title: string;
  readonly level: "Beginner" | "Intermediate";
  readonly minutes: number;
  readonly studyId: string;
  readonly summary: string;
  readonly solverNotes: Readonly<Record<SolverKind, string>>;
  readonly steps: readonly LessonStep[];
}

export function resolveLessonStep(step: LessonStep, solver: SolverKind): LessonStep {
  const override = step.bySolver?.[solver];
  if (!override) return step;
  return { ...step, ...override };
}

export const LESSONS: readonly Lesson[] = [
  {
    id: "first-study",
    title: "Your first simulation",
    level: "Beginner",
    minutes: 6,
    studyId: "umag-sp4",
    summary: "Start with a Permalloy strip and review a switching study in FDM or FEM.",
    solverNotes: {
      FDM: "FDM discretizes the 500 × 125 × 3 nm strip into regular 2.5 × 2.5 × 3 nm cells with FFT demagnetization.",
      FEM: "FEM discretizes the 500 × 125 × 3 nm strip with a 2.5–5 nm tetrahedral mesh inside a Poisson-Robin open airbox.",
    },
    steps: [
      {
        title: "Inspect the model",
        body: "Open the study template and check its geometry. In FDM, the 500 × 125 × 3 nm Permalloy strip is divided into regular 2.5 × 2.5 × 3 nm cells.",
        question: "Which method uses regular grid cells with study.cell()?",
        choices: ["FDM", "FEM"],
        correct: "FDM",
        explanation: "The FDM variant selects finite differences with study.engine(\"fdm\") and sets the grid spacing with study.cell().",
        bySolver: {
          FEM: {
            body: "Open the study template in FEM mode and check its geometry. The 500 × 125 × 3 nm Permalloy strip is meshed with 2.5–5 nm tetrahedra inside a Poisson-Robin airbox.",
            question: "Which method uses a tetrahedral mesh with study.build_domain_mesh()?",
            choices: ["FDM", "FEM"],
            correct: "FEM",
            explanation: "The FEM variant selects finite elements with study.engine(\"fem\") and builds the strip-plus-airbox tetrahedral mesh via study.build_domain_mesh().",
          },
        },
      },
      {
        title: "Choose the device",
        body: "Read the study.device call. An explicit GPU request requires a compatible GPU. Auto lets the runtime choose a compatible device when you run the study.",
        question: "Which choice leaves device selection open?",
        choices: ["GPU", "CPU", "Auto"],
        correct: "Auto",
        explanation: "A request for Auto is recorded separately from the device used by the solver.",
      },
      {
        title: "Check the result",
        body: "Compare the average magnetization with the reference switching trace. Open the saved result in Analyze Studio to inspect it without starting another simulation.",
        question: "Where can you inspect a saved run?",
        choices: ["Analyze Studio", "Settings", "Import"],
        correct: "Analyze Studio",
        explanation: "Analyze Studio reads saved results independently of a live solver session.",
      },
    ],
  },
  {
    id: "vortex",
    title: "Explore a vortex",
    level: "Beginner",
    minutes: 8,
    studyId: "vortex-gyration",
    summary: "Follow a disc from relaxation to a short field pulse in FEM or FDM.",
    solverNotes: {
      FEM: "FEM meshes the 200 nm Permalloy disc conformally with 3–8 nm tetrahedra and an open Poisson-Robin airbox.",
      FDM: "FDM samples the 200 nm Permalloy disc onto a regular 2.5 × 2.5 × 5 nm finite-difference grid with FFT demag.",
    },
    steps: [
      {
        title: "Identify the geometry",
        body: "The vortex gyration template uses a Permalloy disc 200 nm across and 20 nm thick. In FEM mode, the script sets the tetrahedral mesh size for the disc and the surrounding airbox.",
        question: "Which method builds a conformal tetrahedral mesh with study.build_domain_mesh()?",
        choices: ["FDM", "FEM"],
        correct: "FEM",
        explanation: "The FEM variant selects finite elements with study.engine(\"fem\") and calls study.build_domain_mesh().",
        bySolver: {
          FDM: {
            body: "The vortex gyration template uses a Permalloy disc 200 nm across and 20 nm thick. In FDM mode, the cylinder is sampled onto a regular 2.5 × 2.5 × 5 nm cell grid.",
            question: "Which method discretizes the disc on a regular cell grid with study.cell()?",
            choices: ["FDM", "FEM"],
            correct: "FDM",
            explanation: "The FDM variant selects finite differences with study.engine(\"fdm\") and defines the regular cell spacing via study.cell().",
          },
        },
      },
      {
        title: "Read the sequence",
        body: "The study relaxes the initial state, applies a 50 ps field pulse, then removes the field for the gyration stage.",
        question: "What comes immediately after relaxation?",
        choices: ["A field pulse", "A second relaxation"],
        correct: "A field pulse",
        explanation: "The first dynamic stage applies a 2 mT field along the x axis.",
      },
      {
        title: "Find the signal",
        body: "In the gyration stage, the script saves the average magnetization components every 5 ps. Plot a component against time to inspect the oscillation.",
        question: "Which quantity belongs on the horizontal axis of this time trace?",
        choices: ["Time", "Magnetization"],
        correct: "Time",
        explanation: "The saved time column gives the sampling instants for each magnetization component.",
      },
    ],
  },
  {
    id: "compare",
    title: "Compare two runs",
    level: "Intermediate",
    minutes: 5,
    studyId: "spin-wave-dispersion",
    summary: "Align traces, check units and inspect a saved frame across FDM or FEM runs.",
    solverNotes: {
      FDM: "FDM runs the YIG waveguide on a 5 × 5 × 10 nm grid with absorbing ends and FFT demag.",
      FEM: "FEM runs the YIG waveguide on an 8–15 nm conformal tetrahedral mesh with a conformal source strip and Poisson-Robin airbox.",
    },
    steps: [
      {
        title: "Select a result",
        body: "Open a saved time trace and choose a quantity shared by both runs (for example an FDM and an FEM run of the same waveguide). Check that the time axis and measured values use compatible units.",
        question: "What should you match first?",
        choices: ["File size", "Quantity and units"],
        correct: "Quantity and units",
        explanation: "Two traces can be compared once they represent the same observable on compatible axes.",
      },
      {
        title: "Place the cursor",
        body: "Read the time at the selected frame. If one run saves twice as often as the other, frame 20 can represent two different instants.",
        question: "What identifies a shared instant?",
        choices: ["Timestamp", "Folder name"],
        correct: "Timestamp",
        explanation: "Compare the time values and check that both runs use the same time origin.",
      },
    ],
  },
  {
    id: "python",
    title: "Read a Python study",
    level: "Intermediate",
    minutes: 9,
    studyId: "domain-wall-motion",
    summary: "Inspect discretization, device intent and stage order before you run a script.",
    solverNotes: {
      FDM: "FDM uses a 2 × 2 × 2 nm nanostrip grid with Zhang-Li STT and absorbing boundary damping.",
      FEM: "FEM uses a 2–5 nm tetrahedral strip mesh with canonical FEM Zhang-Li STT (zhang_li.fullmag.v2) and an open airbox.",
    },
    steps: [
      {
        title: "Verify the source",
        body: "A Python study can access files and run arbitrary commands. Inspect the complete script and confirm that you trust its origin before execution.",
        question: "When should an unfamiliar script run?",
        choices: ["As soon as it opens", "After source review"],
        correct: "After source review",
        explanation: "You can read, copy or save the template before you authorize execution.",
      },
      {
        title: "Read the device policy",
        body: "The template calls study.device(\"auto\", precision=\"double\"). The runtime selects a compatible device when the study runs.",
        question: "Does Auto guarantee a GPU?",
        choices: ["No", "Yes"],
        correct: "No",
        explanation: "Auto allows a compatible CPU or GPU. The execution record identifies the selected device.",
      },
      {
        title: "Find the drive stage",
        body: "Read the stage IDs in the Python script. It prepares the wall by relaxation before applying the current.",
        question: "Which stage runs first?",
        choices: ["drive", "relax_wall"],
        correct: "relax_wall",
        explanation: "The script adds the relaxation stage before the drive stage.",
      },
    ],
  },
];

export function completedSteps(lesson: Lesson, progress: Readonly<Record<string, number>>) {
  return Math.min(lesson.steps.length, progress[lesson.id] ?? 0);
}
