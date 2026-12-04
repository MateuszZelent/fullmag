import { analyzeSessionTabs } from "./analyzeSessionTabs";
import { homeView } from "./homeView";
import { instanceTabs } from "./instanceTabs";
import { workspaceViewGeneration } from "./localViewGeneration";
import { sessionPreviewSelection } from "./sessionPreviewSelection";

export interface LocalViewStateSnapshot {
  readonly generation: number;
  readonly homeOpen: boolean;
  readonly previewId: string | null;
  readonly analyzeTabId: string | null;
  readonly instancePort: number | null;
}

export function getLocalViewState(): LocalViewStateSnapshot {
  return {
    generation: workspaceViewGeneration.current(),
    homeOpen: homeView.isOpen(),
    previewId: sessionPreviewSelection.getSnapshot(),
    analyzeTabId: analyzeSessionTabs.getSnapshot().activeTabId,
    instancePort: instanceTabs.getSnapshot().activePort,
  };
}

export function hasLocalViewChanged(origin: LocalViewStateSnapshot): boolean {
  const current = getLocalViewState();
  // Automatic shell reconciliation (e.g. `homeView.closeForActiveSession()`
  // closing Home when an imported session activates) leaves `generation`
  // unchanged so an import started from Home does not cancel its own `ui_state`
  // restoration. Every explicit user view change (including `homeView.close()`)
  // bumps `generation`.
  return (
    current.generation !== origin.generation ||
    (!origin.homeOpen && current.homeOpen) ||
    current.previewId !== origin.previewId ||
    current.analyzeTabId !== origin.analyzeTabId ||
    current.instancePort !== origin.instancePort
  );
}

export function resetLocalViewStateForTests(): void {
  homeView.resetForTests();
  sessionPreviewSelection.resetForTests();
  analyzeSessionTabs.resetForTests();
  instanceTabs.resetForTests();
  workspaceViewGeneration.resetForTests();
}
