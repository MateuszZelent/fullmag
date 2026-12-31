import type { HomeSection } from "./homeView";

/** URL identifiers in navigation order. The first page is shown for a bare section URL. */
export const HOME_PAGES = {
  settings: [
    "appearance", "author", "microlab",
    "compute", "resources", "profiles", "limits", "locations",
    "telemetry", "updates", "diagnostics", "license",
  ],
  about: [
    "overview", "engines", "pipeline", "physics",
    "authors", "citation", "toolchain", "license",
  ],
} as const;

export type SettingsPage = (typeof HOME_PAGES.settings)[number];
export type AboutPage = (typeof HOME_PAGES.about)[number];

export function normalizeHomePage(
  section: HomeSection | undefined,
  page?: string | null,
): string | null {
  if (section !== "settings" && section !== "about") return null;
  const key = page?.trim().toLowerCase();
  return HOME_PAGES[section].find((candidate) => candidate === key) ?? null;
}
