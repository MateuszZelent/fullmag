import { AlertTriangle } from "lucide-react";
import { useId, useLayoutEffect, useRef } from "react";
import { wrapDialogTab } from "./PortalDialog";

export interface ConfirmDialogProps {
  readonly open: boolean;
  readonly title: string;
  readonly message: string;
  readonly confirmLabel?: string;
  readonly cancelLabel?: string;
  readonly destructive?: boolean;
  readonly onConfirm: () => void;
  readonly onCancel: () => void;
}

/**
 * Native top-layer modal confirmation dialog built on `<dialog>` + `showModal()`.
 * Synchronizes modal state via `useLayoutEffect`, intercepts `Escape` (`onCancel`)
 * synchronously, and programmatically places initial focus on Cancel for destructive
 * confirmations (or Confirm for non-destructive confirmations) right after `showModal()`.
 */
export function ConfirmDialog(props: ConfirmDialogProps) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const cancelBtnRef = useRef<HTMLButtonElement | null>(null);
  const confirmBtnRef = useRef<HTMLButtonElement | null>(null);
  const programmaticCloseRef = useRef(false);
  const titleId = useId();
  const descId = useId();

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;

    if (props.open) {
      if (!dialog.open) {
        dialog.returnValue = "";
        dialog.showModal();
        const targetBtn = props.destructive ? cancelBtnRef.current : confirmBtnRef.current;
        targetBtn?.focus();
      }
    } else if (dialog.open) {
      programmaticCloseRef.current = true;
      dialog.close("cancel");
    }
  });

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    return () => {
      if (dialog?.open) {
        programmaticCloseRef.current = true;
        dialog.close("cancel");
      }
    };
  }, []);

  const handleClose = () => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const outcome = dialog.returnValue;
    dialog.returnValue = "";
    if (programmaticCloseRef.current || dialog.open) {
      programmaticCloseRef.current = false;
      return;
    }
    if (outcome === "confirm") {
      props.onConfirm();
    } else {
      props.onCancel();
    }
  };

  const handleBackdropClick = (event: React.MouseEvent<HTMLDialogElement>) => {
    if (event.target === dialogRef.current) {
      dialogRef.current.close("cancel");
    }
  };

  return (
    <dialog
      ref={dialogRef}
      className="tl-native-dialog"
      aria-labelledby={titleId}
      aria-describedby={descId}
      onKeyDown={wrapDialogTab}
      onCancel={(event) => {
        if (event.target !== event.currentTarget) return;
        event.preventDefault();
        event.stopPropagation();
        props.onCancel();
      }}
      onClose={handleClose}
      onClick={handleBackdropClick}
      data-testid="confirm-dialog"
    >
      <div className="tl-native-dialog__panel">
        <div className="tl-native-dialog__head">
          {props.destructive ? (
            <AlertTriangle size={18} className="tl-stage-icon tl-stage-icon--fail" aria-hidden="true" />
          ) : null}
          <h2 id={titleId} className="tl-native-dialog__title">
            {props.title}
          </h2>
        </div>

        <p id={descId} className="tl-native-dialog__body">
          {props.message}
        </p>

        <div className="tl-native-dialog__actions">
          <button
            ref={cancelBtnRef}
            type="button"
            className="fm-button fm-button--secondary"
            onClick={() => dialogRef.current?.close("cancel")}
            data-testid="confirm-dialog-cancel"
          >
            {props.cancelLabel ?? "Anuluj"}
          </button>
          <button
            ref={confirmBtnRef}
            type="button"
            className={`fm-button ${props.destructive ? "fm-button--danger" : "fm-button--primary"}`}
            onClick={() => dialogRef.current?.close("confirm")}
            data-testid="confirm-dialog-confirm"
          >
            {props.confirmLabel ?? "Potwierdź"}
          </button>
        </div>
      </div>
    </dialog>
  );
}
