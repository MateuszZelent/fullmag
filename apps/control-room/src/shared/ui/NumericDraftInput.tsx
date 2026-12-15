import {
  useEffect,
  useRef,
  useState,
  type ComponentPropsWithRef,
  type FocusEvent,
  type KeyboardEvent,
} from "react";

import { Input } from "./Input";

export interface NumericDraftInputProps
  extends Omit<
    ComponentPropsWithRef<"input">,
    "type" | "value" | "defaultValue" | "onChange" | "min" | "max" | "step"
  > {
  /** Committed numeric value (`null` or `undefined` represents empty / unset). */
  value: number | null | undefined;
  /** Called with the validated/clamped number (or `null` if `allowEmpty` and cleared). */
  onCommit: (next: number | null) => void;
  /** Optional minimum bound applied on commit. */
  min?: number;
  /** Optional maximum bound applied on commit. */
  max?: number;
  /** When true, truncates/rounds committed numbers to integers (`Math.round`). */
  integer?: boolean;
  /** When true, clearing the input commits `null` instead of reverting to the last value. */
  allowEmpty?: boolean;
  /** Optional custom formatter for the committed number when unfocused. */
  formatValue?: (value: number) => string;
  /** When true, commits valid in-range numbers live as the user types (still keeping raw draft while focused). */
  commitOnChange?: boolean;
}

function defaultFormatValue(value: number): string {
  if (!Number.isFinite(value)) return "";
  return String(value);
}

/**
 * Ergonomic controlled numeric input that keeps a local text draft while focused
 * so users can freely clear, backspace, type leading zeros, negative signs,
 * decimals, or scientific notation (e.g. `1.3e-11`, `2048`) without cursor
 * jumps or immediate clamp-fighting.
 */
export function NumericDraftInput({
  value,
  onCommit,
  min,
  max,
  integer = false,
  allowEmpty = false,
  formatValue = defaultFormatValue,
  commitOnChange = false,
  onBlur,
  onFocus,
  onKeyDown,
  inputMode,
  ...rest
}: NumericDraftInputProps) {
  const formattedProp =
    value !== null && value !== undefined && Number.isFinite(value)
      ? formatValue(value)
      : "";

  const [draft, setDraft] = useState<string>(formattedProp);
  const [focused, setFocused] = useState(false);
  const [invalid, setInvalid] = useState(false);
  const keyboardBlur = useRef(false);
  const lastPropRef = useRef<string>(formattedProp);

  useEffect(() => {
    if (!focused && formattedProp !== lastPropRef.current) {
      setDraft(formattedProp);
      setInvalid(false);
    }
    lastPropRef.current = formattedProp;
  }, [formattedProp, focused]);

  const parseAndClamp = (raw: string): { ok: true; next: number | null } | { ok: false } => {
    const trimmed = raw.trim();
    if (trimmed === "") {
      return allowEmpty ? { ok: true, next: null } : { ok: false };
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) {
      return { ok: false };
    }
    let next = integer ? Math.round(parsed) : parsed;
    if (min !== undefined && Number.isFinite(min) && next < min) {
      next = min;
    }
    if (max !== undefined && Number.isFinite(max) && next > max) {
      next = max;
    }
    return { ok: true, next };
  };

  const commitDraft = (raw: string): void => {
    const res = parseAndClamp(raw);
    if (!res.ok) {
      setDraft(formattedProp);
      setInvalid(false);
      return;
    }
    setInvalid(false);
    const nextStr = res.next === null ? "" : formatValue(res.next);
    setDraft(nextStr);
    if (res.next !== (value ?? null)) {
      onCommit(res.next);
    }
  };

  const handleFocus = (event: FocusEvent<HTMLInputElement>) => {
    setFocused(true);
    setDraft(formattedProp);
    onFocus?.(event);
  };

  const handleBlur = (event: FocusEvent<HTMLInputElement>) => {
    setFocused(false);
    if (!keyboardBlur.current) commitDraft(draft);
    onBlur?.(event);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter" || event.key === "Escape") {
      event.preventDefault();
      // blur() dispatches synchronously, before React applies the new draft.
      keyboardBlur.current = true;
      try {
        if (event.key === "Enter") {
          commitDraft(draft);
        } else {
          setDraft(formattedProp);
          setInvalid(false);
        }
        event.currentTarget.blur();
      } finally {
        keyboardBlur.current = false;
      }
    }
    onKeyDown?.(event);
  };

  const displayed = focused ? draft : formattedProp;

  return (
    <Input
      type="text"
      inputMode={inputMode ?? (integer ? "numeric" : "decimal")}
      spellCheck={false}
      autoComplete="off"
      aria-invalid={invalid || undefined}
      value={displayed}
      onFocus={handleFocus}
      onBlur={handleBlur}
      onKeyDown={handleKeyDown}
      onChange={(event) => {
        const nextRaw = event.target.value;
        setDraft(nextRaw);
        const trimmed = nextRaw.trim();
        if (trimmed === "" || trimmed === "-" || trimmed === "+" || trimmed === "." || trimmed === "-." || /[eE][+-]?$/.test(trimmed)) {
          setInvalid(false);
          if (commitOnChange && trimmed === "" && allowEmpty) {
            onCommit(null);
          }
          return;
        }
        const parsed = Number(trimmed);
        if (!Number.isFinite(parsed)) {
          setInvalid(true);
          return;
        }
        setInvalid(false);
        if (commitOnChange) {
          const inRange =
            (min === undefined || parsed >= min) &&
            (max === undefined || parsed <= max);
          if (inRange) {
            const committed = integer ? Math.round(parsed) : parsed;
            if (committed !== (value ?? null)) {
              onCommit(committed);
            }
          }
        }
      }}
      {...rest}
    />
  );
}
