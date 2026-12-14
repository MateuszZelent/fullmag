import {
  Activity,
  AlertOctagon,
  BarChart3,
  Box,
  Compass,
  Database,
  FileCode2,
  FolderOpen,
  LineChart,
  ListChecks,
  type LucideIcon,
} from "lucide-react";

import type { ExplorerTabId } from "./explorerTypes";

/** Explorer resource families; the tab bar and the left side rail share this list. */
export const EXPLORER_TABS: ReadonlyArray<{ id: ExplorerTabId; label: string; icon: LucideIcon }> = [
  { id: "model", label: "Model", icon: Box },
  { id: "resources", label: "Resources", icon: Database },
  { id: "results", label: "Results", icon: BarChart3 },
  { id: "live-charts", label: "Live charts", icon: LineChart },
  { id: "jobs", label: "Jobs", icon: ListChecks },
  { id: "diagnostics", label: "Diagnostics", icon: Activity },
  { id: "helper", label: "Helper", icon: Compass },
  { id: "errors", label: "Errors", icon: AlertOctagon },
  { id: "script-outline", label: "Outline", icon: FileCode2 },
  { id: "session-files", label: "Files", icon: FolderOpen },
];
