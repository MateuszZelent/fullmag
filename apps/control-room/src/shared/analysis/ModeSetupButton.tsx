"use client";

import { useState, type ReactNode } from "react";

import type { DerivedDataset } from "@/kernel/analysis";
import type { TrajectoryComponent } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/shared/ui/Dialog";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { signalComponents } from "./SignalSettingsFields";

interface ModeSetupProps {
  readonly children: ReactNode;
  readonly parent: DerivedDataset;
  readonly frequencyHz: number;
  readonly supportsVolume: boolean;
  readonly initialVolume: boolean;
  readonly fem?: boolean;
  readonly disabled?: boolean;
  readonly disabledReason?: string;
  readonly primary?: boolean;
  readonly onCompute: (volume: boolean, component?: TrajectoryComponent) => void;
}

function quantity(value: number | null | undefined, scale: number, fallback: string) {
  return value == null ? fallback : String(Number((value * scale).toPrecision(8)));
}

/** An extracted mode shares its frequency and sampling with the selected spectrum revision. */
export function ModeSetupButton(props: ModeSetupProps) {
  const { parent, frequencyHz, initialVolume, supportsVolume, fem, onCompute } = props;
  const { spec } = parent.recipe;
  const [settings, setSettings] = useState<{
    volume: boolean; component: TrajectoryComponent;
  } | null>(null);
  const close = () => setSettings(null);
  const spatial = parent.datasetKind === "dsf_1d" || parent.datasetKind === "dsf_3d";
  const roi = spec.roi_box;
  const z = spec.z_range;
  return (
    <>
      <Button
        disabled={props.disabled}
        disabledReason={props.disabledReason}
        size="sm"
        variant={props.primary ? "primary" : "secondary"}
        onClick={() => setSettings({ volume: initialVolume, component: spec.component })}
      >{props.children}</Button>
      {settings && (
        <Dialog open onOpenChange={open => { if (!open) close(); }}>
          <DialogContent data-mode-settings="true" style={{ maxHeight: "calc(100dvh - 32px)" }}>
            <DialogHeader>
              <DialogTitle>Mode settings</DialogTitle>
              <DialogDescription>
                {quantity(frequencyHz, 1e-9, "")} GHz · {parent.label}
                {spatial ? " · all wavevectors" : ""}
              </DialogDescription>
            </DialogHeader>
            <div className="fm-dialog__body grid min-h-0 gap-4 overflow-y-auto p-5 text-xs">
              {fem ? <p>FEM nodal vector field</p> : (
                <>
                  <div className="grid gap-1">
                    <span>Component</span>
                    <SegmentedControl<TrajectoryComponent>
                      aria-label="Mode component" columns={4} options={signalComponents} value={settings.component}
                      onValueChange={component => setSettings({ ...settings, component })}
                    />
                  </div>
                  <div className="grid gap-1">
                    <span>Mode profile</span>
                    {supportsVolume ? (
                      <SegmentedControl
                        aria-label="Mode profile"
                        options={[{ value: "slice", label: "2D · average Z" }, { value: "volume", label: "3D · all layers" }]}
                        value={settings.volume ? "volume" : "slice"}
                        onValueChange={next => setSettings({ ...settings, volume: next === "volume" })}
                      />
                    ) : <p>2D · one recorded layer</p>}
                    <p className="text-fm-muted">{settings.volume
                      ? "Keep the complex field of each selected channel at each depth."
                      : "Show the strongest channel. Opposite phases can cancel when averaging over Z."}</p>
                  </div>
                </>
              )}
              <section className="grid gap-1.5 rounded-fm-card border border-fm-border-subtle p-3">
                <h4 className="font-semibold">From spectrum · revision {parent.outputRevision}</h4>
                <p>{spec.frame_start != null || spec.frame_end != null
                  ? `Frames [${spec.frame_start ?? 0}, ${spec.frame_end ?? "end"})`
                  : `Time (ns) · ${quantity(spec.t_start_s, 1e9, "first")} – ${quantity(spec.t_end_s, 1e9, "last")}`}</p>
                <p>Band (GHz) · {quantity(spec.f_min_hz, 1e-9, "0")} – {quantity(spec.f_max_hz, 1e-9, "Nyquist")}
                  {spec.remove_dc_bin ? " · DC removed" : ""}</p>
                <p>Window · {spec.window} · ×{spec.zero_pad_factor} padding</p>
                <p>Baseline · {spec.baseline} · Detrend · {spec.detrend ?? "none"}</p>
                {(roi || z) && <p>{roi && `X [${roi[0]}, ${roi[1]}) · Y [${roi[2]}, ${roi[3]}) `}
                  {z && `Z [${z[0]}, ${z[1]})`}</p>}
                <p className="text-fm-muted">
                  To change the region, time window or filters, edit the spectrum in the Inspector and compute it again.
                </p>
              </section>
            </div>
            <DialogFooter>
              <Button type="button" variant="ghost" onClick={close}>Cancel</Button>
              <Button type="button" variant="primary" disabled={props.disabled} onClick={() => {
                close();
                onCompute(settings.volume, settings.component === spec.component ? undefined : settings.component);
              }}>Compute mode</Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </>
  );
}
