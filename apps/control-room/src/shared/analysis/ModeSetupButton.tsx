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

export function ModeSetupButton({ children, primary, ...props }: ModeSetupProps) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        disabled={props.disabled}
        disabledReason={props.disabledReason}
        size="sm"
        variant={primary ? "primary" : "secondary"}
        onClick={() => setOpen(true)}
      >{children}</Button>
      {open && <ModeSetupDialog {...props} close={() => setOpen(false)} />}
    </>
  );
}

type ModeDialogProps = Omit<ModeSetupProps, "children" | "primary"> & {
  readonly close: () => void;
  readonly wavevector?: string;
};

/** A mode keeps the sampling and passband of the selected spectrum revision. */
export function ModeSetupDialog(props: ModeDialogProps) {
  const { parent, frequencyHz, initialVolume, supportsVolume, fem, onCompute, wavevector, close } = props;
  const { spec } = parent.recipe;
  const [settings, setSettings] = useState({ volume: initialVolume, component: spec.component });
  const spatial = parent.datasetKind === "dsf_1d" || parent.datasetKind === "dsf_3d";
  const roi = spec.roi_box;
  const z = spec.z_range;
  return (
    <Dialog open onOpenChange={open => { if (!open) close(); }}>
      <DialogContent data-mode-settings="true" style={{ maxHeight: "calc(100dvh - 32px)" }}>
        <DialogHeader>
          <DialogTitle>Mode settings</DialogTitle>
          <DialogDescription>
            {quantity(frequencyHz, 1e-9, "")} GHz · {parent.label}
            {wavevector ? " · " + wavevector : spatial ? " · all wavevectors" : ""}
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
                {wavevector ? (
                  <p>{supportsVolume ? "2D · average Z and 3D · all layers" : "2D and 3D · one recorded layer"}</p>
                ) : supportsVolume ? (
                  <SegmentedControl
                    aria-label="Mode profile"
                    options={[{ value: "slice", label: "2D · average Z" }, { value: "volume", label: "3D · all layers" }]}
                    value={settings.volume ? "volume" : "slice"}
                    onValueChange={next => setSettings({ ...settings, volume: next === "volume" })}
                  />
                ) : <p>2D · one recorded layer</p>}
                <p className="text-fm-muted">{wavevector ? "Project each selected channel onto the signed wavevector before averaging over Z." : settings.volume
                  ? "Keep the complex field of each selected channel at each depth."
                  : "Show the strongest channel. Opposite phases can cancel when averaging over Z."}</p>
              </div>
            </>
          )}
          <section className="grid gap-1.5 rounded-fm-card border border-fm-border-subtle p-3">
            <h4 className="font-semibold">From spectrum · revision {parent.outputRevision}</h4>
            {spec.array_name && <p className="break-all">Recorded array · {spec.array_name}</p>}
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
  );
}
