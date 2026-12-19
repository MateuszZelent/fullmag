"use client";

import { Check, House, Layers3, Pause, Play, RotateCcw, RotateCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { Button } from "@/shared/ui/Button";
import { useHomeAppearance } from "./homeAppearance";
import { homeView } from "./homeView";
import {
  assemblyPhase,
  claimAssemblyCanvas,
  createAssemblyRenderer,
  startupFrame,
  startupProgress,
  paintStartupProgress,
} from "./sessionAssembly";

export function AssemblyModel({
  failed,
  onAssembled,
}: {
  readonly failed: boolean;
  readonly onAssembled?: () => void;
}) {
  const startup = !!onAssembled;
  const clock = useRef({ seconds: 0, azimuth: 0 });
  const { motion } = useHomeAppearance();
  const canvas = useRef<HTMLCanvasElement>(null);
  const phase = useRef<HTMLSpanElement>(null);
  const controls = useRef<{
    rotate: (radians: number) => void;
    pause: (value: boolean) => void;
  } | null>(null);
  const [paused, setPaused] = useState(false);
  const [animated, setAnimated] = useState(false);
  const pauseRequested = useRef(false);
  const drag = useRef<number | null>(null);

  useEffect(() => {
    const element = canvas.current;
    const context = element?.getContext?.("2d");
    // A missing canvas or unmeasurable stage must never trap the user.
    if (!element || !context || typeof ResizeObserver === "undefined") {
      onAssembled?.();
      return;
    }
    const bar = startup ? (element.closest("dialog")?.querySelector("progress") ?? null) : null;
    let finished = false;
    const draw = createAssemblyRenderer(context);
    const prelude = claimAssemblyCanvas(element);
    if (prelude) clock.current = prelude;
    phase.current?.removeAttribute("data-assembly-phase");
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
    const forced = window.matchMedia("(forced-colors: active)");
    const root = document.documentElement;
    let previous = 0,
      time = clock.current.seconds,
      azimuth = clock.current.azimuth,
      frame = 0,
      width = 0,
      height = 0;
    let running = !pauseRequested.current;
    const canAnimate = () => !failed && motion && !reduced.matches && !forced.matches;
    const renderFrame = (now: number) => {
      frame = 0;
      if (document.hidden || !width || !height || forced.matches) return;
      const moving = canAnimate() && running;
      // Cap the illustrative canvas to 30 fps. A hidden tab never catches up.
      if (moving) frame = requestAnimationFrame(renderFrame);
      if (moving && previous && now - previous < 32) return;
      if (moving && previous) time += Math.min(80, now - previous) / 1000;
      previous = now;
      clock.current.seconds = time;
      clock.current.azimuth = azimuth;
      const t = failed ? 3.9 : !canAnimate() ? 11 : startup ? startupFrame(time) : time;
      draw(
        t,
        width,
        height,
        root.dataset.theme === "light",
        azimuth + Math.max(0, t - 10) * 0.17,
        failed,
      );
      // Keep the server-rendered guide until the first non-empty frame.
      if (!element.hasAttribute("data-drawn")) element.setAttribute("data-drawn", "");
      if (onAssembled && !failed && !finished) {
        paintStartupProgress(bar, startupProgress(t, false));
        if (startupProgress(t, true) === 100) {
          finished = true;
          onAssembled();
        }
      }
      const label = failed ? "Paused" : assemblyPhase(t);
      if (phase.current && phase.current.textContent !== label) phase.current.textContent = label;
    };
    const refresh = () => {
      if (frame) cancelAnimationFrame(frame);
      previous = 0;
      renderFrame(performance.now());
    };
    const update = () => {
      if (forced.matches) onAssembled?.();
      setAnimated(canAnimate());
      refresh();
    };
    controls.current = {
      rotate(delta) {
        azimuth += delta;
        refresh();
      },
      pause(value) {
        pauseRequested.current = value;
        running = !value;
        refresh();
      },
    };
    const resize = new ResizeObserver(([entry]) => {
      width = entry.contentRect.width;
      height = entry.contentRect.height;
      const scale = Math.min(window.devicePixelRatio || 1, 2);
      element.width = Math.round(width * scale);
      element.height = Math.round(height * scale);
      refresh();
    });
    resize.observe(element);
    const theme = new MutationObserver(refresh);
    theme.observe(root, { attributes: true, attributeFilter: ["data-theme"] });
    document.addEventListener("visibilitychange", refresh);
    reduced.addEventListener("change", update);
    forced.addEventListener("change", update);
    update();
    return () => {
      if (frame) cancelAnimationFrame(frame);
      resize.disconnect();
      theme.disconnect();
      controls.current = null;
      document.removeEventListener("visibilitychange", refresh);
      reduced.removeEventListener("change", update);
      forced.removeEventListener("change", update);
    };
  }, [failed, motion, onAssembled, startup]);

  return (
    <div className="fm-assembly__stage">
      <canvas
        aria-hidden="true"
        ref={canvas}
        data-startup-model={startup ? "" : undefined}
        suppressHydrationWarning
        onPointerDown={(event) => {
          if (!event.isPrimary || event.button !== 0) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = event.clientX;
        }}
        onPointerMove={(event) => {
          if (!event.isPrimary || drag.current === null) return;
          controls.current?.rotate((event.clientX - drag.current) * 0.012);
          drag.current = event.clientX;
        }}
        onLostPointerCapture={() => {
          drag.current = null;
        }}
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
      <div className="fm-assembly__hud" aria-hidden="true">
        <span>
          <Layers3 size={15} />
          Sample model · 03 layers
        </span>
        <span ref={phase} data-assembly-phase="" suppressHydrationWarning />
      </div>
      <div className="fm-assembly__controls" role="group" aria-label="Sample model">
        <Button
          variant="ghost"
          size="sm"
          type="button"
          aria-label="Rotate sample left"
          onClick={() => controls.current?.rotate(-0.33)}
        >
          <RotateCcw size={15} />
        </Button>
        {animated && (
          <Button
            variant="ghost"
            size="sm"
            type="button"
            aria-label={paused ? "Play animation" : "Pause animation"}
            onClick={() => {
              controls.current?.pause(!paused);
              setPaused(!paused);
            }}
          >
            {paused ? <Play size={15} /> : <Pause size={15} />}
          </Button>
        )}
        <Button
          variant="ghost"
          size="sm"
          type="button"
          aria-label="Rotate sample right"
          onClick={() => controls.current?.rotate(0.33)}
        >
          <RotateCw size={15} />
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

export function SessionAssembly({
  target,
  checking,
  collectionReady,
  error,
  onRetry,
  onPresented,
}: Props) {
  const { motion } = useHomeAppearance();
  const cover = useRef<HTMLDialogElement>(null);
  const [assembled, setAssembled] = useState(false);
  const finishModel = useCallback(() => setAssembled(true), []);
  const progress = useRef<HTMLProgressElement>(null);
  const connecting = target === "session";
  const waiting = checking || connecting;
  const failed = !!error;

  useEffect(() => {
    const dialog = cover.current;
    if (!dialog?.showModal) return;
    if (!dialog.open) dialog.showModal();
    return () => {
      if (dialog.open) dialog.close();
    };
  }, []);

  useEffect(() => {
    if (waiting || !assembled) return;
    const dialog = cover.current;
    const shell = dialog?.parentElement;
    const bar = progress.current;
    if (
      !dialog ||
      !shell ||
      typeof MutationObserver === "undefined" ||
      typeof requestAnimationFrame === "undefined"
    ) {
      onPresented();
      return;
    }
    // A resolved session is independent of lazy module readiness. Observe the
    // committed Suspense fallbacks, including the menu, until the target is painted.
    let frame = 0,
      cancelled = false;
    let fade: Animation | undefined;
    const pending = () => shell.querySelector("[data-fm-slot-loading]");
    const reveal = () => {
      frame = 0;
      if (cancelled || pending()) return;
      paintStartupProgress(bar, startupProgress(10, true));
      dialog.setAttribute("data-complete", "");
      if (
        !motion ||
        !dialog.animate ||
        window.matchMedia("(prefers-reduced-motion: reduce), (forced-colors: active)").matches
      ) {
        onPresented();
        return;
      }
      const effect = dialog.animate([{ opacity: 1 }, { opacity: 0 }], {
        delay: 180,
        duration: 760,
        easing: "cubic-bezier(.4,0,.2,1)",
        fill: "forwards",
      });
      fade = effect;
      void effect.finished.then(
        () => {
          if (!cancelled && fade === effect && !pending()) onPresented();
        },
        () => {},
      );
    };
    const check = () => {
      if (pending()) {
        if (frame) cancelAnimationFrame(frame);
        frame = 0;
        if (fade) {
          fade.cancel();
          dialog.removeAttribute("data-complete");
          paintStartupProgress(bar, startupProgress(10, false));
          fade = undefined;
        }
      } else if (!frame && !fade) {
        frame = requestAnimationFrame(() => {
          frame = requestAnimationFrame(reveal);
        });
      }
    };
    const observer = new MutationObserver(check);
    observer.observe(shell, { childList: true, subtree: true });
    check();
    return () => {
      cancelled = true;
      observer.disconnect();
      if (frame) cancelAnimationFrame(frame);
      fade?.cancel();
      if (dialog.isConnected) {
        dialog.removeAttribute("data-complete");
        paintStartupProgress(bar, startupProgress(10, false));
      }
    };
  }, [assembled, motion, onPresented, target, waiting]);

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
      data-state={connecting ? "session-reconnecting" : "application-loading"}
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
      <AssemblyModel failed={failed} onAssembled={finishModel} />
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
        <div className="fm-assembly__meter" data-percent="0" suppressHydrationWarning hidden={failed}>
          <progress
            ref={progress}
            max={100}
            value={0}
            aria-label="Startup progress"
            suppressHydrationWarning
          />
        </div>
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
