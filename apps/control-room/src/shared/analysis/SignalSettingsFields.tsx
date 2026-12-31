"use client";

import type { AnalysisTargetScope, SourceInspectionRecord } from "@/kernel/analysis";
import { signalOperation, type SignalParams } from "@/shared/domain/analysis/signalSettings";
import { defaultWavevectorAngleDeg, effectiveSpaceTimeGridShape } from "@/shared/domain/analysis/stage2SignalPipeline";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

const windows = [
  ["hann", "Hann"], ["hamming", "Hamming"], ["blackman_harris", "Blackman–Harris"],
  ["rect", "Rectangular"], ["flattop", "Flat top"],
] as const;
export const signalComponents = [
  { value: "mx", label: "mx" }, { value: "my", label: "my" },
  { value: "mz", label: "mz" }, { value: "transverse", label: "m⊥" },
  { value: "mx_my", label: "x + y" }, { value: "mx_mz", label: "x + z" },
  { value: "my_mz", label: "y + z" }, { value: "all", label: "xyz" },
] as const;

export function SignalSettingsFields({
  moduleId, params, target, inspection, onPatch, part,
}: {
  readonly part?: "transform" | "filters";
  readonly moduleId: string;
  readonly params: SignalParams;
  readonly target: AnalysisTargetScope;
  readonly inspection?: SourceInspectionRecord | null;
  readonly onPatch: (changes: SignalParams) => void;
}) {
  const operation = signalOperation(moduleId, params);
  const spatial = operation === "dispersion_1d" || operation === "dispersion_3d";
  const line = operation === "dispersion_1d";
  const stft = operation === "stft";
  const meta = inspection?.trajectoryInspect;
  const fem = inspection?.isFemNodalTrajectory || meta?.axis_order === "fem_nodal" ||
    (inspection?.targetCatalog ?? meta?.target_catalog)?.discretization === "fem_nodal";
  const shape = effectiveSpaceTimeGridShape(meta?.grid_shape, target, inspection?.targetCatalog ?? meta?.target_catalog);
  const angle = typeof params.axisAngleDeg === "number" ? params.axisAngleDeg : defaultWavevectorAngleDeg(shape);
  const alongX = line && Math.abs(Math.sin(angle * Math.PI / 180)) < 1e-5;
  const alongY = line && Math.abs(Math.cos(angle * Math.PI / 180)) < 1e-5;
  const reductionLabel = alongX ? "Across Y and Z" : alongY ? "Across X and Z" : "Across Z";
  const averaging = spatial ? params.orthAvgMode : params.fftMethod ??
    (params.methodId === "temporal_fft_incoherent" ? "incoherent_power" : "coherent_mean");
  const power = averaging === "incoherent_power";

  const pick = (
    label: string, value: string, options: readonly (readonly [string, string])[],
    select: (next: string) => void,
  ) => (
    <div className="grid min-w-0 gap-1">
      <span>{label}</span>
      <Select value={value} onValueChange={select}>
        <SelectTrigger aria-label={label} density="compact"><SelectValue /></SelectTrigger>
        <SelectContent>
          {options.map(([id, name]) => <SelectItem key={id} value={id}>{name}</SelectItem>)}
        </SelectContent>
      </Select>
    </div>
  );
  const field = (key: string, label: string, unit: string, factor: number, placeholder: string) => {
    const raw = params[key];
    return (
      <label className="grid min-w-0 gap-1">
        <span>{label}{unit ? ` (${unit})` : ""}</span>
        <NumericDraftInput
          allowEmpty
          aria-label={label}
          className="min-w-0 tabular-nums"
          integer={unit === "frames"}
          placeholder={placeholder}
          value={typeof raw === "number" ? Number((raw / factor).toPrecision(14)) : null}
          onCommit={(v) => onPatch({
            [key]: v === null ? null : v * factor,
            ...(unit === "ns" ? { frameStart: null, frameEnd: null } : {}),
          })}
        />
      </label>
    );
  };
  const padding = (key: string, label: string) => pick(
    label, String(params[key] ?? 2), (spatial ? [1, 2, 4] : [1, 2, 4, 8]).map(n => [String(n), `×${n}`]),
    next => onPatch({ [key]: Number(next) }),
  );
  const section = "flex min-w-0 flex-col gap-2.5";
  const hint = "text-[11px] leading-relaxed text-fm-muted";
  const pair = "grid min-w-0 grid-cols-2 gap-2";
  return (
    <div className="flex min-w-0 flex-col gap-4 text-xs text-fm-primary" data-signal-parameters={moduleId}>
      {part !== "filters" && <section className={section}>
        <h4 className="font-semibold">Quantity &amp; Component</h4>
        <SegmentedControl
          aria-label="Component" columns={4} options={stft ? signalComponents.slice(0, 4) : signalComponents}
          value={String(params.component ?? "mz")}
          onValueChange={component => onPatch({ component })}
        />
        {params.component === "transverse" ? (
          <p className={hint}>Two transverse channels use the mean magnetization in the first selected frame.</p>
        ) : !stft && ["mx_my", "mx_mz", "my_mz", "all"].includes(String(params.component)) ? (
          <p className={hint}>The selected component powers are summed.</p>
        ) : null}
        {spatial ? pick("Wavevector axes", operation, [
          ["dispersion_1d", "Line · S(k, f)"], ["dispersion_3d", "Plane · S(kx, ky, f)"],
        ], next => onPatch({ operation: next, methodId: next })) : null}
        {line && (
          <>
            <div className={pair}>
              <div className="grid gap-1">
                <span>Direction</span>
                <SegmentedControl
                  aria-label="Direction"
                  options={[{ value: "0", label: "X" }, { value: "90", label: "Y" }]}
                  value={String(angle)}
                  onValueChange={next => onPatch({ axisAngleDeg: Number(next) })}
                />
              </div>
              <label className="grid min-w-0 gap-1">
                <span>Angle (°)</span>
                <NumericDraftInput aria-label="Wavevector angle (°)" value={angle}
                  onCommit={next => { if (next != null) onPatch({ axisAngleDeg: next }); }} />
              </label>
            </div>
            <p className={hint}>Measured from +X towards +Y. The signed k axis includes both propagation directions.</p>
          </>
        )}
        {stft ? (
          <p className={hint}>STFT averages the selected signal in space before each time transform.
            Opposite phases can cancel. Use a smaller region to isolate them.</p>
        ) : (
          <>
            {pick(spatial ? reductionLabel : "Spatial averaging", power ? "power" : "signal",
              [["signal", "Mean signal · coherent"], ["power", "Mean power · incoherent"]],
              next => onPatch(spatial
                ? { orthAvgMode: next === "power" ? "incoherent_power" : "coherent_magnetization" }
                : { fftMethod: next === "power" ? "incoherent_power" : "coherent_mean",
                    methodId: next === "power" ? "temporal_fft_incoherent" : "temporal_fft_coherent" }))}
            <p className={hint}>
              {spatial && !alongX && !alongY ? "The 2D transform keeps both in-plane axes. Only Z is averaged. " : ""}
              {power ? "Average power after each FFT to retain out-of-phase modes."
                : "Average before the FFT. Opposite phases can cancel."}
              {spatial && shape && (alongX ? shape[1] : alongY ? shape[0] : 1) * shape[2] === 1
                ? " With a single contribution both methods agree." : ""}
            </p>
          </>
        )}
      </section>}
      {part !== "transform" && <>
      <section className={section}>
        <h4 className="font-semibold">Time window</h4>
        <div className={pair}>
          {field("tStartS", "Start time", "ns", 1e-9, "First frame")}
          {field("tEndS", "End time", "ns", 1e-9, "Last frame")}
        </div>
        {meta?.uniform_sampling === false && (
          <p className={hint}>Compute checks the selected time steps. Choose an evenly spaced part of the recording.</p>
        )}
        <p className={hint}>Both endpoints are included. Clear a bound to use the recording limit.</p>
        {stft && <div className={pair}>
          {field("stftWindowSamples", "Segment", "frames", 1, "Auto")}
          {field("stftHopSamples", "Hop", "frames", 1, "Auto")}
        </div>}
        {stft && params.fftMethod === "incoherent_power" &&
          <button type="button" className="text-xs text-fm-accent"
            onClick={() => onPatch({ fftMethod: "coherent_mean" })}>Use mean signal for STFT</button>}
        {pick("Baseline removal", String(params.baseline ?? (operation === "temporal_fft" ? "initial" : "mean")), [
          ["mean", "Subtract mean"], ["initial", "Subtract first frame"], ["raw", "None (raw)"],
          ["initial_and_mean", "First frame and mean"],
        ], baseline => onPatch({ baseline }))}
        {pick("Detrend", String(params.detrend ?? "none"), [
          ["none", "None"], ["mean", "Remove constant"], ["linear", "Remove linear trend"],
        ], detrend => onPatch({ detrend }))}
        <div className={pair}>
          {pick("Time taper", String(params.window ?? "hann"), windows, window => onPatch({ window }))}
          {padding("zeroPadFactor", "FFT padding")}
        </div>
        {spatial && <div className={pair}>
          {pick("Space taper", String(params.spaceWindow ?? "hann"), windows, spaceWindow => onPatch({ spaceWindow }))}
          {padding("kZeroPadFactor", "Spatial padding")}
        </div>}
      </section>
      <section className={section}>
        <h4 className="font-semibold">Frequency filter</h4>
        <div className={pair}>
          {field("fMinHz", "Minimum frequency", "GHz", 1e9, "0")}
          {field("fMaxHz", "Maximum frequency", "GHz", 1e9,
            meta?.uniform_sampling && meta.nyquist_hz ? String(Number((meta.nyquist_hz / 1e9).toPrecision(6))) : "Nyquist")}
        </div>
        <label className="flex items-center justify-between gap-2">Remove DC
          <Switch aria-label="Remove DC" checked={(params.removeDcBin ?? stft) === true}
            onCheckedChange={removeDcBin => onPatch({ removeDcBin })} />
        </label>
        <p className={hint}>Bins outside the selected band are zeroed after the FFT. The frequency axis is unchanged.</p>
        {!stft && !fem && (
          <>
            {shape && shape[2] === 1 ? <span>Mode profile · 2D (one Z layer)</span>
              : pick("Mode profile", params.extractMode3d === true ? "volume" : "slice", [
              ["slice", "2D · average over Z"], ["volume", "3D · keep each layer"],
            ], next => onPatch({ extractMode3d: next === "volume" }))}
            <p className={hint}>Extract a profile at a selected frequency after Compute.{spatial ? " It includes all k." : ""}
              {" "}2D shows the strongest channel. {(!shape || shape[2] > 1) &&
                "The preferred profile appears first. Use 3D to keep the selected channels and depth."}</p>
          </>
        )}
        {pick("Compute device", String(params.computeDevice ?? "auto"), [
          ["auto", stft || fem ? "Automatic · CPU" : "Automatic"], ["cpu", "CPU"],
          ...(stft || fem ? [] : [["gpu", "GPU"]] as const),
        ], computeDevice => onPatch({ computeDevice }))}
      </section>
      </>}
    </div>
  );
}
