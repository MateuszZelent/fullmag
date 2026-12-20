"use client";

import React, { useCallback, useEffect, useId, useRef, useState } from "react";

import { cn } from "@/shared/utils/className";
import type { BrandLogoTheme } from "./fullmagLogoGeometry";
import { FullmagLogoShowcase } from "./FullmagLogoShowcase";
import { FullmagLogoVector, type BrandLogoVariant } from "./FullmagLogoVector";

/* ────────────────────────────────────────────────────────────
   FullmagLogo — Theme-Adaptive Pure-Vector Mark + Native <dialog> 3D Showcase
   Uses native <dialog closedby="any"> + showModal() with Modern Web Guidance
   light-dismiss and top-layer exit animation fallbacks.
   ────────────────────────────────────────────────────────── */

let cachedDisplayTransitionSupport: boolean | undefined;

function canTransitionDisplay(): boolean {
  if (cachedDisplayTransitionSupport !== undefined) return cachedDisplayTransitionSupport;
  if (
    typeof window === "undefined" ||
    !window.CSS?.supports?.("transition-behavior", "allow-discrete") ||
    !document.body
  ) {
    return false;
  }
  const probe = document.createElement("div");
  probe.style.cssText = "transition: display 1s allow-discrete !important; display: block;";
  document.body.appendChild(probe);
  const before = window.getComputedStyle(probe).display;
  probe.style.display = "none";
  cachedDisplayTransitionSupport =
    before === "block" && window.getComputedStyle(probe).display === "block";
  probe.remove();
  return cachedDisplayTransitionSupport;
}

function supportsTopLayerExit(): boolean {
  return (
    typeof window !== "undefined" &&
    Boolean(window.CSS?.supports?.("overlay", "auto")) &&
    canTransitionDisplay()
  );
}

function readDocumentTheme(): BrandLogoTheme {
  if (typeof document === "undefined") return "dark";
  const attr = document.documentElement.dataset.theme;
  if (attr === "light" || attr === "dark") return attr;
  if (typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  return "dark";
}

function useResolvedBrandTheme(): BrandLogoTheme {
  const [theme, setTheme] = useState<BrandLogoTheme>("dark");

  useEffect(() => {
    const sync = () => setTheme(readDocumentTheme());
    sync();

    const observer = new MutationObserver(sync);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });

    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    const handleMedia = () => sync();
    mq?.addEventListener("change", handleMedia);

    return () => {
      observer.disconnect();
      mq?.removeEventListener("change", handleMedia);
    };
  }, []);

  return theme;
}

interface FullmagLogoProps {
  readonly size?: number;
  readonly animate?: boolean;
  readonly spin?: boolean;
  readonly variant?: BrandLogoVariant;
  readonly className?: string;
}

export function FullmagLogo({
  size = 64,
  animate: _animate = false,
  spin = false,
  variant,
  className,
}: FullmagLogoProps) {
  void _animate;
  const theme = useResolvedBrandTheme();
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);

  const closeDialog = useCallback(async () => {
    const dialog = dialogRef.current;
    if (!dialog || !dialog.open) return;

    if (!supportsTopLayerExit()) {
      dialog.setAttribute("data-closing", "");
      const animations = dialog.getAnimations?.({ subtree: true }) ?? [];
      if (animations.length > 0) {
        await Promise.race([
          Promise.allSettled(animations.map((animation) => animation.finished)),
          new Promise((resolve) => window.setTimeout(resolve, 600)),
        ]);
      }
      if (!dialog.hasAttribute("data-closing")) return;
      dialog.removeAttribute("data-closing");
    }

    dialog.close();
  }, []);

  const openDialog = useCallback(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    dialog.removeAttribute("data-closing");
    setDialogOpen(true);
    if (!dialog.open) {
      dialog.showModal();
    }
  }, []);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;

    const handleCancel = (event: Event) => {
      event.preventDefault();
      void closeDialog();
    };
    const handleClose = () => {
      dialog.returnValue = "";
      setDialogOpen(false);
    };

    dialog.addEventListener("cancel", handleCancel);
    dialog.addEventListener("close", handleClose);

    // Progressive enhancement fallback for browsers without native <dialog closedby="any">
    let removeOutsideListeners: (() => void) | undefined;
    if (typeof HTMLDialogElement !== "undefined" && !("closedBy" in HTMLDialogElement.prototype)) {
      const isOutside = (event: PointerEvent) => {
        const rect = dialog.getBoundingClientRect();
        return (
          event.clientX < rect.left ||
          event.clientX > rect.right ||
          event.clientY < rect.top ||
          event.clientY > rect.bottom
        );
      };
      let pressedOutside = false;
      const onPointerDown = (event: PointerEvent) => {
        pressedOutside = isOutside(event);
      };
      const onPointerUp = (event: PointerEvent) => {
        if (pressedOutside && isOutside(event)) {
          void closeDialog();
        }
        pressedOutside = false;
      };
      dialog.addEventListener("pointerdown", onPointerDown);
      dialog.addEventListener("pointerup", onPointerUp);
      removeOutsideListeners = () => {
        dialog.removeEventListener("pointerdown", onPointerDown);
        dialog.removeEventListener("pointerup", onPointerUp);
      };
    }

    return () => {
      dialog.removeEventListener("cancel", handleCancel);
      dialog.removeEventListener("close", handleClose);
      removeOutsideListeners?.();
    };
  }, [closeDialog]);

  const resolvedVariant: BrandLogoVariant = variant ?? (size <= 20 ? "compact" : "mark");

  return (
    <>
      <button
        type="button"
        className={cn("fm-brand-trigger", className)}
        style={{ width: size, height: size }}
        aria-label="Open Fullmag 3D vector logo preview"
        onClick={openDialog}
      >
        <FullmagLogoVector
          theme={theme}
          variant={resolvedVariant}
          width={size}
          height={size}
          aria-hidden="true"
          className={cn(
            "select-none w-full h-full",
            spin && "animate-[spin_4s_linear_infinite]",
          )}
        />
      </button>

      <dialog
        ref={dialogRef}
        className="fm-brand-dialog"
        aria-labelledby={titleId}
        {...({ closedby: "any" } as React.DialogHTMLAttributes<HTMLDialogElement>)}
      >
        <header className="fm-brand-dialog__header">
          <div>
            <h1 id={titleId} className="fm-brand-dialog__title">
              FullMag — Hybrid FDM &amp; Delaunay FEM Vector Identity
            </h1>
            <p className="fm-brand-dialog__subtitle">
              Watertight 148 FDM quads ↔ 116 3D Delaunay FEM tetrahedra · 6-layer CAD inspection
            </p>
          </div>
          <button
            type="button"
            className="fm-brand-dialog__close"
            onClick={() => void closeDialog()}
          >
            Close
          </button>
        </header>
        <div className="fm-brand-dialog__body">
          {dialogOpen && <FullmagLogoShowcase initialTheme={theme} />}
        </div>
      </dialog>
    </>
  );
}

/* ────────────────────────────────────────────────────────────
   Compact Static Mark Variant (AppMenuBar / Header Brand Slot)
   ────────────────────────────────────────────────────────── */
export function FullmagMark({
  size = 32,
  className,
}: {
  readonly size?: number;
  readonly className?: string;
}) {
  return (
    <div className={cn("fm-brand-mark", className)} style={{ width: size, height: size }}>
      <FullmagLogo size={size} className="!w-full !h-full" />
    </div>
  );
}
