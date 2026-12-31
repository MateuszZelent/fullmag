"use client";

import {
  Component,
  type ErrorInfo,
  type ReactNode,
} from "react";

import {
  AnalyzeCatalogPanel,
  AnalyzeTreePanel,
} from "@/modules/analysis-plots/public";

import {
  useAnalyzeShellState,
  type AnalyzeLeftDrawerView,
} from "./analyzeShellState";

interface BoundaryProps {
  readonly view: AnalyzeLeftDrawerView;
  readonly children: ReactNode;
}

interface BoundaryState {
  readonly errorMessage: string | null;
}

class AnalyzeLeftDrawerBoundary extends Component<BoundaryProps, BoundaryState> {
  state: BoundaryState = { errorMessage: null };

  static getDerivedStateFromError(error: unknown): BoundaryState {
    return {
      errorMessage:
        error instanceof Error
          ? error.message
          : "Analyze left panel failed to render.",
    };
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Error is contained in this panel boundary so Explorer & shell keep running.
  }

  componentDidUpdate(prevProps: BoundaryProps): void {
    if (prevProps.view !== this.props.view && this.state.errorMessage) {
      this.setState({ errorMessage: null });
    }
  }

  render(): ReactNode {
    if (this.state.errorMessage) {
      return (
        <div
          className="fm-analyze-left-drawer__status"
          data-analyze-left-panel-error="true"
          role="alert"
        >
          Analyze panel error ({this.props.view}): {this.state.errorMessage}
        </div>
      );
    }
    return this.props.children;
  }
}

/**
 * Hosts the active Mauve Analyze left drawer (`Analyze Tree` or `＋ Add Analysis` catalog)
 * per Spec 36 §2 while keeping the global Workspace Explorer mounted and inert underneath.
 */
export function AnalyzeLeftPanelHost() {
  const leftDrawerView = useAnalyzeShellState((s) => s.leftDrawerView);
  const effectiveView = leftDrawerView === "analyze-catalog" ? "analyze-catalog" : "analyze-tree";

  return (
    <section
      aria-label={effectiveView === "analyze-catalog" ? "Add Analysis catalog" : "Analyze Tree"}
      className="fm-analyze-left-drawer"
      data-analyze-left-panel={effectiveView}
    >
      <AnalyzeLeftDrawerBoundary view={effectiveView}>
        {effectiveView === "analyze-catalog" ? (
          <AnalyzeCatalogPanel />
        ) : (
          <AnalyzeTreePanel />
        )}
      </AnalyzeLeftDrawerBoundary>
    </section>
  );
}
