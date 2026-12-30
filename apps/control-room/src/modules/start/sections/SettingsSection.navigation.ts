"use client";

import { useSyncExternalStore } from "react";

import { HOME_PAGES } from "@/kernel/layout/homePages";
import { homeView } from "@/kernel/layout/homeView";

export type { AboutPage, SettingsPage } from "@/kernel/layout/homePages";

function panelSelection<T extends string>(section: keyof typeof HOME_PAGES, pages: readonly [T, ...T[]]) {
  const currentPage = (): T => {
    const snapshot = homeView.getSnapshot();
    if (snapshot.section !== section) return pages[0];
    return pages.find((page) => page === snapshot.page) ?? pages[0];
  };
  return {
    open(page: T) {
      homeView.setSection(section, page);
    },
    usePage() {
      return useSyncExternalStore(homeView.subscribe, currentPage, () => pages[0]);
    },
  };
}

const settings = panelSelection("settings", HOME_PAGES.settings);
const about = panelSelection("about", HOME_PAGES.about);

export const openSettingsPage = settings.open;
export const openAboutPage = about.open;
export const useSettingsPage = settings.usePage;
export const useAboutPage = about.usePage;
