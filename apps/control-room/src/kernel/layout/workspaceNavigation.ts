/** Shared navigation intent. Modules own their controls, only TabRouteSync writes history. */
export interface InspectorLocation {
  readonly right: string;
  readonly tab: string | null;
  readonly sections: readonly string[];
  readonly closed: readonly string[];
}

export interface ExplorerLocation {
  readonly run?: string | null;
  readonly left: string;
  readonly tree: string;
  readonly revision: string | null;
}

export interface WorkspacePanels {
  readonly drawer?: string | null;
  readonly plugin?: string | null;
  readonly analysisInstance?: string | null;
  readonly analysisSource?: string | null;
  readonly analysisModel?: string | null;
  readonly analysisView?: string | null;
  readonly analysisRev?: string | null;
  readonly tool?: string | null;
  readonly surface?: string | null;
  readonly analysisSplit?: string | null;
  readonly chart?: string | null;
  readonly pane?: string | null;
  readonly chartInspector?: InspectorLocation;
}

export interface InspectorNavigation {
  subscribe: (listener: () => void) => () => void;
  getSnapshot: () => { inspector: InspectorLocation; restore: ExplorerRestore | null };
  cancelRestore: (id: number) => void;
  publishInspector: (patch: Partial<InspectorLocation>, correction?: boolean) => void;
}

interface NavigationTarget {
  readonly ribbonBaseFor?: string | null;
  readonly panels?: WorkspacePanels;
  readonly selected?: readonly string[];
  readonly nodeId: string | null;
  readonly inspector: InspectorLocation;
  readonly explorer: ExplorerLocation;
}

export interface ExplorerRestore extends ExplorerLocation {
  readonly selected?: readonly string[];
  readonly id: number;
  readonly sessionId: string;
  readonly nodeId: string | null;
}

interface NavigationSnapshot {
  readonly ribbonBaseFor: string | null;
  readonly correctionId: number;
  readonly panels: WorkspacePanels;
  readonly restoreId: number;
  readonly restore: ExplorerRestore | null;
  readonly explorer: ExplorerLocation;
  readonly inspector: InspectorLocation;
}

export const DEFAULT_INSPECTOR: InspectorLocation = {
  right: "selection", tab: null, sections: [], closed: [],
};
export const DEFAULT_EXPLORER: ExplorerLocation = { left: "model", tree: "model", revision: null };

function sameKeys(a: readonly string[], b: readonly string[]) {
  return a === b || (a.length === b.length && a.every((value, i) => value === b[i]));
}

class WorkspaceNavigation {
  private state: NavigationSnapshot = {
    ribbonBaseFor: null,
    correctionId: 0,
    restore: null, restoreId: 0, explorer: DEFAULT_EXPLORER, inspector: DEFAULT_INSPECTOR, panels: {},
  };
  private sequence = 0;
  private readonly listeners = new Set<() => void>();

  getSnapshot = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  private update(patch: Partial<NavigationSnapshot>) {
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) listener();
  }

  restore(sessionId: string, target: NavigationTarget) {
    const id = ++this.sequence;
    this.update({
      restoreId: id,
      ribbonBaseFor: target.ribbonBaseFor ?? null,
      panels: target.panels ?? {},
      explorer: target.explorer,
      inspector: target.inspector,
      restore: { ...target.explorer, id, sessionId, nodeId: target.nodeId, selected: target.selected },
    });
  }

  finishExplorer(id: number, explorer: ExplorerLocation) {
    if (this.state.restore?.id !== id) return;
    this.update({ restore: null, explorer });
  }

  cancelRestore(id: number) {
    if (this.state.restore?.id !== id) return;
    this.update({ restore: null, restoreId: 0, ribbonBaseFor: null, inspector: DEFAULT_INSPECTOR, panels: {} });
  }

  setRibbonBaseFor(moduleId: string | null, correction = false) {
    if (this.state.ribbonBaseFor === moduleId) return;
    this.update({ ribbonBaseFor: moduleId, correctionId: this.state.correctionId + Number(correction) });
  }

  publishExplorer(explorer: ExplorerLocation) {
    const current = this.state.explorer;
    if (this.state.restore || (current.left === explorer.left && current.tree === explorer.tree &&
      current.revision === explorer.revision && current.run === explorer.run)) return;
    this.update({ explorer });
  }

  publishPanels(panels: WorkspacePanels, correction = false) {
    const current = this.state.panels;
    if (
      this.state.restore ||
      (current.drawer === panels.drawer &&
        current.plugin === panels.plugin &&
        current.analysisInstance === panels.analysisInstance &&
        current.analysisSource === panels.analysisSource &&
        current.analysisModel === panels.analysisModel &&
        current.analysisView === panels.analysisView &&
        current.analysisRev === panels.analysisRev &&
        current.tool === panels.tool &&
        current.surface === panels.surface &&
        current.analysisSplit === panels.analysisSplit &&
        current.chart === panels.chart &&
        current.pane === panels.pane)
    ) {
      return;
    }
    this.update({
      panels: { ...panels, chartInspector: current.chartInspector },
      correctionId: this.state.correctionId + Number(correction),
    });
  }

  // The Selection outlet stays mounted under Live Charts. Keep their tabs independent.
  readonly charts: InspectorNavigation = {
    subscribe: this.subscribe,
    cancelRestore: (id) => this.cancelRestore(id),
    getSnapshot: () => ({
      inspector: this.state.panels.chartInspector ?? DEFAULT_INSPECTOR, restore: this.state.restore,
    }),
    publishInspector: (patch, correction) => this.publishInspector(patch, correction, true),
  };

  publishInspector(patch: Partial<InspectorLocation>, correction = false, chart = false) {
    const current = chart ? this.state.panels.chartInspector ?? DEFAULT_INSPECTOR : this.state.inspector;
    const inspector = { ...current, ...patch };
    if (inspector.right === current.right && inspector.tab === current.tab &&
      sameKeys(inspector.sections, current.sections) && sameKeys(inspector.closed, current.closed)) return;
    this.update({
      ...(chart ? { panels: { ...this.state.panels, chartInspector: inspector } } : { inspector }),
      correctionId: this.state.correctionId + Number(correction),
    });
  }

  selectionChanged() {
    if (!this.state.restore) this.publishInspector({ ...DEFAULT_INSPECTOR, right: this.state.inspector.right });
  }
}

// A remote backend mounts its own kernel in the same document. Never share its pending restore.
const instances = new WeakMap<object, WorkspaceNavigation>();

export function workspaceNavigation(kernel: object): WorkspaceNavigation {
  let navigation = instances.get(kernel);
  if (!navigation) {
    navigation = new WorkspaceNavigation();
    instances.set(kernel, navigation);
  }
  return navigation;
}
