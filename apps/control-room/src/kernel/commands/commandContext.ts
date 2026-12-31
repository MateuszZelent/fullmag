import type { KernelApi } from "../types";

import type { CommandContext } from "./commandTypes";

export function createCommandContext(
  source: CommandContext["source"],
  kernel: KernelApi,
  patch: Partial<CommandContext> = {},
): CommandContext {
  const sessionScopeKey = patch.sessionScopeKey === undefined
    ? kernel.commands?.getSessionScopeKey?.()
    : patch.sessionScopeKey;
  return {
    api: kernel.api,
    analysisContext: patch.analysisContext ?? kernel.analysisContext,
    analyzeWorkspace: patch.analyzeWorkspace ?? kernel.analyzeWorkspace,
    derivedDatasets: patch.derivedDatasets ?? kernel.derivedDatasets,
    analysisFieldOverlay: kernel.analysisFieldOverlay,
    authoringHistory: kernel.authoringHistory,
    pendingForms: kernel.pendingForms,
    objectEditSession: kernel.objectEditSession,
    bus: kernel.bus,
    chartViewportHandoff: kernel.chartViewportHandoff,
    feedback: patch.feedback,
    cameraRegistry: kernel.cameraRegistry,
    input: patch.input,
    source,
    layout: kernel.layout,
    modules: patch.modules ?? kernel.modules,
    objectMoveTool: kernel.objectMoveTool,
    projectDocument: kernel.projectDocument,
    runtimeContext: kernel.runtimeContext,
    hasServerFileBrowserHost: kernel.hasServerFileBrowserHost,
    requestServerFileBrowser: kernel.requestServerFileBrowser,
    resourceData: patch.resourceData,
    resources: kernel.resources,
    sessionScopeKey,
    isCurrentSessionScope: patch.isCurrentSessionScope ?? (sessionScopeKey
      ? () => kernel.commands?.getSessionScopeKey?.() === sessionScopeKey
      : undefined),
    signal: patch.signal ?? kernel.commands?.getWorkspaceAbortSignal?.(),
    selection: kernel.selection,
    sourceDetail: patch.sourceDetail,
    visualization: kernel.visualization,
    visualizationSync: kernel.visualizationSync,
    visualizationTarget: patch.visualizationTarget,
  };
}
