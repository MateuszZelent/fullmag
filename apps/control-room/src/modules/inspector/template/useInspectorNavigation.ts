"use client";

import { useCallback, useState, useSyncExternalStore } from "react";

import type { InspectorLocation, InspectorNavigation as Navigation } from "@/kernel/layout/workspaceNavigation";

import { useInspectorHostContext } from "./InspectorHostContext";

const noSubscription = () => () => undefined;

/** Standalone templates keep their own controls, including other mounted right tools. */
export function useInspectorLocation(navigation?: Navigation) {
  const read = () => navigation?.getSnapshot().inspector;
  const readPending = () => Boolean(navigation?.getSnapshot().restore);
  const subscribe = navigation?.subscribe ?? noSubscription;
  const location = useSyncExternalStore(subscribe, read, read);
  const restoring = useSyncExternalStore(subscribe, readPending, readPending);
  return { location, restoring };
}

export function useInspectorTabLocation(navigation?: Navigation) {
  const read = () => navigation?.getSnapshot().inspector.tab;
  return useSyncExternalStore(navigation?.subscribe ?? noSubscription, read, read);
}

export function publishModeTab(navigation: Navigation, tab: string) {
  const state = navigation.getSnapshot();
  if (state.restore) navigation.cancelRestore(state.restore.id);
  if (navigation.getSnapshot().inspector.tab !== tab) navigation.publishInspector({ tab });
}

/** Controlled editors can also switch tabs from a field focus request. */
export function useInspectorModeTab(initial: string) {
  const navigation = useInspectorHostContext()?.navigation;
  const requested = useInspectorTabLocation(navigation);
  const [local, setLocal] = useState(initial);
  const select = useCallback((tab: string) => {
    if (navigation) publishModeTab(navigation, tab);
    else setLocal(tab);
  }, [navigation]);
  return [navigation ? requested ?? initial : local, select] as const;
}

type Section = { readonly id: string; readonly defaultOpen?: boolean; readonly flush?: boolean };

/** Store only deviations from the spec, retaining overrides on other mode tabs. */
export function publishSections(navigation: Navigation, targets: readonly Section[], open: boolean) {
  const { restore } = navigation.getSnapshot();
  if (restore) navigation.cancelRestore(restore.id);
  const { inspector } = navigation.getSnapshot();
  const sections = new Set(inspector.sections);
  const closed = new Set(inspector.closed);
  for (const section of targets) {
    if (section.flush) continue;
    sections.delete(section.id);
    closed.delete(section.id);
    if (open !== (section.defaultOpen ?? true)) {
      (open ? sections : closed).add(section.id);
    }
  }
  navigation.publishInspector({ sections: [...sections], closed: [...closed] });
}

export function sectionIsOpen(location: InspectorLocation, id: string, defaultOpen: boolean) {
  if (location.closed.includes(id)) return false;
  return location.sections.includes(id) || defaultOpen;
}
