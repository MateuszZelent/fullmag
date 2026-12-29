"use client";

import { Copy, Download, ExternalLink, Package, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";

import type { ApiBuildIdentity } from "@/kernel/api/buildIdentity";
import { Button } from "@/shared/ui/Button";

import {
  FULLMAG_CITATION, FULLMAG_DOI_URL, FULLMAG_LICENSE, FULLMAG_LICENSE_URL, FULLMAG_NOTICE_URL,
} from "../model/aboutFullmag";
import { readBuildInfo, type BuildInfo } from "../model/buildInfo";
import { buildDiagnostics } from "../model/diagnostics";
import { TELEMETRY_EXPLANATION, updateNoticeText } from "../model/startPreferences";
import type { ComputeProbeState, RecentIndexState } from "../model/types";
import { useDesktopInvoke } from "../model/useDesktopInvoke";
import type { StartPreferencesController } from "../model/useStartPreferences";
import { DesktopUpdates } from "../ui/DesktopUpdates";
import { TelemetrySwitch } from "../ui/TelemetrySwitch";

import { ResetAppearance, SettingRow } from "./SettingsSection.appearance";
import { openAboutPage, openSettingsPage } from "./SettingsSection.navigation";

export interface HomeBuildProps {
  readonly apiBuild?: ApiBuildIdentity | null;
  readonly onBuildDetails?: () => void;
}

export function BuildDetailsButton({ onBuildDetails }: HomeBuildProps) {
  return onBuildDetails ? (
    <Button size="sm" type="button" onClick={onBuildDetails} variant="secondary">
      <Package aria-hidden="true" size={15} /> Build details
    </Button>
  ) : null;
}

export function BuildSummary({ apiBuild }: HomeBuildProps) {
  if (!apiBuild?.gitCommit && !apiBuild?.builtAtUtc) return <>API build unavailable</>;
  return (
    <span>
      API build {apiBuild.gitCommit?.slice(0, 8)}
      {apiBuild.builtAtUtc && <> · <time dateTime={apiBuild.builtAtUtc}>{apiBuild.builtAtUtc.slice(0, 10)} UTC</time></>}
    </span>
  );
}

export function CopyText({ text, title, accessibleLabel }: {
  readonly text: string;
  readonly title: string;
  readonly accessibleLabel?: string;
}) {
  const [message, setMessage] = useState("");
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setMessage("Copied");
    } catch {
      setMessage("Clipboard unavailable. Select the text to copy it.");
    }
  };
  return (
    <>
      <Button aria-label={accessibleLabel} onClick={() => void copy()} onBlur={() => setMessage("")} size="sm" type="button" variant="secondary">
        <Copy aria-hidden="true" size={14} />{title}
      </Button>
      {message && <span className="fm-prefs-note" role="status">{message}</span>}
    </>
  );
}

export function DownloadText({ text, name, title }: { readonly text: string; readonly name: string; readonly title: string }) {
  return (
    <Button asChild size="sm" variant="secondary">
      <a download={name} href={`data:text/plain;charset=utf-8,${encodeURIComponent(text)}`}>
        <Download aria-hidden="true" size={14} />{title}
      </a>
    </Button>
  );
}

export function PrivacySettings({ preferences }: { readonly preferences?: StartPreferencesController }) {
  return (
    <>
      <section className="fm-prefs-panel">
        <div><h2>Privacy &amp; telemetry</h2><p>{TELEMETRY_EXPLANATION}</p></div>
        <SettingRow title="Usage telemetry">
          {preferences ? (
            <TelemetrySwitch onChange={preferences.setTelemetry} saving={preferences.saving} state={preferences.state} />
          ) : <p>Workspace preferences unavailable.</p>}
        </SettingRow>
        <SettingRow title="Local diagnostics" hint="Preview the exact fields before copying a report.">
          <Button size="sm" onClick={() => openSettingsPage("diagnostics")} type="button" variant="secondary">Review report</Button>
        </SettingRow>
      </section>
      <section className="fm-prefs-panel">
        <h2>Local preferences</h2>
        <SettingRow title="Author details" hint="Your name, affiliation and optional identifiers are saved in this browser.">
          <Button size="sm" onClick={() => openSettingsPage("author")} type="button" variant="secondary">Edit author</Button>
        </SettingRow>
        <SettingRow title="MicroLab access" hint="Manage sign-in and saved access on this host.">
          <Button size="sm" onClick={() => openSettingsPage("microlab")} type="button" variant="secondary">Manage access</Button>
        </SettingRow>
        <SettingRow title="Personal display settings" hint="Restore the default appearance and recent work preferences.">
          <ResetAppearance />
        </SettingRow>
      </section>
    </>
  );
}

export function UpdateSettings({ preferences, apiBuild, onBuildDetails }: HomeBuildProps & {
  readonly preferences?: StartPreferencesController;
}) {
  return (
    <section className="fm-prefs-panel">
      <div><h2>Updates</h2><p>Update notices come from the workspace host.</p></div>
      <div className="fm-prefs-person">
        <span aria-hidden="true"><Package size={23} /></span>
        <div><h3>FullMag</h3><p><BuildSummary apiBuild={apiBuild} /></p></div>
        <BuildDetailsButton onBuildDetails={onBuildDetails} />
      </div>
      <SettingRow title="Workspace notice">
        <DesktopUpdates fallback={
          <p role="status">
            {preferences?.update ? updateNoticeText(preferences.update) :
              !preferences || preferences.state.kind === "unavailable" ? "Update notices unavailable." :
              preferences.state.kind === "loading" ? "Reading update notices…" : "No update notice from this host."}
          </p>
        } />
      </SettingRow>
    </section>
  );
}

export function DiagnosticsPanel({ apiBuild, onBuildDetails, compute, index, refresh, refreshing }: HomeBuildProps & {
  readonly compute: ComputeProbeState;
  readonly index: RecentIndexState;
  readonly refresh?: () => void;
  readonly refreshing?: boolean;
}) {
  const desktop = useDesktopInvoke();
  const [build, setBuild] = useState<BuildInfo | null>(null);
  const [capture, setCapture] = useState<{ now: Date; locale: string; userAgent: string } | null>(null);
  useEffect(() => {
    let active = true;
    void (desktop ? readBuildInfo() : Promise.resolve(null)).then((info) => {
      if (!active) return;
      setBuild(info);
      setCapture({ now: new Date(), locale: navigator.language, userAgent: navigator.userAgent });
    });
    return () => { active = false; };
  }, [desktop]);
  // Workspace errors and driver warnings may contain absolute paths or operator details.
  const text = capture && [
    buildDiagnostics({
      ...capture, build, host: desktop ? "desktop" : "browser",
      index: index.kind === "error" ? { kind: "error", message: "index unavailable" } : index,
      compute: compute ? { ...compute, warnings: [] } : compute,
    }),
    `API commit: ${apiBuild?.gitCommit ?? "unavailable"}`,
    `Built at (UTC): ${apiBuild?.builtAtUtc ?? "unavailable"}`,
    `Worktree: ${apiBuild?.worktreeState ?? "unavailable"}`,
    `Source snapshot (SHA-256): ${apiBuild?.sourceSnapshot ?? "unavailable"}`,
  ].join("\n");
  return (
    <section className="fm-prefs-panel">
      <div className="fm-prefs-heading">
        <div><h2>Diagnostics</h2><p>Review the report before sharing. It stays on this device.</p></div>
        {refresh && (
          <Button disabled={refreshing} onClick={() => {
            setCapture({ now: new Date(), locale: navigator.language, userAgent: navigator.userAgent });
            refresh();
          }} size="sm" type="button" variant="secondary">
            <RefreshCw aria-hidden="true" size={14} />{refreshing ? "Refreshing…" : "Refresh"}
          </Button>
        )}
      </div>
      {text ? (
        <>
          <pre aria-label="Diagnostics preview" className="fm-prefs-code" role="region" tabIndex={0}><code>{text}</code></pre>
          <div className="fm-prefs-actions">
            <CopyText title="Copy diagnostics" text={text} />
            <DownloadText title="Save text file" text={text} name="FullMag-diagnostics.txt" />
            <BuildDetailsButton onBuildDetails={onBuildDetails} />
          </div>
        </>
      ) : <p role="status">Preparing report…</p>}
    </section>
  );
}

export function LicensePanel() {
  return (
    <>
      <section className="fm-prefs-panel">
        <h2>License &amp; attribution</h2>
        <p>{FULLMAG_LICENSE}</p>
        <div className="fm-prefs-actions">
          <Button asChild size="sm" variant="secondary">
            <a href={FULLMAG_NOTICE_URL} target="_blank" rel="noopener noreferrer">
              FullMag attribution terms <ExternalLink aria-hidden="true" size={14} />
            </a>
          </Button>
          <Button asChild size="sm" variant="secondary">
            <a href={FULLMAG_LICENSE_URL} target="_blank" rel="noopener noreferrer">
              GNU GPL v3 <ExternalLink aria-hidden="true" size={14} />
            </a>
          </Button>
        </div>
      </section>
      <section className="fm-prefs-panel">
        <h2>Scientific citation</h2>
        <p>{FULLMAG_CITATION}</p>
        <div className="fm-prefs-actions">
          <Button size="sm" type="button" variant="primary" onClick={() => openAboutPage("citation")}>Cite FullMag</Button>
          <CopyText title="Copy DOI" text={FULLMAG_DOI_URL} />
        </div>
      </section>
    </>
  );
}
