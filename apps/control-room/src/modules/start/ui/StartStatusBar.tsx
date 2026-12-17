import type { ComputeProbeState, RecentIndexState } from "../model/types";
import type { StartPreferencesController } from "../model/useStartPreferences";

import { TelemetrySwitch, UpdateNoticeItem } from "./TelemetrySwitch";
import { describeCompute, describeIndexCount } from "./StartStatusBar.model";

export interface StartStatusBarProps {
  readonly compute: ComputeProbeState;
  readonly index: RecentIndexState;
  readonly sessionLabel?: string;
  /** Stored preferences; omitted, the strip shows neither the switch nor an update notice. */
  readonly preferences?: StartPreferencesController;
}

export function StartStatusBar({ compute, index, preferences, sessionLabel = "No active session" }: StartStatusBarProps) {
  const items = [
    sessionLabel,
    describeCompute(compute),
    describeIndexCount(index),
  ].filter((item): item is string => item !== null);
  return (
    <footer aria-label="Status" className="fm-start-status">
      {items.map((item) => (
        <span className="fm-start-status__item" data-status-text="" key={item}>
          {item}
        </span>
      ))}
      <UpdateNoticeItem notice={preferences?.update} />
      {preferences ? (
        <TelemetrySwitch onChange={preferences.setTelemetry} saving={preferences.saving} state={preferences.state} />
      ) : null}
    </footer>
  );
}
