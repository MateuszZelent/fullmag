export interface LessonStep {
  readonly title: string;
  readonly body: string;
  readonly question: string;
  readonly choices: readonly string[];
  readonly correct: string;
  readonly explanation: string;
}

export interface Lesson {
  readonly id: string;
  readonly title: string;
  readonly level: "Beginner" | "Intermediate";
  readonly minutes: number;
  readonly studyId: string;
  readonly summary: string;
  readonly steps: readonly LessonStep[];
}

export const LESSONS: readonly Lesson[] = [
  {
    id: "first-study",
    title: "Your first simulation",
    level: "Beginner",
    minutes: 6,
    studyId: "umag-sp4",
    summary: "Start with a Permalloy strip and review a switching study.",
    steps: [
      {
        title: "Inspect the model",
        body: "Open the study template and check its geometry. A 500 × 125 × 3 nm Permalloy strip is divided into regular cells. Each cell measures 2.5 × 2.5 × 3 nm.",
        question: "Which method does this template use?",
        choices: ["FDM", "FEM"],
        correct: "FDM",
        explanation: "The study selects finite differences with study.engine(\"fdm\") and sets the grid spacing with study.cell().",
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
    summary: "Follow a disc from relaxation to a short field pulse.",
    steps: [
      {
        title: "Identify the geometry",
        body: "The vortex gyration template uses a Permalloy disc 200 nm across and 20 nm thick. The script sets the tetrahedral mesh size for the disc and the surrounding domain.",
        question: "Which method uses this mesh?",
        choices: ["FDM", "FEM"],
        correct: "FEM",
        explanation: "The script selects finite elements and calls study.build_domain_mesh().",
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
    summary: "Align traces, check units and inspect a saved frame.",
    steps: [
      {
        title: "Select a result",
        body: "Open a saved time trace and choose a quantity shared by both runs. Check that the time axis and measured values use compatible units.",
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
    summary: "Inspect device intent and stage order before you run a script.",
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
