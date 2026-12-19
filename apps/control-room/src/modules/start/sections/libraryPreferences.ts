"use client";

import { useSyncExternalStore } from "react";

import { toast } from "@/shared/ui/toastStore";

interface LibraryPreferences {
  readonly favorites: readonly string[];
  readonly bookmarks: readonly string[];
  readonly progress: Readonly<Record<string, number>>;
  readonly readingSize: 0 | 1 | 2;
}

const STORAGE_KEY = "fullmag.start-screen.library.v1";
const defaults: LibraryPreferences = { favorites: [], bookmarks: [], progress: {}, readingSize: 0 };
const identifier = /^[a-z0-9-]{1,80}$/;

function readIds(value: unknown): readonly string[] {
  return Array.isArray(value)
    ? [...new Set(value.filter((id) => typeof id === "string" && identifier.test(id)))]
    : [];
}

function readPreferences(): LibraryPreferences {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return defaults;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return defaults;
    const data = parsed as Record<string, unknown>;
    const progress: Record<string, number> = {};
    if (data.progress && typeof data.progress === "object" && !Array.isArray(data.progress)) {
      for (const [id, steps] of Object.entries(data.progress)) {
        if (identifier.test(id) && typeof steps === "number" && Number.isSafeInteger(steps) && steps > 0) progress[id] = steps;
      }
    }
    return {
      favorites: readIds(data.favorites),
      bookmarks: readIds(data.bookmarks),
      progress,
      readingSize: data.readingSize === 1 || data.readingSize === 2 ? data.readingSize : 0,
    };
  } catch {
    return defaults;
  }
}

// Only small UI preferences live here. Blocked storage keeps a usable in-memory snapshot.
class LibraryPreferencesStore {
  private snapshot: LibraryPreferences | undefined;
  private readonly subscribers = new Set<() => void>();
  private sessionOnly = false;

  get = () => (this.snapshot ??= readPreferences());

  private onStorage = (event: StorageEvent) => {
    if (this.sessionOnly || (event.key !== null && event.key !== STORAGE_KEY)) return;
    this.snapshot = readPreferences();
    this.subscribers.forEach((notify) => notify());
  };

  subscribe = (notify: () => void) => {
    if (!this.subscribers.size) window.addEventListener("storage", this.onStorage);
    this.subscribers.add(notify);
    return () => {
      this.subscribers.delete(notify);
      if (!this.subscribers.size) {
        window.removeEventListener("storage", this.onStorage);
        // Re-read on the next visit to pick up writes made in another tab while away.
        if (!this.sessionOnly) this.snapshot = undefined;
      }
    };
  };

  update(patch: Partial<LibraryPreferences>) {
    this.snapshot = { ...this.get(), ...patch };
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(this.snapshot));
      this.sessionOnly = false;
    } catch {
      if (!this.sessionOnly) {
        toast.warning("Library changes are temporary", "This browser could not save library preferences. They will be lost on reload.");
      }
      this.sessionOnly = true;
    }
    this.subscribers.forEach((notify) => notify());
  }

  toggle(key: "favorites" | "bookmarks", id: string) {
    const ids = this.get()[key];
    this.update({ [key]: ids.includes(id) ? ids.filter((entry) => entry !== id) : [...ids, id] });
  }
}

export const libraryPreferences = new LibraryPreferencesStore();

export function useLibraryPreferences() {
  return useSyncExternalStore(libraryPreferences.subscribe, libraryPreferences.get, () => defaults);
}
