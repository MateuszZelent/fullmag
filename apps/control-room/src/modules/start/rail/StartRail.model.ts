import {
  BookOpen,
  ChartSpline,
  GraduationCap,
  House,
  Import,
  Info,
  LayoutGrid,
  Server,
  Settings,
  type LucideIcon,
} from "lucide-react";

import type { StartSection } from "../model/startScreenState";
import { STUDY_TEMPLATES } from "../model/templates";

export interface RailEntry {
  readonly commandId: string;
  readonly href: string;
  readonly icon: LucideIcon;
  readonly id: StartSection;
  readonly keys?: string;
  readonly label: string;
  readonly shortcut?: string;
  /** A count shown beside the label, e.g. how many templates ship. */
  readonly count?: number;
}

export const RAIL_SECTIONS: readonly RailEntry[] = [
  {
    commandId: "start.section.home",
    href: "/home",
    icon: House,
    id: "home",
    keys: "Control+1",
    label: "Overview",
    shortcut: "Ctrl 1",
  },
  {
    commandId: "start.section.templates",
    count: STUDY_TEMPLATES.length,
    href: "/home/templates",
    icon: LayoutGrid,
    id: "templates",
    keys: "Control+2",
    label: "Templates",
    shortcut: "Ctrl 2",
  },
  {
    commandId: "start.section.import",
    href: "/home/import",
    icon: Import,
    id: "import",
    keys: "Control+3",
    label: "Import",
    shortcut: "Ctrl 3",
  },
  {
    commandId: "start.section.analyze",
    href: "/home/analyze",
    icon: ChartSpline,
    id: "analyze",
    keys: "Control+4",
    label: "Analyze Studio",
    shortcut: "Ctrl 4",
  },
  {
    commandId: "start.section.microlab",
    href: "/home/microlab",
    icon: Server,
    id: "microlab",
    keys: "Control+6",
    label: "MicroLab",
    shortcut: "Ctrl 6",
  },
  {
    commandId: "start.section.learn",
    href: "/home/learn",
    icon: GraduationCap,
    id: "learn",
    keys: "Control+5",
    label: "Learn",
    shortcut: "Ctrl 5",
  },
  {
    commandId: "start.section.docs",
    href: "/home/docs",
    icon: BookOpen,
    id: "docs",
    keys: "F1",
    label: "Docs",
    shortcut: "F1",
  },
  {
    commandId: "start.section.settings",
    href: "/home/settings",
    icon: Settings,
    id: "settings",
    keys: "Control+,",
    label: "Settings",
    shortcut: "Ctrl ,",
  },
  {
    commandId: "start.section.about",
    href: "/home/about",
    icon: Info,
    id: "about",
    label: "About",
  },
];
