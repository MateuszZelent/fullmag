"use client";

import { Pause, Play, RotateCcw } from "lucide-react";

import type { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";
import { Button } from "@/shared/ui/Button";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { LivePhaseSlider } from "./SpatialModeLivePhase";

const SPEEDS = [
  { value: "0.5", label: "0.5×" },
  { value: "1", label: "1×" },
  { value: "2", label: "2×" },
] as const;

export type WaveSpeed = (typeof SPEEDS)[number]["value"];

interface Props {
  clock: AnalysisFieldOverlayPhaseClock;
  direction: string;
  playing: boolean;
  speed: WaveSpeed;
  onToggle: () => void;
  onPhase: (phaseRad: number) => void;
  onSpeed: (speed: WaveSpeed) => void;
}

export function DispersionPlaybackControls({ clock, direction, playing, speed, onToggle, onPhase, onSpeed }: Props) {
  const Icon = playing ? Pause : Play;
  return (
    <div role="group" aria-label="Wave playback"
      className="flex shrink-0 flex-wrap items-center gap-fm-2 px-fm-2 py-fm-1 text-xs tabular-nums">
      <Button size="sm" variant="primary" className="w-28" aria-label={playing ? "Pause phase animation" : "Play phase animation"}
        aria-pressed={playing} onClick={onToggle}>
        <Icon size={13} aria-hidden="true" />
        {playing ? "Pause wave" : "Play wave"}
      </Button>
      <strong className="text-fm-accent" title="Wavevector in sample coordinates">{direction}</strong>
      <div className="flex flex-1 items-center gap-fm-1 [&>input]:flex-1">
        <span className="fm-spatial-viewer__sym">φ</span>
        <LivePhaseSlider clock={clock} onChange={onPhase} />
      </div>
      <div className="flex items-center gap-fm-1">
        <Button size="sm" variant="ghost" aria-label="Reset phase" title="Pause at 0°" onClick={() => onPhase(0)}>
          <RotateCcw size={13} aria-hidden="true" />
        </Button>
        <Button size="sm" aria-label="Advance phase by 90 degrees" title="Pause and advance by a quarter cycle"
          onClick={() => onPhase((clock.uniform.value + Math.PI / 2) % (2 * Math.PI))}>
          +90°
        </Button>
      </div>
      <SegmentedControl aria-label="Playback speed" className="ml-auto shrink-0" options={SPEEDS}
        value={speed} onValueChange={onSpeed} />
    </div>
  );
}
