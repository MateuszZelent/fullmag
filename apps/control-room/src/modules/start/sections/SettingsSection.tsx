"use client";

import { useState, useSyncExternalStore } from "react";

import { useTheme } from "@/design/theme/ThemeProvider";
import { WorkspaceLimitsSettings } from "@/kernel/layout/WorkspaceLimitsSettings";
import type { MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Button } from "@/shared/ui/Button";
import { DisabledReason } from "@/shared/ui/DisabledReason";
import { OverflowText } from "@/shared/ui/OverflowText";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Tabs, TabsList, TabsTrigger } from "@/shared/ui/Tabs";
import { ThemeSwitcher } from "@/shared/ui/ThemeSwitcher";

import type { ExecutionAvailability } from "../model/executionAvailability";
import { startSettings, type RecentView } from "../model/startSettings";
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

const VIEW_OPTIONS = [
  { label: "List", value: "list" },
  { label: "Grid", value: "grid" },
] as const satisfies readonly { label: string; value: RecentView }[];

const COMPUTE_SETTINGS_OPTIONS = [
  { label: "Overview", value: "overview" },
  { label: "Resources", value: "resources" },
  { label: "Profiles", value: "profiles" },
  { label: "Limits", value: "limits" },
] as const satisfies readonly { label: string; value: ComputeSettingsView }[];

type ComputeSettingsView = "overview" | "resources" | "profiles" | "limits";

function isComputeSettingsView(value: string): value is ComputeSettingsView {
  return (
    value === "overview" ||
    value === "resources" ||
    value === "profiles" ||
    value === "limits"
  );
}

interface SettingsSectionProps {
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
  const [computeView, setComputeView] = useState<ComputeSettingsView>("overview");
  const { theme, setTheme } = useTheme();
  const settings = useSyncExternalStore(
    startSettings.subscribe,
    startSettings.getSnapshot,
    startSettings.getServerSnapshot,
  );
  const locations =
    recent.state.kind === "ready" ? (recent.state.index.scannedLocations ?? []) : [];

  return (
    <div className="fm-settings-layout">
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <span className="fm-start-page-head__eyebrow">Workspace &amp; Host Configuration</span>
          <h1>Settings</h1>
          <p>
            Integrations, compute host telemetry and execution profiles, theme and list appearance,
            and indexed project locations.
          </p>
        </div>
      </header>

      {/* Card 1 — Integrations */}
      <div className="fm-ref-card fm-ref-card--integrations">
        <MicroLabAccountSettings client={microLab} />
      </div>

      {/* Card 2 — Compute & Execution */}
      <section
        aria-labelledby="fm-start-settings-compute-title"
        className="fm-start-section fm-ref-card fm-ref-card--compute"
      >
        <div className="fm-ref-card__head">
          <div>
            <h2 className="fm-ref-card__title" id="fm-start-settings-compute-title">
              Compute &amp; execution
            </h2>
            <p className="fm-ref-card__subtitle">
              Inspect hardware telemetry, solver runtime qualification, reusable execution profiles,
              and study resource limits.
            </p>
          </div>
        </div>

        <Tabs
          className="fm-settings-compute-tabs-root"
          onValueChange={(next) => {
            if (isComputeSettingsView(next)) setComputeView(next);
          }}
          value={computeView}
        >
          <TabsList
            aria-label="Compute settings sections"
            className="fm-settings-compute-tabs"
            presentation="segmented"
          >
            {COMPUTE_SETTINGS_OPTIONS.map((option) => (
              <TabsTrigger
                className="fm-settings-compute-tabs__trigger"
                data-value={option.value}
                key={option.value}
                value={option.value}
              >
                {option.label}
              </TabsTrigger>
            ))}
          </TabsList>
        </Tabs>

        <div
          className="fm-settings-compute-panel"
          hidden={computeView !== "overview" && computeView !== "resources"}
        >
          <ComputeEnvironmentSettings
            canEditNodePolicy={canEditNodePolicy}
            compute={compute}
            error={computeError}
            nodeInventory={nodeInventory}
            onRefresh={onRefreshCompute}
            onUpdateNodePolicy={onUpdateNodePolicy}
            refreshing={refreshing}
            stale={stale}
            view={computeView === "resources" ? "resources" : "overview"}
          />
        </div>

        <div className="fm-settings-compute-panel" hidden={computeView !== "profiles"}>
          <ExecutionProfilesSettings
            canPublishExecutionProfiles={canPublishExecutionProfiles}
            executionAvailability={executionAvailability}
            onPublishExecutionProfile={onPublishExecutionProfile}
          />
        </div>

        {computeView === "limits" ? (
          <div className="fm-settings-compute-panel fm-settings-limits-panel">
            <h3 className="fm-settings-limits-panel__title">Limits &amp; budgets</h3>
            <WorkspaceLimitsSettings />
          </div>
        ) : null}
      </section>

      {/* Card 3 — Appearance & Lists */}
      <section
        aria-labelledby="fm-start-set-appearance"
        className="fm-start-section fm-ref-card fm-settings-appearance"
      >
        <div className="fm-ref-card__head">
          <div>
            <h2 className="fm-ref-card__title" id="fm-start-set-appearance">
              Appearance &amp; recent lists
            </h2>
            <p className="fm-ref-card__subtitle">
              Switch between Catppuccin Mocha (Dark), Latte (Light), or system color mode, and
              choose the initial recent-projects presentation.
            </p>
          </div>
        </div>

        <div className="fm-settings-rows">
          <div className="fm-start-setting fm-settings-row">
            <div className="fm-settings-row__copy">
              <span className="fm-settings-row__label" id="fm-start-set-theme">
                Color theme
              </span>
              <span className="fm-settings-row__hint">
                Calibrated WCAG AA palette across Control Room and embedded docs.
              </span>
            </div>
            <ThemeSwitcher onThemeChange={setTheme} theme={theme} />
          </div>

          <div className="fm-start-setting fm-settings-row">
            <div className="fm-settings-row__copy">
              <span className="fm-settings-row__label" id="fm-start-set-view">
                Default view
              </span>
              <span className="fm-settings-row__hint">
                Initial layout for the recent projects list on Overview.
              </span>
            </div>
            <SegmentedControl
              aria-label="Default view of the recent projects list"
              onValueChange={(value) => startSettings.update({ defaultView: value })}
              options={VIEW_OPTIONS}
              value={settings.defaultView}
            />
          </div>
        </div>
      </section>

      {/* Card 4 — Indexed / Scanned Locations */}
      {workspace && workspace.state.kind === "ready" ? (
        <IndexedLocations workspace={workspace} />
      ) : (
        <ScannedLocations locations={locations} recent={recent} />
      )}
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
      className="fm-start-section fm-ref-card fm-settings-locations"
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
