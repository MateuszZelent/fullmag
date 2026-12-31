"use client";

import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, type ComponentPropsWithoutRef } from "react";
import {
  Group,
  type GroupImperativeHandle,
  type Layout,
  type LayoutChangedMeta,
  Panel,
  Separator,
} from "react-resizable-panels";

import { cn } from "@/shared/utils/className";
import {
  areExpectedPanelsRegistered,
  makePanelLayoutPersistenceKey,
  resolveStoredPanelLayoutForPanels,
  shouldPersistPanelLayout,
  type ResolvedStoredPanelLayout,
} from "./Resizable.model";

type ResizablePanelGroupProps = Omit<
  ComponentPropsWithoutRef<typeof Group>,
  "orientation"
> & {
  autoSaveId?: string;
  direction?: "horizontal" | "vertical";
  panelCount?: number;
  panelIds?: readonly string[];
};

export function readStoredPanelLayout(
  autoSaveId: string | undefined,
  panelCount: number | undefined,
  targetPanelIds?: readonly string[],
): ResolvedStoredPanelLayout | undefined {
  if (!autoSaveId || typeof window === "undefined") {
    return undefined;
  }

  try {
    const storedLayout = window.localStorage.getItem(autoSaveId);

    if (!storedLayout) {
      return undefined;
    }

    const parsedLayout: unknown = JSON.parse(storedLayout);

    if (!parsedLayout || typeof parsedLayout !== "object") {
      return undefined;
    }

    return resolveStoredPanelLayoutForPanels(
      parsedLayout,
      panelCount,
      targetPanelIds,
    );
  } catch {
    return undefined;
  }
}

export function ResizablePanelGroup({
  autoSaveId,
  className,
  direction = "horizontal",
  groupRef: externalGroupRef,
  onLayoutChanged,
  panelCount,
  panelIds,
  ...props
}: ResizablePanelGroupProps) {
  const groupRef = useRef<GroupImperativeHandle | null>(null);
  const panelIdsSignature = panelIds ? panelIds.join("|") : "";
  const stablePanelIds = useMemo(
    () => (panelIdsSignature ? panelIdsSignature.split("|") : undefined),
    [panelIdsSignature],
  );
  const persistenceKey = makePanelLayoutPersistenceKey(
    autoSaveId,
    panelCount,
    stablePanelIds,
  );
  const restoredKeyRef = useRef<string | null>(null);
  const effectRanForKeyRef = useRef<string | null>(null);
  const latestObservedLayoutRef = useRef<Layout | undefined>(undefined);
  const isRestoringRef = useRef(false);

  useImperativeHandle(externalGroupRef, (): GroupImperativeHandle => ({
    getLayout: () => groupRef.current?.getLayout() ?? {},
    setLayout: (layout) => groupRef.current?.setLayout(layout) ?? {},
  }), []);

  const attemptRestore = useCallback(
    (
      observedLayout: Layout | undefined,
      allowFinalizeOnSetLayoutError: boolean,
    ): boolean => {
      if (!autoSaveId || !persistenceKey) {
        restoredKeyRef.current = null;
        return false;
      }
      if (restoredKeyRef.current === persistenceKey) {
        return true;
      }

      const groupLayout = groupRef.current?.getLayout();
      const candidateLayout =
        observedLayout && Object.keys(observedLayout).length > 0
          ? observedLayout
          : groupLayout && Object.keys(groupLayout).length > 0
            ? groupLayout
            : latestObservedLayoutRef.current;

      if (
        !areExpectedPanelsRegistered(
          candidateLayout,
          panelCount,
          stablePanelIds,
        )
      ) {
        return false;
      }

      const registeredPanelIds =
        stablePanelIds ??
        (candidateLayout ? Object.keys(candidateLayout) : undefined);
      const resolved = readStoredPanelLayout(
        autoSaveId,
        panelCount,
        registeredPanelIds,
      );

      if (!resolved) {
        restoredKeyRef.current = persistenceKey;
        return true;
      }

      isRestoringRef.current = true;
      try {
        groupRef.current?.setLayout(resolved.layout);
        if (resolved.migrated) {
          try {
            window.localStorage.setItem(
              autoSaveId,
              JSON.stringify(resolved.layout),
            );
          } catch {
            // Ignore storage write errors while migrating legacy IDs.
          }
        }
        restoredKeyRef.current = persistenceKey;
        return true;
      } catch {
        // Never delete persisted ratios on transient panel-registration errors;
        // defer until panels finish registering, and if still rejected after
        // registration completes, leave existing storage untouched until next drag.
        if (allowFinalizeOnSetLayoutError) {
          restoredKeyRef.current = persistenceKey;
        }
        return false;
      } finally {
        isRestoringRef.current = false;
      }
    },
    [autoSaveId, panelCount, persistenceKey, stablePanelIds],
  );

  useEffect(() => {
    if (!autoSaveId || !persistenceKey) {
      restoredKeyRef.current = null;
      effectRanForKeyRef.current = null;
      return;
    }

    effectRanForKeyRef.current = persistenceKey;
    attemptRestore(undefined, false);
  }, [attemptRestore, autoSaveId, persistenceKey]);

  function handleLayoutChanged(layout: Layout, meta: LayoutChangedMeta): void {
    latestObservedLayoutRef.current = layout;

    if (isRestoringRef.current) {
      onLayoutChanged?.(layout, meta);
      return;
    }

    if (
      autoSaveId &&
      persistenceKey &&
      restoredKeyRef.current !== persistenceKey
    ) {
      // Panels may finish registering on the layout callback after the initial
      // effect ran; restore now without overwriting localStorage with defaults.
      // Only finalize on setLayout error if the mount effect already ran.
      attemptRestore(layout, effectRanForKeyRef.current === persistenceKey);
      onLayoutChanged?.(layout, meta);
      return;
    }

    if (
      autoSaveId &&
      shouldPersistPanelLayout(
        autoSaveId,
        panelCount,
        restoredKeyRef.current,
        stablePanelIds,
      )
    ) {
      try {
        window.localStorage.setItem(autoSaveId, JSON.stringify(layout));
      } catch {
        return;
      }
    }

    onLayoutChanged?.(layout, meta);
  }

  return (
    <Group
      className={cn("fm-resizable-group", className)}
      groupRef={groupRef}
      onLayoutChanged={handleLayoutChanged}
      orientation={direction}
      {...props}
    />
  );
}

export function ResizablePanel({
  className,
  ...props
}: ComponentPropsWithoutRef<typeof Panel>) {
  return <Panel className={cn("fm-resizable-panel", className)} {...props} />;
}

export function ResizableHandle({
  className,
  ...props
}: ComponentPropsWithoutRef<typeof Separator>) {
  return <Separator className={cn("fm-resize-handle", className)} {...props} />;
}
