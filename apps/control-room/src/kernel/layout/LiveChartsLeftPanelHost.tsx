"use client";

import { Component, type ErrorInfo, type ReactNode } from "react";

import { LiveChartsDataExplorer } from "@/modules/live-charts/public";

interface BoundaryProps {
  readonly children: ReactNode;
}

interface BoundaryState {
  readonly errorMessage: string | null;
}

class LiveChartsLeftPanelBoundary extends Component<
  BoundaryProps,
  BoundaryState
> {
  state: BoundaryState = { errorMessage: null };

  static getDerivedStateFromError(error: unknown): BoundaryState {
    return {
      errorMessage:
        error instanceof Error
          ? error.message
          : "Live Charts Data Explorer failed to render.",
    };
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Error is contained in this boundary so Explorer & workspace shell keep running.
  }

  render(): ReactNode {
    if (this.state.errorMessage) {
      return (
        <div
          className="fm-analyze-left-drawer__status"
          data-live-charts-left-panel-error="true"
          role="alert"
        >
          Live Charts panel error: {this.state.errorMessage}
        </div>
      );
    }
    return this.props.children;
  }
}

/**
 * Mounts the dedicated `LiveChartsDataExplorer` inside the left workspace drawer
 * when Live Charts is the active viewport and `leftDrawerMode === "live-charts"`.
 */
export function LiveChartsLeftPanelHost() {
  return (
    <section
      aria-label="Live Charts Data Explorer"
      className="fm-analyze-left-drawer fm-lc-left-drawer"
      data-live-charts-left-panel="true"
      style={{ overflow: "hidden" }}
    >
      <LiveChartsLeftPanelBoundary>
        <LiveChartsDataExplorer />
      </LiveChartsLeftPanelBoundary>
    </section>
  );
}
