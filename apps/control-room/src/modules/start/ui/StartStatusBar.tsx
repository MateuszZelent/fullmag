import type { ReactNode } from "react";
import type { ComputeProbeState, RecentIndexState } from "../model/types";
import type { StartPreferencesController } from "../model/useStartPreferences";

import { DesktopUpdates } from "./DesktopUpdates";
import { TelemetrySwitch, UpdateNoticeItem } from "./TelemetrySwitch";
import { describeCompute, describeIndexCount } from "./StartStatusBar.model";

export interface StartStatusBarProps {
  readonly buildStamp?: ReactNode;
  readonly compute: ComputeProbeState;
  readonly index: RecentIndexState;
  readonly sessionLabel?: string;
  /** Workspace preferences are independent of the optional desktop host. */
  readonly preferences?: StartPreferencesController;
}

export function StartStatusBar({ compute, index, preferences, buildStamp, sessionLabel = "No active session" }: StartStatusBarProps) {
  const items = [
    sessionLabel,
    describeCompute(compute),
    describeIndexCount(index),
  ].filter((item): item is string => item !== null);
  return (
    <footer aria-label="Status" className="fm-start-status">
      {buildStamp}
      {items.map((item) => (
        <span className="fm-start-status__item" data-status-text="" key={item}>
          {item}
        </span>
      ))}
      <DesktopUpdates fallback={<UpdateNoticeItem notice={preferences?.update} />} />
      {preferences ? (
        <TelemetrySwitch onChange={preferences.setTelemetry} saving={preferences.saving} state={preferences.state} />
      ) : null}
    </footer>
  );
}
