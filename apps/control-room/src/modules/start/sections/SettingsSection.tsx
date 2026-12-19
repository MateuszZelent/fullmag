"use client";

import {
  Activity, Cloud, Cpu, FolderSearch, Info, Layers, MemoryStick, Palette, RefreshCw,
  Scale, ShieldCheck, SlidersHorizontal, UserRound, type LucideIcon,
} from "lucide-react";
import { useId, useState } from "react";

import { WorkspaceLimitsSettings } from "@/kernel/layout/WorkspaceLimitsSettings";
import type { MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Button } from "@/shared/ui/Button";
import { DisabledReason } from "@/shared/ui/DisabledReason";
import { OverflowText } from "@/shared/ui/OverflowText";
import type { ExecutionAvailability } from "../model/executionAvailability";
import { startScreenStore } from "../model/startScreenState";
import type { StartPreferencesController } from "../model/useStartPreferences";
import type {
  ComputeNodeInventorySummary,
  ComputeProbeController,
  ComputeProbeState,
  ScannedLocation,
} from "../model/types";
import type { RecentIndexController } from "../model/useRecentIndex";
import type { WorkspaceItemsController } from "../model/useWorkspaceItems";

import { ComputeEnvironmentSettings } from "./ComputeEnvironmentSettings";
import { ExecutionProfilesSettings } from "./ExecutionProfilesSettings";
import { IndexedLocations } from "./IndexedLocations";
import { MicroLabAccountSettings } from "./MicroLabAccountSettings";

import { AppearanceSettings, AuthorSettings } from "./SettingsSection.appearance";
import {
  DiagnosticsPanel, LicensePanel, PrivacySettings, UpdateSettings, type HomeBuildProps,
} from "./SettingsSection.application";
import { openAboutPage, openSettingsPage, useSettingsPage, type SettingsPage } from "./SettingsSection.navigation";

const GROUPS: readonly {
  readonly label: string;
  readonly items: readonly [SettingsPage, string, LucideIcon][];
}[] = [
  { label: "Personal", items: [
    ["appearance", "Appearance", Palette], ["author", "Author profile", UserRound],
    ["microlab", "MicroLab account", Cloud],
  ] },
  { label: "Workspace", items: [
    ["compute", "Compute host", Cpu], ["resources", "Resources", MemoryStick],
    ["profiles", "Execution profiles", Layers], ["limits", "Limits & budgets", SlidersHorizontal],
    ["locations", "Indexed locations", FolderSearch],
  ] },
  { label: "Application", items: [
    ["telemetry", "Privacy & telemetry", ShieldCheck], ["updates", "Updates", RefreshCw],
    ["diagnostics", "Diagnostics", Activity], ["license", "License", Scale],
  ] },
];

interface SettingsSectionProps extends HomeBuildProps {
  readonly preferences?: StartPreferencesController;
  readonly authorName?: string | null;
  readonly microLab?: MicroLabClient;
  readonly recent: RecentIndexController;
  /** The workspace database API; "Indexed locations" is shown when it answers. */
  readonly workspace?: WorkspaceItemsController;
  readonly compute?: ComputeProbeState;
  readonly nodeInventory?: ComputeNodeInventorySummary;
  readonly canEditNodePolicy?: boolean;
  readonly onUpdateNodePolicy?: ComputeProbeController["updateNodePolicy"];
  readonly canPublishExecutionProfiles?: boolean;
  readonly onPublishExecutionProfile?: ComputeProbeController["publishExecutionProfile"];
  readonly refreshing?: boolean;
  readonly stale?: boolean;
  readonly computeError?: string | null;
  readonly onRefreshCompute?: () => void;
  readonly executionAvailability?: ExecutionAvailability;
}

export function SettingsSection({
  preferences,
  authorName,
  apiBuild,
  onBuildDetails,
  microLab,
  recent,
  workspace,
  compute,
  nodeInventory,
  canEditNodePolicy = false,
  onUpdateNodePolicy,
  canPublishExecutionProfiles = false,
  onPublishExecutionProfile,
  refreshing = false,
  stale = false,
  computeError = null,
  onRefreshCompute,
  executionAvailability,
}: SettingsSectionProps) {
  const page = useSettingsPage();
  const id = useId();
  const [authorDirty, setAuthorDirty] = useState(false);
  const [profileDirty, setProfileDirty] = useState(false);
  const [locationsDirty, setLocationsDirty] = useState(false);
  const indexed = workspace && workspace.state.kind !== "unavailable";
  const locationLabel = indexed ? "Indexed locations" : "Scanned locations";
  const locations = recent.state.kind === "ready" ? (recent.state.index.scannedLocations ?? []) : [];
  const dirty = (key: SettingsPage) =>
    (key === "author" && authorDirty) || (key === "profiles" && profileDirty) || (key === "locations" && locationsDirty);

  return (
    <div className="fm-prefs">
      <header className="fm-prefs-head">
        <h1>Settings</h1>
        <Button size="sm" onClick={() => openAboutPage("overview")} type="button" variant="ghost">
          <Info aria-hidden="true" size={16} /> About FullMag
        </Button>
      </header>
      <div className="fm-prefs-layout">
        <nav className="fm-prefs-nav" aria-label="Settings sections">
          {GROUPS.map((group) => (
            <div key={group.label}>
              <p>{group.label}</p>
              {group.items.map(([key, title, Icon]) => (
                <button
                  aria-controls={id}
                  aria-current={page === key ? "page" : undefined}
                  key={key}
                  onClick={() => openSettingsPage(key)}
                  type="button"
                >
                  <Icon aria-hidden="true" size={16} />
                  {key === "locations" ? locationLabel : title}
                  {dirty(key) && <span className="fm-prefs-dirty"><span className="sr-only">Unsaved changes</span></span>}
                </button>
              ))}
            </div>
          ))}
        </nav>
        <label className="fm-prefs-mobile">
          Section
          <select
            aria-label="Settings section"
            onChange={(event) => openSettingsPage(event.target.value as SettingsPage)}
            value={page}
          >
            {GROUPS.map((group) => (
              <optgroup key={group.label} label={group.label}>
                {group.items.map(([key, title]) => (
                  <option key={key} value={key}>{key === "locations" ? locationLabel : title}{dirty(key) ? " •" : ""}</option>
                ))}
              </optgroup>
            ))}
          </select>
        </label>
        <div className="fm-prefs-stack fm-prefs-body" id={id}>
          {page === "appearance" && <AppearanceSettings />}
          {/* Keep drafts and publication intent in their owning components when switching panels. */}
          <div hidden={page !== "author"}>
            <AuthorSettings authorName={authorName} onDirty={setAuthorDirty} />
          </div>
          {page === "microlab" && (
            <MicroLabAccountSettings
              client={microLab}
              onOpenMicroLab={() => startScreenStore.setSection("microlab")}
            />
          )}
          <div hidden={page !== "compute" && page !== "resources"}>
            <ComputeEnvironmentSettings
              canEditNodePolicy={canEditNodePolicy}
              compute={compute}
              error={computeError}
              nodeInventory={nodeInventory}
              onRefresh={onRefreshCompute}
              onUpdateNodePolicy={onUpdateNodePolicy}
              refreshing={refreshing}
              stale={stale}
              view={page === "resources" ? "resources" : "overview"}
            />
            <div className="fm-prefs-actions fm-prefs-related">
              {page === "resources" ? (
                <Button type="button" onClick={() => openSettingsPage("compute")} variant="secondary">Compute host</Button>
              ) : (
                <Button type="button" onClick={() => openSettingsPage("resources")} variant="secondary">Host resources</Button>
              )}
              <Button type="button" onClick={() => openSettingsPage("profiles")} variant="secondary">Execution profiles</Button>
              <Button type="button" onClick={() => openSettingsPage("limits")} variant="secondary">Limits &amp; budgets</Button>
            </div>
          </div>
          <div hidden={page !== "profiles"}>
            <ExecutionProfilesSettings
              canPublishExecutionProfiles={canPublishExecutionProfiles}
              executionAvailability={executionAvailability}
              onDraftChange={setProfileDirty}
              onPublishExecutionProfile={onPublishExecutionProfile}
            />
          </div>
          {page === "limits" && (
            <section className="fm-prefs-panel fm-prefs-limits">
              <h2>Limits &amp; budgets</h2>
              <WorkspaceLimitsSettings />
            </section>
          )}
          <div hidden={page !== "locations"}>
            {indexed && workspace ? (
              <IndexedLocations workspace={workspace} onDirty={setLocationsDirty} />
            ) : (
              <ScannedLocations locations={locations} recent={recent} />
            )}
          </div>
          {page === "telemetry" && <PrivacySettings preferences={preferences} />}
          {page === "updates" && <UpdateSettings apiBuild={apiBuild} onBuildDetails={onBuildDetails} preferences={preferences} />}
          {page === "diagnostics" && (
            <>
              <DiagnosticsPanel apiBuild={apiBuild} onBuildDetails={onBuildDetails} compute={compute}
                index={recent.state} refresh={onRefreshCompute} refreshing={refreshing} />
              <section className="fm-prefs-panel">
                <h2>Related settings</h2>
                <div className="fm-prefs-actions">
                  <Button onClick={() => openSettingsPage("compute")} type="button" variant="secondary">Compute host</Button>
                  <Button onClick={() => openAboutPage("toolchain")} type="button" variant="secondary">Toolchain</Button>
                </div>
              </section>
            </>
          )}
          {page === "license" && <LicensePanel />}
        </div>
      </div>
    </div>
  );
}

function ScannedLocations({
  recent,
  locations,
}: {
  readonly recent: RecentIndexController;
  readonly locations: readonly ScannedLocation[];
}) {
  const rebuildDisabled = recent.rebuilding || recent.state.kind === "unavailable";
  const rebuildReason = recent.rebuilding
    ? "Folder scan is currently in progress."
    : recent.state.kind === "unavailable"
      ? "Project folders are scanned by the desktop app."
      : null;

  const rebuildButton = (
    <Button
      disabled={rebuildDisabled}
      onClick={() => void recent.rebuild()}
      size="sm"
      type="button"
      variant="secondary"
    >
      {recent.rebuilding ? "Scanning…" : "Rebuild index"}
    </Button>
  );

  return (
    <section
      aria-labelledby="fm-start-set-locations"
      className="fm-prefs-panel fm-settings-locations"
    >
      <div className="fm-ref-card__head">
        <div>
          <h2 className="fm-ref-card__title" id="fm-start-set-locations">
            Scanned locations
          </h2>
          <p className="fm-ref-card__subtitle">
            Folders inspected by the host index for recent projects and study artifacts.
          </p>
        </div>
      </div>

      {locations.length > 0 ? (
        <ul className="fm-start-locations">
          {locations.map((location) => (
            <li className="fm-start-locations__item" key={location.path}>
              <OverflowText className="fm-start-locations__path">
                {location.path}
              </OverflowText>
              <span
                className="fm-start-locations__state"
                data-reachable={location.reachable === false ? "false" : "true"}
              >
                {location.reachable === false ? "unreachable" : "scanned"}
              </span>
            </li>
          ))}
        </ul>
      ) : (
        <p className="fm-start-inspector__note">
          {recent.state.kind === "unavailable"
            ? "Project folders are scanned by the desktop app."
            : "No folder has been scanned yet."}
        </p>
      )}

      <div className="fm-start-roots__actions">
        {rebuildReason ? (
          <DisabledReason reason={rebuildReason}>{rebuildButton}</DisabledReason>
        ) : (
          rebuildButton
        )}
      </div>
    </section>
  );
}
