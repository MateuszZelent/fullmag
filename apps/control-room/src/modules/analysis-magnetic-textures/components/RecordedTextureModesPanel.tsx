"use client";

import { useContext, useState, type JSX } from "react";
import { KernelContext } from "@/kernel/KernelContext";
import { useAnalysisContextSelector } from "@/kernel/analysis";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { recordedModeAvailability, recordedModeRequest, usableTrack } from "../recordedTextureModes";

/** Configure a source-bound phase reconstruction from recorded magnetization. */
export function RecordedTextureModesPanel(): JSX.Element {
  const kernel = useContext(KernelContext);
  const source = useAnalysisContextSelector(s => s.activeSource);
  const support = useMagneticTexturesSelector(s => s.spatialSupport);
  const discretization = useMagneticTexturesSelector(s => s.provenance.discretization);
  const tracks = useMagneticTexturesSelector(s => s.tracks);
  const focused = useMagneticTexturesSelector(s => s.focusedTrackId);
  const inspected = useMagneticTexturesSelector(s => s.inspectedFrameIndex);
  const [chosenTrack, setChosenTrack] = useState("");
  const [chosenFrame, setChosenFrame] = useState<string | null>(null);
  const [frequencies, setFrequencies] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const input = {source, support, discretization, tracks,
    baseTrackParameters:magneticTexturesStore.getBaseTrackParameters()};
  const unavailable = recordedModeAvailability(input);
  const availableTracks = support?.object_id ? tracks.filter(t => usableTrack(t, support.object_id!)) : [];
  const track = availableTracks.find(t => t.trackId === chosenTrack) ??
    availableTracks.find(t => t.trackId === focused) ?? availableTracks[0];
  const frame = chosenFrame === null
    ? track?.points.find(p => p.sampleIndex === inspected) ?? track?.points[0]
    : chosenFrame.trim() && Number.isSafeInteger(Number(chosenFrame))
      ? track?.points.find(p => p.sequence === Number(chosenFrame)) : undefined;

  return <section className="fm-magtex-card fm-magtex-region" aria-label="Recorded mode profiles">
    <h3 className="fm-magtex-card__title">Recorded mode profiles</h3>
    <p className="fm-magtex-card__subtitle">Reconstruct phase profiles from a saved magnetization series around a selected core. These profiles are not eigenmodes. Circular dichroism requires independently measured driven responses.</p>
    {unavailable && <p role="status">{unavailable}</p>}
    <form onSubmit={async e => {
      e.preventDefault();
      if (!kernel?.api || !track || !frame) return;
      setError(null);
      setBusy(true);
      try {
        const parameters = recordedModeRequest(input, track.trackId, frame.frameId, frequencies);
        await magneticTexturesStore.runAnalysis(kernel.api, "classify_modes", parameters);
      } catch (reason) {
        setError(reason instanceof Error ? reason.message : "Could not measure recorded profiles.");
      } finally { setBusy(false); }
    }}>
      <fieldset disabled={Boolean(unavailable) || !kernel?.api || busy}>
        <legend>Measurement settings</legend>
        <label className="fm-magtex-field-row">Core track
          <select className="fm-magtex-select" value={track?.trackId ?? ""} onChange={e => {
            setChosenTrack(e.target.value); setChosenFrame(null); setError(null);
          }}>
            {availableTracks.map(t => <option key={t.trackId} value={t.trackId}>{t.label}</option>)}
          </select>
        </label>
        <label className="fm-magtex-field-row">Equilibrium and core frame index
          <input className="fm-magtex-input" type="number" min={0} max={Math.max(0, (track?.points.length ?? 1) - 1)}
            step={1} value={chosenFrame ?? String(frame?.sequence ?? "")} onChange={e => {
              setChosenFrame(e.target.value); setError(null);
            }} />
          <span>{frame ? ` ${(frame.timeS * 1e12).toPrecision(5)} ps` : ""}</span>
        </label>
        <label className="fm-magtex-field-row">Frequencies (GHz)
          <input className="fm-magtex-input" value={frequencies} placeholder="e.g. 10, 15"
            onChange={e => { setFrequencies(e.target.value); setError(null); }} />
        </label>
        <p className="fm-magtex-card__subtitle">Enter up to eight distinct positive frequencies. The recording must span four periods of the lowest frequency and contain at least five samples per period. Frequencies must be separated by at least 2 / observation time.</p>
        <button type="submit" className="fm-magtex-btn fm-magtex-btn--primary"
          disabled={!track || !frame || !frequencies.trim()}>Measure recorded profiles</button>
      </fieldset>
    </form>
    {error && <p role="alert">{error}</p>}
  </section>;
}
