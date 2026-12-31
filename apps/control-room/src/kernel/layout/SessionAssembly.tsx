"use client";

import { Check, House, Layers3, Pause, Play, RotateCcw, RotateCw } from "lucide-react";
import { memo, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

import { Button } from "@/shared/ui/Button";
import { homeAppearance, useHomeAppearance, type MotionPreference } from "./homeAppearance";
import { homeView } from "./homeView";
import { isEmbeddedInstanceTab } from "./instanceTabs";
import { assemblyPlayer, presentAssembly } from "./sessionAssembly";
import { isDesktopSplashHosted } from "./startupSplashBridge";

const AssemblyHud = memo(function AssemblyHud({ startup }: { readonly startup: boolean }) {
  return (
    <div className="fm-assembly__hud" aria-hidden="true">
      <span>
        <Layers3 size={15} />
        {startup ? "FDM | FEM · Mirrored vortex" : "Sample model · 03 layers"}
      </span>
      <span data-assembly-phase="" suppressHydrationWarning />
    </div>
  );
});

const StartupProgressMeter = memo(function StartupProgressMeter({
  hidden,
}: {
  readonly hidden: boolean;
}) {
  return (
    <div className="fm-assembly__meter" data-percent="0" suppressHydrationWarning hidden={hidden}>
      <progress
        max={100}
        value={0}
        aria-label="Startup progress"
        suppressHydrationWarning
      />
    </div>
  );
});

export function AssemblyModel({
  failed,
  ready = false,
  onAssemblyChange,
}: {
  readonly failed: boolean;
  readonly ready?: boolean;
  readonly onAssemblyChange?: (assembled: boolean) => void;
}) {
  const startup = !!onAssemblyChange;
  const { motion, motionMode } = useHomeAppearance();
  const canvas = useRef<HTMLCanvasElement>(null);
  const handleMotionOverride = useCallback((mode: MotionPreference) => {
    homeAppearance.update({ motionMode: mode });
  }, []);

  useEffect(() => {
    if (startup && (isEmbeddedInstanceTab() || isDesktopSplashHosted())) {
      onAssemblyChange?.(true);
      return;
    }
    const player = canvas.current && assemblyPlayer(canvas.current, motion, motionMode);
    if (!player) {
      // Missing canvas support must never trap the user behind the overlay.
      onAssemblyChange?.(true);
      return;
    }
    return player.connect({
      motion,
      motionMode,
      failed,
      ready,
      onAssemblyChange,
      onMotionOverride: handleMotionOverride,
    });
  }, [failed, handleMotionOverride, motion, motionMode, onAssemblyChange, ready, startup]);

  return (
    <div className="fm-assembly__stage">
      <canvas
        aria-hidden="true"
        ref={canvas}
        data-startup-model={startup ? "" : undefined}
        suppressHydrationWarning
      />
      <svg
        className="fm-assembly__guide"
        viewBox="0 0 640 360"
        aria-hidden="true"
        fill="none"
        stroke="currentColor"
      >
        <path
          opacity=".36"
          d="M56 180H584 M320 35V325 M93 259 547 101 M93 101 547 259"
          strokeDasharray="3 5"
        />
        <ellipse cx="320" cy="180" rx="230" ry="97" opacity=".42" strokeDasharray="1 6" />
        <g transform="translate(320 180) scale(1 .42)">
          <circle r="195" opacity=".32" />
          <circle r="139" opacity=".42" />
          <circle
            className="fm-assembly__trace"
            r="166"
            strokeWidth="3"
            strokeLinecap="round"
            strokeDasharray="210 137.67"
          />
        </g>
        <path d="M311 180h18M320 171v18M90 173v14m460-14v14M313 83h14m-14 194h14" strokeWidth="1.5" />
      </svg>
      {startup && <span className="fm-assembly__logo" aria-hidden="true" />}
      <AssemblyHud startup={startup} />
      <div className="fm-assembly__controls" role="group" aria-label="Sample model">
        <Button
          variant="ghost"
          size="sm"
          type="button"
          aria-label="Rotate sample left"
          data-assembly-action="left"
        >
          <RotateCcw size={15} />
        </Button>
        <Button
          variant="ghost"
          size="sm"
          type="button"
          aria-label="Pause animation"
          data-assembly-action="pause"
          suppressHydrationWarning
        >
          <Pause size={15} />
          <Play size={15} />
        </Button>
        <Button
          variant="ghost"
          size="sm"
          type="button"
          aria-label="Rotate sample right"
          data-assembly-action="right"
        >
          <RotateCw size={15} />
        </Button>
        <Button
          variant="secondary"
          size="sm"
          type="button"
          className="fm-assembly__play-anyway"
          data-assembly-action="play-anyway"
          aria-label="Play startup animation despite reduced motion setting"
        >
          <Play size={13} aria-hidden="true" />
          Play anyway
        </Button>
      </div>
    </div>
  );
}

interface Props {
  readonly target: "session" | "home" | "workspace";
  readonly checking: boolean;
  readonly collectionReady: boolean;
  readonly error: "error" | "status-error" | "status-inconsistent" | null;
  readonly onRetry: () => void;
  readonly onPresented: () => void;
}

const subscribeNever = () => () => undefined;

export function SessionAssembly({
  target,
  checking,
  collectionReady,
  error,
  onRetry,
  onPresented,
}: Props) {
  const { motion, motionMode } = useHomeAppearance();
  const cover = useRef<HTMLDialogElement>(null);
  const [assembled, setAssembled] = useState(false);
  const hydrated = useSyncExternalStore(
    subscribeNever,
    () => true,
    () => false,
  );
  const connecting = target === "session";
  const waiting = checking || connecting;
  const failed = !!error;

  // Avoid calling dialog.showModal() after hydration: promoting <dialog> to
  // the browser Top Layer reparents an already-transferred OffscreenCanvas.
  // The overlay stays fixed at the top of the viewport with the app beneath
  // marked `inert`, and handles Escape directly while connecting.
  useEffect(() => {
    if (!connecting) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      homeView.open("home");
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [connecting]);

  useEffect(() => {
    if (waiting || !assembled) return;
    return presentAssembly(cover.current, motion, onPresented, motionMode);
  }, [assembled, motion, motionMode, onPresented, target, waiting]);

  const detail =
    error === "status-inconsistent"
      ? "The session changed while it was opening. Refresh its status or choose another session."
      : error === "status-error"
        ? "Fullmag found the session but could not read its status."
        : error
          ? "Fullmag could not reach the session service. Check the connection and try again."
          : !waiting
            ? target === "home"
              ? "Preparing Home and loading the application menu."
              : "Preparing the workspace and its tools."
            : collectionReady
              ? "Waiting for Fullmag to confirm the active session."
              : "Requesting the list of available sessions.";
  const step = !waiting ? 2 : collectionReady ? 1 : 0;
  return (
    <dialog
      ref={cover}
      className="fm-assembly"
      aria-modal="true"
      data-hydrated={hydrated ? "" : undefined}
      data-state={connecting ? "session-reconnecting" : "application-loading"}
      suppressHydrationWarning
      aria-labelledby="fm-assembly-title"
      onCancel={(event) => {
        event.preventDefault();
        if (connecting) homeView.open("home");
      }}
    >
      <div className="fm-assembly__brand">
        <span aria-hidden="true" />
        Fullmag
      </div>
      <AssemblyModel failed={failed} ready={!waiting && !failed} onAssemblyChange={setAssembled} />
      <div className="fm-assembly__copy" role="status">
        <h1 id="fm-assembly-title">
          {error
            ? "Couldn’t open the session"
            : !waiting
              ? "Loading modules"
              : collectionReady
                ? "Connecting to session"
                : "Connecting to Fullmag"}
        </h1>
        <p>{detail}</p>
      </div>
      <div className="fm-assembly__milestones">
        <StartupProgressMeter hidden={failed} />
        <ol className="fm-assembly__steps" aria-label="Startup sequence">
          {["Server", "Session", "Interface"].map((label, index) => (
            <li
              key={label}
              aria-current={index === step ? "step" : undefined}
              data-step={index < step ? "done" : index > step ? "pending" : error ? "error" : "active"}
            >
              <span aria-hidden="true">{index < step ? <Check size={12} /> : index + 1}</span>
              {label}
            </li>
          ))}
        </ol>
      </div>
      <div className="fm-assembly__actions">
        {error && (
          <Button type="button" onClick={onRetry} variant="primary">
            Retry
          </Button>
        )}
        {connecting && (
          <Button onClick={() => homeView.open("home")} variant="ghost" type="button">
            <House size={15} aria-hidden="true" /> Home
          </Button>
        )}
      </div>
    </dialog>
  );
}
