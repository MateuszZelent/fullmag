"use client";

import { Copy, Minus, Square, X, type LucideIcon } from "lucide-react";
import { useId, useRef, type ReactNode } from "react";

import { Button } from "@/shared/ui/Button";
import { useToolbarRovingFocus } from "@/shared/ui/useToolbarRovingFocus";
import { useDesktopWindow, type WindowAction } from "../runtime/useDesktopWindow";

type Desktop = NonNullable<ReturnType<typeof useDesktopWindow>>;

function WindowActionButton({ action, icon: Icon, label, run }: {
  readonly action: WindowAction;
  readonly icon: LucideIcon;
  readonly label: string;
  readonly run: Desktop["run"];
}) {
  const hintId = useId();
  const nativeHint = typeof HTMLButtonElement !== "undefined" && "interestForElement" in HTMLButtonElement.prototype
    && CSS.supports("position-area: block-end");
  return (
    <>
      <Button
        aria-label={label}
        className="fm-window-controls__button"
        data-window-action={action}
        onClick={() => run(action)}
        size="icon"
        type="button"
        variant="ghost"
        {...(nativeHint ? { interestfor: hintId } : { title: label })}
      >
        <Icon aria-hidden="true" size={action === "close" ? 16 : 14} strokeWidth={1.75} />
      </Button>
      {nativeHint ? (
        <span className="fm-tooltip fm-window-controls__hint" id={hintId} popover="hint">{label}</span>
      ) : null}
    </>
  );
}

function WindowControls({ desktop }: { readonly desktop: Desktop }) {
  const ref = useRef<HTMLDivElement>(null);
  const nativeFocus = "focusGroup" in HTMLElement.prototype;
  const navigate = useToolbarRovingFocus(ref, { itemSelector: "button", followTextDirection: true });
  const { maximized, run } = desktop;
  return (
    <div
      aria-label="Window controls"
      className="fm-window-controls"
      onKeyDown={nativeFocus ? undefined : navigate}
      ref={nativeFocus ? undefined : ref}
      role="toolbar"
      {...{ focusgroup: "toolbar wrap" }}
    >
      <div aria-label="Window size" className="fm-window-controls__size" role="group">
        <WindowActionButton action="minimize" icon={Minus} label="Minimize window" run={run} />
        <WindowActionButton
          action="toggle-maximize"
          icon={maximized ? Copy : Square}
          label={maximized ? "Restore window" : "Maximize window"}
          run={run}
        />
      </div>
      <span aria-orientation="vertical" className="fm-window-controls__divider" role="separator" />
      <WindowActionButton action="close" icon={X} label="Close window" run={run} />
      {desktop.error ? <span className="fm-window-controls__error" role="status">Window action unavailable</span> : null}
    </div>
  );
}

export function DesktopWindowFrame({ children }: { readonly children: ReactNode }) {
  const desktop = useDesktopWindow();
  return (
    <>
      {desktop ? (
        <div
          aria-hidden="true"
          className="fm-window-drag"
          data-desktop-window-drag=""
          onMouseDown={(event) => {
            if (event.button !== 0 || event.target !== event.currentTarget) return;
            event.preventDefault();
            desktop.run(event.detail === 2 ? "toggle-maximize" : "start-dragging");
          }}
        />
      ) : null}
      {children}
      {desktop ? <WindowControls desktop={desktop} /> : null}
    </>
  );
}
