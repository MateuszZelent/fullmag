"use client";

import { useSyncExternalStore } from "react";

import { useKernel, useOptionalKernel } from "../KernelContext";
import { tauriInvoke } from "../persistence/ProjectDocumentController";
import {
  DEFAULT_SERVER_RUNTIME_CONTEXT,
  canUseLocalDesktopFs,
  isRemoteBackend,
  type ResolvedRuntimeContext,
} from "./runtimeContext";

const NOOP_SUBSCRIBE = () => () => undefined;
const DEFAULT_SNAPSHOT_READER = () => DEFAULT_SERVER_RUNTIME_CONTEXT;
const DETECT_TAURI_CLIENT = () => Boolean(tauriInvoke());
const DETECT_TAURI_SERVER = () => false;

/**
 * SSR-safe hook returning the current backend runtime context (deployment mode,
 * server capabilities, data root policy, upload limits, and auth state).
 */
export function useRuntimeContext(): ResolvedRuntimeContext {
  const kernel = useKernel();
  const controller = kernel.runtimeContext;
  return useSyncExternalStore(
    controller?.subscribe ?? NOOP_SUBSCRIBE,
    controller?.getSnapshot ?? DEFAULT_SNAPSHOT_READER,
    controller?.getServerSnapshot ?? DEFAULT_SNAPSHOT_READER,
  );
}

/**
 * SSR-safe variant of `useRuntimeContext()` usable inside components that may
 * also render in isolated tests without a surrounding `KernelProvider`.
 */
export function useOptionalRuntimeContext(): ResolvedRuntimeContext | null {
  const kernel = useOptionalKernel();
  const controller = kernel?.runtimeContext ?? null;
  const snapshot = useSyncExternalStore(
    controller?.subscribe ?? NOOP_SUBSCRIBE,
    controller?.getSnapshot ?? DEFAULT_SNAPSHOT_READER,
    controller?.getServerSnapshot ?? DEFAULT_SNAPSHOT_READER,
  );
  return controller ? snapshot : null;
}

/**
 * Fail-closed check for whether local Tauri desktop filesystem dialogs may be
 * invoked for the current workspace connection.
 */
export function useCanUseLocalDesktopFs(): boolean {
  return canUseLocalDesktopFs(useRuntimeContext());
}

/**
 * Variant of `useCanUseLocalDesktopFs()` that enforces strict fail-closed
 * `canUseLocalDesktopFs(runtimeContext)` whenever mounted inside `KernelProvider`,
 * and falls back to detecting the Tauri bridge only in kernel-less isolated tests.
 */
export function useOptionalCanUseLocalDesktopFs(): boolean {
  const ctx = useOptionalRuntimeContext();
  const hasTauri = useSyncExternalStore(
    NOOP_SUBSCRIBE,
    DETECT_TAURI_CLIENT,
    DETECT_TAURI_SERVER,
  );
  return ctx ? canUseLocalDesktopFs(ctx) : hasTauri;
}

/**
 * Returns `true` when the active workspace targets a remote or non-loopback
 * Fullmag backend.
 */
export function useIsRemoteBackend(): boolean {
  return isRemoteBackend(useRuntimeContext());
}
