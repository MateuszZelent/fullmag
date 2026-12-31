"use client";

import { GitCompareArrows } from "lucide-react";

import type {
  AnalyzeModulePlugin,
  AnalyzeModuleWorkspaceProps,
  AnalyzeRightToolPanelDescriptor,
} from "@/kernel/analysis/analysisContextTypes";
import type { CommandContribution } from "@/kernel/commands/commandTypes";

import {
  COMPARISON_ACCEPTS_SOURCES,
  COMPARISON_MODULE_ID,
  COMPARISON_MODULE_LABEL,
  COMPARISON_MODULE_ORDER,
  COMPARISON_SPATIAL_CAPABILITIES,
} from "./comparisonMetadata";
import {
  ComparisonLeftPanel,
  WorkspaceBoundComparisonWorkspace,
} from "./comparisonWorkspace";

function ComparisonCenterHost({ instanceId }: AnalyzeModuleWorkspaceProps) {
  return <WorkspaceBoundComparisonWorkspace instanceId={instanceId} />;
}

export const COMPARISON_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [];

export const COMPARISON_COMMANDS: readonly CommandContribution[] = [
  {
    id: "comparison.compute-difference",
    title: "Compute Quantitative Comparison Difference",
    shortTitle: "Compute Difference",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => true,
    run: async () => ({
      status: "completed",
      commandId: "comparison.compute-difference",
      message: "Comparison difference ready.",
    }),
  },
];

export const comparisonPlugin: AnalyzeModulePlugin = {
  id: COMPARISON_MODULE_ID,
  label: COMPARISON_MODULE_LABEL,
  icon: GitCompareArrows,
  order: COMPARISON_MODULE_ORDER,
  acceptsSources: COMPARISON_ACCEPTS_SOURCES,
  acceptsDatasetKinds: [],
  supportsBatchFolder: true,
  LeftPanel: ComparisonLeftPanel,
  CenterWorkspace: ComparisonCenterHost,
  RightToolPanels: COMPARISON_RIGHT_TOOL_PANELS,
  spatialCapabilities: COMPARISON_SPATIAL_CAPABILITIES,
  commands: COMPARISON_COMMANDS,
};

export default comparisonPlugin;
