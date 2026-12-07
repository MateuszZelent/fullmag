import { AlertTriangle } from "lucide-react";
import { useEffect, useId, useRef } from "react";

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
 * Relies on browser-managed Escape handling, focus trapping, inert backdrop,
 * and puts initial focus on the safe Cancel button for destructive actions.
 */
export function ConfirmDialog(props: ConfirmDialogProps) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const titleId = useId();
  const descId = useId();

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;

    if (props.open) {
      dialog.returnValue = "";
      if (!dialog.open) {
        dialog.showModal();
      }
    } else if (dialog.open) {
      dialog.close("cancel");
    }
  }, [props.open]);

  const handleClose = () => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const outcome = dialog.returnValue;
    dialog.returnValue = "";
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
            type="button"
            className="fm-button fm-button--secondary"
            autoFocus={Boolean(props.destructive)}
            onClick={() => dialogRef.current?.close("cancel")}
            data-testid="confirm-dialog-cancel"
          >
            {props.cancelLabel ?? "Anuluj"}
          </button>
          <button
            type="button"
            className={`fm-button ${props.destructive ? "fm-button--danger" : "fm-button--primary"}`}
            autoFocus={!props.destructive}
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
