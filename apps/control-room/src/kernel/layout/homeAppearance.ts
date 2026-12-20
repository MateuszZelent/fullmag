"use client";

import { useSyncExternalStore } from "react";

export interface HomeAuthor {
  readonly name: string;
  readonly email: string;
  readonly affiliation: string;
  readonly orcid: string;
}

export type MotionPreference = "system" | "always" | "off";

export function sameHomeAuthor(a: HomeAuthor, b: HomeAuthor): boolean {
  return a.name === b.name && a.email === b.email && a.affiliation === b.affiliation && a.orcid === b.orcid;
}

export interface HomeAppearance {
  readonly author: HomeAuthor;
  readonly density: "compact" | "comfortable";
  readonly glass: boolean;
  readonly motion: boolean;
  readonly motionMode: MotionPreference;
  readonly homeLayout: "studio" | "focus" | "gallery";
}

const DISPLAY_KEY = "fullmag.home.appearance.v1";
const AUTHOR_KEY = "fullmag.home.author.v1";
type DisplaySettings = Omit<HomeAppearance, "author">;
const DEFAULTS: HomeAppearance = {
  author: { name: "", affiliation: "", email: "", orcid: "" },
  density: "comfortable",
  glass: true,
  motion: true,
  motionMode: "system",
  homeLayout: "studio",
};

function text(value: unknown, limit: number): string {
  return typeof value === "string" ? value.trim().slice(0, limit) : "";
}

function normalizeMotion(
  rawMode: unknown,
  rawMotion: unknown,
): { motion: boolean; motionMode: MotionPreference } {
  if (rawMode === "system" || rawMode === "always" || rawMode === "off") {
    return { motion: rawMode !== "off", motionMode: rawMode };
  }
  const motion = rawMotion !== false;
  return { motion, motionMode: motion ? "system" : "off" };
}

export function parseHomeAppearance(raw: unknown): HomeAppearance {
  if (!raw || typeof raw !== "object") return DEFAULTS;
  const data = raw as Partial<HomeAppearance>;
  const { motion, motionMode } = normalizeMotion(data.motionMode, data.motion);
  return {
    density: data.density === "compact" ? "compact" : "comfortable",
    motion,
    motionMode,
    glass: data.glass !== false,
    homeLayout: data.homeLayout === "focus" || data.homeLayout === "gallery" ? data.homeLayout : "studio",
    author: {
      name: text(data.author?.name, 100),
      email: text(data.author?.email, 160),
      affiliation: text(data.author?.affiliation, 160),
      orcid: text(data.author?.orcid, 19),
    },
  };
}

function read(key: string): unknown {
  try {
    return JSON.parse(window.localStorage.getItem(key) ?? "null");
  } catch {
    return null;
  }
}

function persist(key: string, value: HomeAuthor | DisplaySettings | null): boolean {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}

// Keep identity in its own record. Even simultaneous writes to display settings in another
// tab cannot recreate a cleared profile. Neither record contains MicroLab credentials.
class HomeAppearanceStore {
  private snapshot: HomeAppearance | null = null;
  private temporaryAuthor: { base: HomeAuthor; value: HomeAuthor } | null = null;
  private temporaryDisplay: DisplaySettings | null = null;
  private readonly listeners = new Set<() => void>();

  private readLatest(): HomeAppearance {
    const display = this.temporaryDisplay ?? parseHomeAppearance(read(DISPLAY_KEY));
    const latest = parseHomeAppearance({ ...display, author: read(AUTHOR_KEY) });
    if (!this.temporaryAuthor) return latest;
    if (sameHomeAuthor(this.temporaryAuthor.base, latest.author)) {
      return { ...latest, author: this.temporaryAuthor.value };
    }
    this.temporaryAuthor = null;
    return latest;
  }

  getSnapshot = (): HomeAppearance => {
    this.snapshot ??= this.readLatest();
    return this.snapshot;
  };

  getServerSnapshot = (): HomeAppearance => DEFAULTS;

  private onStorage = (event: StorageEvent) => {
    if (event.key !== null && event.key !== DISPLAY_KEY && event.key !== AUTHOR_KEY) return;
    try {
      if (event.storageArea && event.storageArea !== window.localStorage) return;
    } catch {
      return;
    }
    if (event.key === null || event.key === AUTHOR_KEY) this.temporaryAuthor = null;
    if (event.key === null || event.key === DISPLAY_KEY) this.temporaryDisplay = null;
    this.snapshot = this.readLatest();
    for (const listener of this.listeners) listener();
  };

  subscribe = (listener: () => void) => {
    if (!this.listeners.size && typeof window !== "undefined") {
      window.addEventListener?.("storage", this.onStorage);
      this.snapshot = this.readLatest();
    }
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
      if (!this.listeners.size && typeof window !== "undefined") {
        window.removeEventListener?.("storage", this.onStorage);
        this.snapshot = null;
      }
    };
  };

  saveAuthor(author: HomeAuthor, expected: HomeAuthor): "saved" | "temporary" | "conflict" {
    // The other tab's storage event may not have reached this document yet.
    const current = this.readLatest();
    if (!sameHomeAuthor(current.author, expected)) {
      this.snapshot = current;
      for (const listener of this.listeners) listener();
      return "conflict";
    }
    return this.commit(current, { author }) ? "saved" : "temporary";
  }

  update(patch: Partial<HomeAppearance>): boolean {
    const current = this.readLatest();
    const resolvedPatch: Partial<HomeAppearance> =
      patch.motionMode !== undefined && patch.motion === undefined
        ? { ...patch, motion: patch.motionMode !== "off" }
        : patch.motion !== undefined && patch.motionMode === undefined
          ? {
              ...patch,
              motionMode: patch.motion
                ? current.motionMode === "always"
                  ? "always"
                  : "system"
                : "off",
            }
          : patch;
    return this.commit(current, resolvedPatch);
  }

  private commit(current: HomeAppearance, patch: Partial<HomeAppearance>): boolean {
    const next = parseHomeAppearance({ ...current, ...patch });
    const { author, ...display } = next;
    let persisted = true;
    if (patch.author !== undefined) {
      const value = Object.values(author).some(Boolean) ? author : null;
      this.temporaryAuthor = persist(AUTHOR_KEY, value)
        ? null
        : { base: this.temporaryAuthor?.base ?? current.author, value: author };
      persisted = this.temporaryAuthor === null;
    }
    if (Object.keys(patch).some((key) => key !== "author")) {
      this.temporaryDisplay = persist(DISPLAY_KEY, display) ? null : display;
      persisted = persisted && this.temporaryDisplay === null;
    }
    this.snapshot = next;
    for (const listener of this.listeners) listener();
    return persisted;
  }

  resetForTests(): void {
    if (typeof window !== "undefined") window.removeEventListener?.("storage", this.onStorage);
    this.snapshot = null;
    this.temporaryAuthor = null;
    this.temporaryDisplay = null;
    this.listeners.clear();
  }
}

export const homeAppearance = new HomeAppearanceStore();

export function useHomeAppearance() {
  return useSyncExternalStore(
    homeAppearance.subscribe,
    homeAppearance.getSnapshot,
    homeAppearance.getServerSnapshot,
  );
}
