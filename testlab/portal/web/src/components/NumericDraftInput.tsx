import { useEffect, useState } from "react";
import { parseNumericDraft, type ParseNumericDraftOptions } from "../model/v2Helpers";

export { parseNumericDraft, type ParseNumericDraftOptions };

export interface NumericDraftInputProps extends ParseNumericDraftOptions {
  readonly id?: string;
  readonly name?: string;
  readonly value: number | null | undefined;
  readonly rawDraft?: string;
  readonly placeholder?: string;
  readonly inputMode?: "decimal" | "numeric" | "text";
  readonly ariaLabel?: string;
  readonly ariaInvalid?: boolean;
  readonly ariaDescribedBy?: string;
  readonly disabled?: boolean;
  readonly readOnly?: boolean;
  readonly className?: string;
  readonly dataTestId?: string;
  readonly onCommit: (next: number) => void;
  readonly onDraftChange?: (nextRaw: string) => void;
  readonly onFinish?: (revert?: boolean) => void;
}

export function NumericDraftInput({
  id,
  name,
  value,
  rawDraft,
  min,
  max,
  integer,
  placeholder,
  inputMode,
  ariaLabel,
  ariaInvalid,
  ariaDescribedBy,
  disabled,
  readOnly,
  className = "tl-input tl-input--mono tl-input--numeric",
  dataTestId,
  onCommit,
  onDraftChange,
  onFinish,
}: NumericDraftInputProps) {
  const formattedValue = value === null || value === undefined ? "" : String(value);
  const [localDraft, setLocalDraft] = useState<string>(formattedValue);

  useEffect(() => {
    setLocalDraft(formattedValue);
  }, [formattedValue]);

  const displayed = rawDraft !== undefined ? rawDraft : localDraft;

  const commitCurrent = () => {
    if (disabled || readOnly) return;
    if (onFinish) {
      onFinish(false);
      return;
    }
    const parsed = parseNumericDraft(displayed, { min, max, integer });
    if (parsed !== null) {
      setLocalDraft(String(parsed));
      onCommit(parsed);
    } else {
      setLocalDraft(formattedValue);
    }
  };

  const revertCurrent = () => {
    if (disabled || readOnly) return;
    if (onFinish) {
      onFinish(true);
      return;
    }
    setLocalDraft(formattedValue);
  };

  return (
    <input
      id={id}
      name={name}
      type="text"
      inputMode={inputMode ?? (integer ? "numeric" : "decimal")}
      className={className}
      value={displayed}
      placeholder={placeholder}
      aria-label={ariaLabel}
      aria-invalid={ariaInvalid}
      aria-describedby={ariaDescribedBy}
      disabled={disabled}
      readOnly={readOnly}
      autoComplete="off"
      spellCheck={false}
      data-testid={dataTestId}
      onChange={(event) => {
        const next = event.target.value;
        setLocalDraft(next);
        onDraftChange?.(next);
      }}
      onBlur={commitCurrent}
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Enter") {
          event.preventDefault();
          event.stopPropagation();
          commitCurrent();
        } else if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          revertCurrent();
        }
      }}
    />
  );
}
