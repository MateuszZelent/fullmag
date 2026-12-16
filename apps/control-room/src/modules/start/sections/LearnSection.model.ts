import { FULLMAG_REPOSITORY_URL } from "../model/aboutFullmag";

export type LearnResourceDomain =
  | "definition"
  | "study"
  | "physics"
  | "mesh"
  | "visualization"
  | "geometry";

export interface KeyRow {
  readonly action: string;
  readonly keys: string;
}

export interface KeyGroup {
  readonly id: string;
  readonly title: string;
  readonly rows: readonly KeyRow[];
}

export interface LearnResource {
  readonly title: string;
  readonly description: string;
  readonly category: string;
  readonly domain: LearnResourceDomain;
  readonly page?: string;
  readonly href?: string;
}

export const LEARN_RESOURCES: readonly LearnResource[] = [
  {
    title: "Documentation",
    description: "Model reference, solver options and the Python API.",
    category: "Reference",
    domain: "definition",
    page: "index.html",
  },
  {
    title: "Getting started & tutorials",
    description: "Guided FDM and FEM studies from a first relaxation to full dispersion maps.",
    category: "Guides",
    domain: "study",
    page: "getting-started/index.html",
  },
  {
    title: "Python API reference",
    description: "Stage-oriented study authoring, geometry, materials, interactions and outputs.",
    category: "Python DSL",
    domain: "physics",
    page: "python-api/index.html",
  },
  {
    title: "µMAG benchmarks",
    description: "Standard problems and analytical validation cases.",
    category: "Validation",
    domain: "mesh",
    page: "validation/mumag-standard-problems.html",
  },
  {
    title: "Documentation changelog",
    description: "Recent documentation updates and release notes.",
    category: "Changelog",
    domain: "visualization",
    page: "changelog/index.html",
  },
  {
    title: "Report an issue",
    description: "Bug reports and feature requests on the FullMag GitHub tracker.",
    category: "Community",
    domain: "geometry",
    href: `${FULLMAG_REPOSITORY_URL}/issues`,
  },
];

/** The map the interaction spec documents; every action is also in the palette. */
export const KEY_GROUPS: readonly KeyGroup[] = [
  {
    id: "global-start",
    title: "Anywhere on the start screen",
    rows: [
      { action: "Command search", keys: "Ctrl ⇧ P" },
      { action: "New FDM simulation", keys: "Ctrl N" },
      { action: "New FEM simulation", keys: "Ctrl ⇧ N" },
      { action: "Open project…", keys: "Ctrl O" },
      { action: "Browse templates", keys: "Ctrl T" },
      { action: "Import model", keys: "Ctrl I" },
      { action: "Open Analyze Studio", keys: "Ctrl ⇧ A" },
      { action: "MicroLab compute hub", keys: "Ctrl 6" },
      { action: "Documentation", keys: "F1" },
      { action: "Settings", keys: "Ctrl ," },
      { action: "Sections Overview, Templates, Import, Analyze, Learn, MicroLab", keys: "Ctrl 1 … Ctrl 6" },
    ],
  },
  {
    id: "recent-list",
    title: "Recent projects list",
    rows: [
      { action: "Focus the filter", keys: "/" },
      { action: "Move selection", keys: "↑ ↓ (grid: ← → too)" },
      { action: "Jump a group", keys: "PgUp PgDn" },
      { action: "First / last", keys: "Home End" },
      { action: "Open", keys: "Enter" },
      { action: "Pin / unpin", keys: "Ctrl P" },
      { action: "Remove from recent", keys: "Del" },
    ],
  },
  {
    id: "microlab-remote",
    title: "MicroLab & remote compute",
    rows: [
      { action: "Navigate directly to MicroLab hub", keys: "/home/microlab" },
      { action: "Filter queued sessions and tasks", keys: "Search bar" },
      { action: "Sort workload columns", keys: "Enter / Space" },
      { action: "Dismiss workload drawer or dialog", keys: "Esc" },
    ],
  },
  {
    id: "inspector",
    title: "Inspector",
    rows: [{ action: "Move between tabs", keys: "← →" }],
  },
];
