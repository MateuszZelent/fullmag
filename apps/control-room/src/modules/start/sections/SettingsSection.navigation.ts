"use client";

import { useSyncExternalStore } from "react";

import { startScreenStore } from "../model/startScreenState";

export type SettingsPage =
  | "appearance" | "author" | "microlab"
  | "compute" | "resources" | "profiles" | "limits" | "locations"
  | "telemetry" | "updates" | "diagnostics" | "license";

export type AboutPage =
  | "overview" | "engines" | "pipeline" | "physics"
  | "authors" | "citation" | "toolchain" | "license";

// The kernel owns the /home section. This private selection also lets shortcuts in the
// shell choose a panel before that section mounts, without another URL router.
function panelSelection<T extends string>(section: "settings" | "about", initial: T) {
  let selected = initial;
  const listeners = new Set<() => void>();
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  return {
    open(page: T) {
      selected = page;
      startScreenStore.setSection(section);
      for (const listener of listeners) listener();
    },
    usePage() {
      return useSyncExternalStore(subscribe, () => selected, () => initial);
    },
  };
}

const settings = panelSelection<SettingsPage>("settings", "appearance");
const about = panelSelection<AboutPage>("about", "overview");

export const openSettingsPage = settings.open;
export const openAboutPage = about.open;
export const useSettingsPage = settings.usePage;
export const useAboutPage = about.usePage;
