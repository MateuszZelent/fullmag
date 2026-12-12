import { useLayoutEffect, useRef, type ReactNode } from "react";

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
      onCancel={event => {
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
