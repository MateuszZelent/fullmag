import { useLayoutEffect, useRef, type KeyboardEvent, type ReactNode } from "react";

// Native showModal makes the document inert, but some browsers transfer
// focus to their own chrome at the first and last control.
export function wrapDialogTab(event: KeyboardEvent<HTMLDialogElement>) {
  if (event.key !== "Tab" || event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
  const dialog = event.currentTarget;
  const active = document.activeElement;
  if (active?.closest("dialog") !== dialog) return;
  const controls = Array.from(dialog.querySelectorAll<HTMLElement>(
    "a[href],button,input,textarea,select,summary,[tabindex],[contenteditable=true]",
  )).filter(el => el.tabIndex >= 0 && !el.matches(":disabled") && !el.closest("[inert]") &&
    el.closest("dialog") === dialog && el.getClientRects().length && getComputedStyle(el).visibility === "visible");
  const edge = event.shiftKey ? controls[0] : controls.at(-1);
  const target = event.shiftKey ? controls.at(-1) : controls[0];
  if (target && (active === edge || active === dialog)) {
    event.preventDefault();
    target.focus();
  }
}

type DialogProps = {
  label: string;
  className: string;
  children: ReactNode;
  onDismiss: () => void;
  testId?: string;
};

/** Mount only while open. Native modal focus, Escape and inert siblings apply to drawers too. */
export function PortalDialog({ label, className, children, onDismiss, testId }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const startedOutside = useRef(false);

  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    dialog.querySelector<HTMLElement>("[data-initial-focus]")?.focus({ preventScroll: true });
    return () => dialog.close();
  }, []);

  return (
    <dialog
      ref={ref}
      aria-label={label}
      className={"tl-modal " + className}
      data-testid={testId}
      onKeyDown={wrapDialogTab}
      onCancel={event => {
        // React propagates the native cancel event from nested confirmations.
        if (event.target !== event.currentTarget) return;
        event.preventDefault();
        onDismiss();
      }}
      onPointerDown={event => { startedOutside.current = event.target === event.currentTarget; }}
      onClick={event => {
        if (startedOutside.current && event.target === event.currentTarget) onDismiss();
        startedOutside.current = false;
      }}
    >
      {children}
    </dialog>
  );
}
