"use client";

import { Monitor, Moon, RotateCcw, Sun } from "lucide-react";
import { useId, useState, useSyncExternalStore, type ReactNode } from "react";

import { useTheme } from "@/design/theme/ThemeProvider";
import { DEFAULT_THEME_PREFERENCE } from "@/design/theme/themePreference";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, AlertDialogTrigger,
} from "@/shared/ui/AlertDialog";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

import { KIND_FILTERS, SORT_LABELS, coerceSort, isKindFilter, isSortKey, sortKeysFor } from "../model/recentRows";
import { startSettings } from "../model/startSettings";

import { homeAppearance, sameHomeAuthor, useHomeAppearance, type HomeAuthor } from "./SettingsSection.preferences";

const THEMES = [
  { title: "System", icon: Monitor, value: "system" },
  { title: "Light", icon: Sun, value: "light" },
  { title: "Dark", icon: Moon, value: "dark" },
] as const;
const VIEWS = [{ label: "List", value: "list" }, { label: "Grid", value: "grid" }] as const;
const LAYOUTS = [
  { label: "Studio", value: "studio" }, { label: "Focus", value: "focus" }, { label: "Gallery", value: "gallery" },
] as const;
const DENSITIES = [{ label: "Comfortable", value: "comfortable" }, { label: "Compact", value: "compact" }] as const;
const MOTION_MODES = [
  { label: "System", value: "system" },
  { label: "Always on", value: "always" },
  { label: "Off", value: "off" },
] as const;
const KIND_LABELS = { all: "All work", project: "Projects", script: "Scripts", result: "Results" };

function subscribeOsReducedMotion(onStoreChange: () => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => undefined;
  }
  const query = window.matchMedia("(prefers-reduced-motion: reduce)");
  query.addEventListener?.("change", onStoreChange);
  return () => query.removeEventListener?.("change", onStoreChange);
}

function readOsReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function SettingRow({ title, hint, children }: {
  readonly title: ReactNode;
  readonly hint?: string;
  readonly children: ReactNode;
}) {
  return (
    <div className="fm-prefs-row">
      <div><strong>{title}</strong>{hint && <p>{hint}</p>}</div>
      {children}
    </div>
  );
}

function ThemeSample({ mode }: { readonly mode: "light" | "dark" }) {
  return (
    <span className="fm-prefs-mini" data-theme={mode}>
      <span className="fm-prefs-mini__frame"><i /><b /><em /><em /><strong /><small /></span>
    </span>
  );
}

export function ResetAppearance() {
  const { setTheme } = useTheme();
  const [reset, setReset] = useState(false);
  const restore = () => {
    setTheme(DEFAULT_THEME_PREFERENCE);
    startSettings.update(startSettings.getServerSnapshot());
    const { density, glass, motion, motionMode, homeLayout } = homeAppearance.getServerSnapshot();
    homeAppearance.update({ density, glass, motion, motionMode, homeLayout });
    setReset(true);
  };
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button
          onBlur={() => setReset(false)}
          size="sm"
          title="Reset Home appearance and recent work"
          type="button"
          variant="ghost"
        >
          <RotateCcw aria-hidden="true" size={15} />{reset ? "Reset applied" : "Reset"}
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Reset appearance?</AlertDialogTitle>
          <AlertDialogDescription>
            Restore the default theme, Home layout, density, motion, transparency and recent work view.
            Your projects and author details stay unchanged.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Keep settings</AlertDialogCancel>
          <AlertDialogAction onClick={restore}>Reset appearance</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function AppearanceSettings() {
  const id = useId();
  const { preference, setTheme } = useTheme();
  const prefs = useHomeAppearance();
  const osReducedMotion = useSyncExternalStore(
    subscribeOsReducedMotion,
    readOsReducedMotion,
    () => false,
  );
  const recent = useSyncExternalStore(startSettings.subscribe, startSettings.getSnapshot, startSettings.getServerSnapshot);
  const motionHint =
    prefs.motionMode === "system" && osReducedMotion
      ? "System reduced motion is active, so animations are paused. Choose Always on to play startup and interface animations."
      : prefs.motionMode === "always"
        ? "Play startup and interface animations even when system reduced motion is enabled."
        : prefs.motionMode === "off"
          ? "Disable startup and interface animations."
          : "Follow your device’s reduced motion setting.";
  return (
    <>
      <section className="fm-prefs-panel">
        <div className="fm-prefs-heading">
          <div><h2>Appearance</h2><p>Changes apply immediately.</p></div>
          <ResetAppearance />
        </div>
        <fieldset className="fm-prefs-themes">
          <legend>Color theme</legend>
          <div>
            {THEMES.map(({ title, value, icon: Icon }) => (
              <label className="fm-prefs-theme" key={value}>
                <input
                  checked={preference === value}
                  name={`${id}-theme`}
                  onChange={() => setTheme(value)}
                  type="radio"
                  value={value}
                />
                <span aria-hidden="true" className="fm-prefs-theme__art">
                  {value !== "dark" && <ThemeSample mode="light" />}
                  {value !== "light" && <ThemeSample mode="dark" />}
                </span>
                <span className="fm-prefs-theme__label"><Icon aria-hidden="true" size={15} />{title}</span>
              </label>
            ))}
          </div>
        </fieldset>
        <SettingRow title="Home layout" hint="Choose how to arrange Overview.">
          <SegmentedControl aria-label="Home layout" options={LAYOUTS} value={prefs.homeLayout}
            onValueChange={(homeLayout) => homeAppearance.update({ homeLayout })} />
        </SettingRow>
        <SettingRow title="Interface density" hint="Adjust spacing in lists and panels.">
          <SegmentedControl aria-label="Interface density" options={DENSITIES} value={prefs.density}
            onValueChange={(density) => homeAppearance.update({ density })} />
        </SettingRow>
        <SettingRow title={<label htmlFor={`${id}-glass`}>Transparency</label>} hint="Show the background through glass panels.">
          <Switch checked={prefs.glass} id={`${id}-glass`} onCheckedChange={(glass) => homeAppearance.update({ glass })} />
        </SettingRow>
        <SettingRow title="Motion" hint={motionHint}>
          <SegmentedControl
            aria-label="Motion"
            options={MOTION_MODES}
            value={prefs.motionMode}
            onValueChange={(motionMode) => homeAppearance.update({ motionMode })}
          />
        </SettingRow>
      </section>
      <section className="fm-prefs-panel">
        <div><h2>Recent work</h2><p>Choose how Home displays your projects, scripts and results.</p></div>
        <SettingRow title="Default view">
          <SegmentedControl aria-label="Default view of the recent projects list" options={VIEWS} value={recent.defaultView}
            onValueChange={(defaultView) => startSettings.update({ defaultView })} />
        </SettingRow>
        <div className="fm-prefs-fields">
          <div>
            <label htmlFor={`${id}-kind`}>Show</label>
            <Select value={recent.recentKind} onValueChange={(recentKind) => {
              if (isKindFilter(recentKind)) {
                startSettings.update({ recentKind, recentSort: coerceSort(recentKind, recent.recentSort) });
              }
            }}>
              <SelectTrigger id={`${id}-kind`}><SelectValue /></SelectTrigger>
              <SelectContent>
                {KIND_FILTERS.map((kind) => <SelectItem key={kind} value={kind}>{KIND_LABELS[kind]}</SelectItem>)}
              </SelectContent>
            </Select>
          </div>
          <div>
            <label htmlFor={`${id}-sort`}>Sort by</label>
            <Select value={coerceSort(recent.recentKind, recent.recentSort)} onValueChange={(recentSort) => {
              if (isSortKey(recentSort)) startSettings.update({ recentSort });
            }}>
              <SelectTrigger id={`${id}-sort`}><SelectValue /></SelectTrigger>
              <SelectContent>
                {sortKeysFor(recent.recentKind).map((sort) => <SelectItem key={sort} value={sort}>{SORT_LABELS[sort]}</SelectItem>)}
              </SelectContent>
            </Select>
          </div>
        </div>
      </section>
    </>
  );
}

interface AuthorDraft {
  readonly base: HomeAuthor;
  readonly changes: Partial<HomeAuthor>;
}

export function AuthorSettings({ authorName, onDirty }: {
  readonly authorName?: string | null;
  readonly onDirty: (dirty: boolean) => void;
}) {
  const { author } = useHomeAppearance();
  const [draft, setDraft] = useState<AuthorDraft | null>(null);
  const [clearBase, setClearBase] = useState<HomeAuthor | null>(null);
  const [message, setMessage] = useState("");
  const conflict = draft !== null && !sameHomeAuthor(draft.base, author);
  // Only overlay fields the user actually edited. A removed email or ORCID stays removed.
  const profile = { ...author, name: author.name || authorName || "", ...draft?.changes };
  const initials = profile.name.trim().split(/\s+/).slice(0, 2).map((part) => Array.from(part)[0]).join("").toUpperCase();
  const edit = (field: keyof HomeAuthor, value: string) => {
    const base = draft?.base ?? author;
    const changes = { ...draft?.changes, [field]: value };
    const initial = field === "name" ? base.name || authorName || "" : base[field];
    if (value === initial) delete changes[field];
    const dirty = Object.keys(changes).length > 0;
    setDraft(dirty ? { base, changes } : null);
    setMessage("");
    onDirty(dirty);
  };
  const clearDraft = () => {
    setDraft(null);
    onDirty(false);
    setMessage("");
  };

  return (
    <section className="fm-prefs-panel">
      <div><h2>Author profile</h2><p>Your display name appears on Home. Existing project credits stay unchanged.</p></div>
      <div className="fm-prefs-person">
        <span aria-hidden="true">{initials || "FM"}</span>
        <div><h3>{profile.name.trim() || "Local profile"}</h3><p>Stored in this browser · separate from MicroLab</p></div>
      </div>
      <form aria-label="Author profile" className="fm-prefs-stack" onSubmit={(event) => {
        event.preventDefault();
        if (conflict) return;
        const result = homeAppearance.saveAuthor(profile, draft?.base ?? author);
        if (result === "conflict") {
          if (!draft) setMessage("The profile changed in another tab. Review the latest details before saving.");
          return;
        }
        clearDraft();
        setMessage(result === "saved" ? "Profile saved." : "Browser storage is blocked. Changes apply only to this session.");
      }}>
        <label>Display name
          <Input autoComplete="name" maxLength={100} name="name" readOnly={conflict} onChange={(e) => edit("name", e.target.value)}
            pattern={".*\\S.*"} required title="Enter your display name." value={profile.name} />
        </label>
        <label>Affiliation
          <Input autoComplete="organization" maxLength={160} name="affiliation" readOnly={conflict} onChange={(e) => edit("affiliation", e.target.value)}
            placeholder="University or research group" value={profile.affiliation} />
        </label>
        <div className="fm-prefs-fields">
          <label>Email address
            <Input autoComplete="email" maxLength={160} name="email" readOnly={conflict} onChange={(e) => edit("email", e.target.value)}
              placeholder="name@example.org" type="email" value={profile.email} />
          </label>
          <label>ORCID iD
            <Input autoComplete="off" maxLength={19} name="orcid" readOnly={conflict} onChange={(e) => edit("orcid", e.target.value.toUpperCase())}
              pattern="[0-9]{4}-[0-9]{4}-[0-9]{4}-[0-9]{3}[0-9X]" placeholder="0000-0000-0000-000X" spellCheck={false}
              title="Enter four groups of four characters, separated by hyphens." value={profile.orcid} />
          </label>
        </div>
        {conflict && (
          <>
            <p role="alert">
              The profile changed in another tab. Your edits appear alongside the latest details.
              Choose which changes to keep before saving.
            </p>
            <div className="fm-prefs-actions">
              <Button type="button" onClick={clearDraft} variant="secondary">Use latest profile</Button>
              <Button type="button" onClick={() => setDraft({ base: author, changes: draft.changes })} variant="secondary">
                Keep my edits
              </Button>
            </div>
          </>
        )}
        <div className="fm-prefs-actions">
          {!conflict && Object.values(author).some(Boolean) && (
            <AlertDialog onOpenChange={(open) => setClearBase(open ? author : null)}>
              <AlertDialogTrigger asChild>
                <Button size="sm" type="button" variant="ghost">Clear local profile</Button>
              </AlertDialogTrigger>
              <AlertDialogContent>
                <AlertDialogHeader>
                  <AlertDialogTitle>Clear local profile?</AlertDialogTitle>
                  <AlertDialogDescription>
                    This removes your saved details and current edits from this browser. Home will use the host name if one is available.
                  </AlertDialogDescription>
                </AlertDialogHeader>
                <AlertDialogFooter>
                  <AlertDialogCancel>Keep profile</AlertDialogCancel>
                  <AlertDialogAction variant="danger" onClick={() => {
                    if (!clearBase) return;
                    const result = homeAppearance.saveAuthor(homeAppearance.getServerSnapshot().author, clearBase);
                    if (result === "conflict") {
                      if (!draft) setMessage("The profile changed in another tab. Review the latest details before clearing it.");
                      return;
                    }
                    clearDraft();
                    setMessage(result === "saved" ? "Local profile cleared." : "Browser storage is blocked. Saved details may return after you reload.");
                  }}>Clear local profile</AlertDialogAction>
                </AlertDialogFooter>
              </AlertDialogContent>
            </AlertDialog>
          )}
          {!conflict && <Button type="button" disabled={!draft} onClick={clearDraft} variant="ghost">Revert</Button>}
          <Button type="submit" disabled={conflict} variant="primary">Save profile</Button>
        </div>
        {message && <p role="status">{message}</p>}
      </form>
    </section>
  );
}
