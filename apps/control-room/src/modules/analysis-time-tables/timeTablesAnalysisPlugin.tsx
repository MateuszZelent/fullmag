import { LineChart } from "lucide-react";

import { analysisContextStore, type AnalyzeModulePlugin } from "@/kernel/analysis";

import { TimeTablesCenterWorkspace } from "./components/TimeTablesCenterWorkspace";
import { TimeTablesLeftPanel } from "./components/TimeTablesLeftPanel";
import { TIME_TABLES_RIGHT_TOOL_PANELS } from "./components/TimeTablesRightToolPanels";
import { getTimeTablesViewStore, resolvePresetColumns } from "./timeTablesModel";

export const timeTablesAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.time-tables",
  label: "Time & Tables",
  icon: LineChart,
  order: 55,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "saved_scalar_trace",
    "time_trajectory",
    "hysteresis_loop",
    "folder_overlay_bundle",
  ],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  LeftPanel: TimeTablesLeftPanel,
  CenterWorkspace: TimeTablesCenterWorkspace,
  RightToolPanels: TIME_TABLES_RIGHT_TOOL_PANELS,
  commands: [
    {
      id: "analyze.time-tables.preset-mt",
      title: "Time & Tables: Magnetization m(t)",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      run: async (context) => {
        const viewStore = getTimeTablesViewStore(
          context.analysisContext ?? analysisContextStore,
        );
        const table = viewStore.getSnapshot().activeTable;
        if (table) {
          const next = resolvePresetColumns(table, "m_t");
          viewStore.patch({ activePreset: "m_t", ...next });
        }
        return {
          status: "completed",
          commandId: "analyze.time-tables.preset-mt",
          message: "Selected magnetization m(t) preset.",
        };
      },
    },
    {
      id: "analyze.time-tables.preset-energies",
      title: "Time & Tables: Energies(t)",
      group: "analysis",
      category: "Analysis",
      scope: "global",
      run: async (context) => {
        const viewStore = getTimeTablesViewStore(
          context.analysisContext ?? analysisContextStore,
        );
        const table = viewStore.getSnapshot().activeTable;
        if (table) {
          const next = resolvePresetColumns(table, "energies");
          viewStore.patch({ activePreset: "energies", ...next });
        }
        return {
          status: "completed",
          commandId: "analyze.time-tables.preset-energies",
          message: "Selected energies preset.",
        };
      },
    },
  ],
};

export default timeTablesAnalysisPlugin;
