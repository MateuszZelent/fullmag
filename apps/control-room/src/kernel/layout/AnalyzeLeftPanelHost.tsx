"use client";

import {
  Component,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ErrorInfo,
  type ReactNode,
} from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  useAnalysisContextSelector,
  type AnalyzeModuleId,
  type AnalyzeModulePlugin,
} from "@/kernel/analysis";

import { useKernel } from "../KernelContext";

interface BoundaryProps {
  readonly moduleId: AnalyzeModuleId;
  readonly children: ReactNode;
}

interface BoundaryState {
  readonly errorMessage: string | null;
}

class AnalyzeLeftPanelBoundary extends Component<BoundaryProps, BoundaryState> {
  state: BoundaryState = { errorMessage: null };

  static getDerivedStateFromError(error: unknown): BoundaryState {
    return {
      errorMessage:
        error instanceof Error
          ? error.message
          : "Analyze module panel failed to render.",
    };
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Error is contained in this plugin boundary so Explorer & shell keep running.
  }

  componentDidUpdate(prevProps: BoundaryProps): void {
    if (prevProps.moduleId !== this.props.moduleId && this.state.errorMessage) {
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
          Module panel error ({this.props.moduleId}): {this.state.errorMessage}
        </div>
      );
    }
    return this.props.children;
  }
}

function useAnalyzeRegistryVersion(): number {
  const versionRef = useRef(0);
  return useSyncExternalStore(
    (onStoreChange) =>
      ANALYZE_MODULE_REGISTRY.subscribe(() => {
        versionRef.current += 1;
        onStoreChange();
      }),
    () => versionRef.current,
    () => 0,
  );
}

/**
 * Mounts the active `AnalyzeModulePlugin.LeftPanel` lazily inside the left drawer
 * when `Analyze` is active and a Mauve module icon is selected.
 */
export function AnalyzeLeftPanelHost() {
  const kernel = useKernel();
  const activeModuleId = useAnalysisContextSelector((s) => s.activeModuleId, {
    store: kernel.analysisContext,
  });
  const registryVersion = useAnalyzeRegistryVersion();
  const [asyncState, setAsyncState] = useState<{
    moduleId: AnalyzeModuleId;
    plugin: AnalyzeModulePlugin | null;
    error: string | null;
  } | null>(null);

  const manifest = useMemo(() => {
    void registryVersion;
    return ANALYZE_MODULE_REGISTRY.getManifest(activeModuleId) ?? null;
  }, [activeModuleId, registryVersion]);

  const cachedPlugin = useMemo(() => {
    void registryVersion;
    return ANALYZE_MODULE_REGISTRY.getLoadedPlugin(activeModuleId) ?? null;
  }, [activeModuleId, registryVersion]);

  useEffect(() => {
    if (cachedPlugin) return;
    let cancelled = false;
    void ANALYZE_MODULE_REGISTRY.loadPlugin(activeModuleId)
      .then((plugin) => {
        if (!cancelled) {
          setAsyncState({ moduleId: activeModuleId, plugin, error: null });
        }
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setAsyncState({
            moduleId: activeModuleId,
            plugin: null,
            error:
              error instanceof Error
                ? error.message
                : `Could not load ${activeModuleId} panel.`,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeModuleId, cachedPlugin]);

  const loadedPlugin =
    cachedPlugin ?? (asyncState?.moduleId === activeModuleId ? asyncState.plugin : null);
  const loadError =
    cachedPlugin ? null : asyncState?.moduleId === activeModuleId ? asyncState.error : null;
  const LeftPanel = loadedPlugin?.LeftPanel ?? null;

  return (
    <section
      aria-label={`${manifest?.label ?? activeModuleId} panel`}
      className="fm-analyze-left-drawer"
      data-analyze-left-panel={activeModuleId}
    >
      {loadError ? (
        <div className="fm-analyze-left-drawer__status" role="alert">
          {loadError}
        </div>
      ) : LeftPanel ? (
        <AnalyzeLeftPanelBoundary moduleId={activeModuleId}>
          <LeftPanel moduleId={activeModuleId} />
        </AnalyzeLeftPanelBoundary>
      ) : (
        <div className="fm-analyze-left-drawer__status" role="status">
          Loading {manifest?.label ?? activeModuleId}…
        </div>
      )}
    </section>
  );
}
