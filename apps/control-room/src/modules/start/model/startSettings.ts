import { isKindFilter, isSortKey, type KindFilter, type SortKey } from "./recentRows";

export type RecentView = "list" | "grid";

export interface StartSettings {
  readonly defaultView: RecentView;
  /** Which recents the Home list shows; remembered across sessions. */
  readonly recentKind: KindFilter;
  /** Last chosen sort; coerced to one the active kind offers when it is used. */
  readonly recentSort: SortKey;
}

const STORAGE_KEY = "fullmag.start-screen.settings";
const FIELDS = ["defaultView", "recentKind", "recentSort"] as const;
const fieldKey = (field: keyof StartSettings) => STORAGE_KEY + "." + field;
const DEFAULTS: StartSettings = { defaultView: "list", recentKind: "all", recentSort: "last_used" };

type Listener = () => void;

/** Anything stored that is not a known value falls back to its default. */
export function parseStartSettings(parsed: unknown): StartSettings {
  if (!parsed || typeof parsed !== "object") return DEFAULTS;
  const record = parsed as Record<string, unknown>;
  return {
    defaultView: record.defaultView === "grid" ? "grid" : "list",
    recentKind: isKindFilter(record.recentKind) ? record.recentKind : DEFAULTS.recentKind,
    recentSort: isSortKey(record.recentSort) ? record.recentSort : DEFAULTS.recentSort,
  };
}

// Read legacy settings as defaults. Each new field has its own key so even
// simultaneous writes to different fields cannot clobber one another.
function readStored(): StartSettings {
  let legacy = DEFAULTS;
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (raw) legacy = parseStartSettings(JSON.parse(raw));
  } catch {
    // Invalid legacy data must not mask current preferences.
  }
  const values: Record<string, unknown> = { ...legacy };
  for (const field of FIELDS) {
    try {
      const value = window.localStorage.getItem(fieldKey(field));
      if (value !== null) values[field] = value;
    } catch {
      break;
    }
  }
  return parseStartSettings(values);
}

class StartSettingsStore {
  private listeners = new Set<Listener>();
  // useSyncExternalStore needs a stable snapshot object between changes.
  private snapshot: StartSettings | null = null;

  private temporary: Partial<StartSettings> = {};

  private readLatest = () => ({ ...readStored(), ...this.temporary });

  private onStorage = (event: StorageEvent) => {
    if (event.key !== null && event.key !== STORAGE_KEY &&
        !FIELDS.some(field => fieldKey(field) === event.key)) return;
    try {
      if (event.storageArea && event.storageArea !== window.localStorage) return;
    } catch {
      return;
    }
    if (event.key === null) this.temporary = {};
    this.snapshot = this.readLatest();
    for (const listener of this.listeners) listener();
  };

  getSnapshot = (): StartSettings => {
    this.snapshot ??= typeof window === "undefined" ? DEFAULTS : this.readLatest();
    return this.snapshot;
  };

  getServerSnapshot = (): StartSettings => DEFAULTS;

  subscribe = (listener: Listener): (() => void) => {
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

  update(patch: Partial<StartSettings>): void {
    const next = parseStartSettings({ ...this.readLatest(), ...patch });
    for (const field of FIELDS) {
      if (patch[field] === undefined) continue;
      const { [field]: previous, ...rest } = this.temporary;
      try {
        window.localStorage.setItem(fieldKey(field), next[field]);
        if (previous !== undefined) this.temporary = rest;
      } catch {
        this.temporary = { ...rest, [field]: next[field] };
      }
    }
    this.snapshot = next;
    for (const listener of this.listeners) listener();
  }

  resetForTests(): void {
    this.snapshot = null;
    this.listeners.clear();
    this.temporary = {};
  }
}

export const startSettings = new StartSettingsStore();
