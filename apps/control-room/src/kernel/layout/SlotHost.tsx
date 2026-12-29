"use client";

import {
  Component,
  createElement,
  lazy,
  Suspense,
  useCallback,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";

import { useKernel } from "../KernelContext";
import { useLayoutSelector } from "./useLayout";
import type { ModuleConfig, ModuleManifest, ModuleProps, SlotId } from "../types";
import { resolveSlotModuleManifest } from "./SlotHost.model";

interface SlotHostProps {
  slotId: SlotId;
  /** Explicit manifest override — if null, auto-discover from kernel registry. */
  moduleManifest?: ModuleManifest | null;
  /** Stable fallback for a lazy module while its client chunk is loading. */
  loadingFallback?: ReactNode;
}

const CHUNK_LOAD_ERROR_PATTERN = /Loading chunk .* failed|ChunkLoadError/i;
const CHUNK_RETRY_DELAYS_MS = [250, 600] as const;

export function isChunkLoadError(error: unknown): boolean {
  if (!error || typeof error !== "object") return false;
  const candidate = error as { name?: unknown; message?: unknown };
  if (candidate.name === "ChunkLoadError") return true;
  return (
    typeof candidate.message === "string" &&
    CHUNK_LOAD_ERROR_PATTERN.test(candidate.message)
  );
}

function waitMs(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

function createLazyComponent(
  manifest: ModuleManifest,
): ComponentType<ModuleProps> {
  return lazy(async () => {
    let lastError: unknown;
    for (let attempt = 0; attempt <= CHUNK_RETRY_DELAYS_MS.length; attempt += 1) {
      try {
        return await (
          manifest.component as () => Promise<{ default: ComponentType<ModuleProps> }>
        )();
      } catch (error) {
        lastError = error;
        if (!isChunkLoadError(error) || attempt >= CHUNK_RETRY_DELAYS_MS.length) {
          throw error;
        }
        await waitMs(CHUNK_RETRY_DELAYS_MS[attempt]!);
      }
    }
    throw lastError;
  });
}

/**
 * Module-level cache for lazy-wrapped components.
 * Keyed by manifest.id so each module is wrapped once until evicted on retry.
 */
const lazyCache = new Map<string, ComponentType<ModuleProps>>();

interface ModuleErrorBoundaryProps {
  children: ReactNode;
  manifest: ModuleManifest;
  loadingFallback?: ReactNode;
  onRetry?: () => void;
}

interface ModuleErrorBoundaryState {
  error: Error | null;
  retryKey: number;
}

class ModuleErrorBoundary extends Component<
  ModuleErrorBoundaryProps,
  ModuleErrorBoundaryState
> {
  state: ModuleErrorBoundaryState = {
    error: null,
    retryKey: 0,
  };

  static getDerivedStateFromError(
    error: Error,
  ): Partial<ModuleErrorBoundaryState> {
    return { error };
  }

  private retry = () => {
    this.props.onRetry?.();
    this.setState(({ retryKey }) => ({
      error: null,
      retryKey: retryKey + 1,
    }));
  };

  private reloadPage = () => {
    if (typeof window !== "undefined") {
      window.location.reload();
    }
  };

  render() {
    if (this.state.error) {
      const chunkError = isChunkLoadError(this.state.error);
      return (
        <div className="fm-slot__error" role="alert">
          <strong>{this.props.manifest.title} failed to mount</strong>
          <span>{this.state.error.message}</span>
          <button type="button" onClick={this.retry}>
            Retry
          </button>
          {chunkError ? (
            <button type="button" onClick={this.reloadPage}>
              Reload page
            </button>
          ) : null}
        </div>
      );
    }

    return (
      <Suspense
        key={this.state.retryKey}
        fallback={
          <>
            <span hidden data-fm-slot-loading="" />
            {this.props.loadingFallback ?? <div className="fm-slot__loading">Loading…</div>}
          </>
        }
      >
        {this.props.children}
      </Suspense>
    );
  }
}

function ensureLazyCached(manifest: ModuleManifest): void {
  if (!lazyCache.has(manifest.id)) {
    lazyCache.set(manifest.id, createLazyComponent(manifest));
  }
}

/**
 * Renders a resolved module using createElement to avoid
 * react-hooks/static-components lint violations with dynamic component types.
 */
export function MountedModule({
  loadingFallback,
  manifest,
  kernel,
  slotId,
}: {
  manifest: ModuleManifest;
  kernel: ReturnType<typeof useKernel>;
  slotId: SlotId;
  loadingFallback?: ReactNode;
}) {
  const [retryAttempt, setRetryAttempt] = useState(0);
  const [config, setConfigState] = useState<ModuleConfig>({});
  const setConfig = useCallback(
    (patch: Partial<ModuleConfig>) =>
      setConfigState((prev) => ({ ...prev, ...patch })),
    [],
  );
  const handleRetry = useCallback(() => {
    lazyCache.delete(manifest.id);
    setRetryAttempt((prev) => prev + 1);
  }, [manifest.id]);

  ensureLazyCached(manifest);

  return (
    <ModuleErrorBoundary
      key={`${slotId}:${manifest.id}`}
      loadingFallback={loadingFallback}
      manifest={manifest}
      onRetry={handleRetry}
    >
      {createElement(lazyCache.get(manifest.id)!, {
        config,
        kernel,
        key: retryAttempt,
        moduleId: manifest.id,
        setConfig,
        slotId,
      })}
    </ModuleErrorBoundary>
  );
}

/**
 * SlotHost mounts a module into a named layout slot.
 *
 * Resolution order:
 * 1. Explicit `moduleManifest` prop (for testing / overrides)
 * 2. First module registered for this slotId in the kernel ModuleRegistry
 * 3. Empty placeholder
 */
export function SlotHost({ loadingFallback, slotId, moduleManifest }: SlotHostProps) {
  const kernel = useKernel();
  const activeModuleTab = useLayoutSelector((layout) => layout.activeModuleTab);

  let manifest: ModuleManifest | null = null;
  if (moduleManifest !== undefined) {
    manifest = moduleManifest;
  } else {
    const registered = kernel.modules.forSlot(slotId);
    manifest = resolveSlotModuleManifest(registered, activeModuleTab);
  }

  if (!manifest) {
    return (
      <section className="fm-slot" data-slot-id={slotId}>
        <div className="fm-slot__empty">No module mounted</div>
      </section>
    );
  }

  return (
    <section className="fm-slot" data-slot-id={slotId}>
      <MountedModule
        kernel={kernel}
        loadingFallback={loadingFallback}
        manifest={manifest}
        slotId={slotId}
      />
    </section>
  );
}
