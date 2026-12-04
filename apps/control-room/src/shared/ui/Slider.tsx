"use client";

import * as SliderPrimitive from "@radix-ui/react-slider";
import type { ComponentPropsWithRef } from "react";

import { cn } from "@/shared/utils/className";

const DEFAULT_THUMB_KEYS = ["start", "end", "third", "fourth"] as const;

function Slider({
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  className,
  ref,
  thumbLabels,
  valueText,
  ...props
}: ComponentPropsWithRef<typeof SliderPrimitive.Root> & {
  /** Optional distinct accessible label per thumb for multi-thumb range sliders. */
  thumbLabels?: readonly string[];
  /** Formats a thumb value (with its unit) for aria-valuetext. */
  valueText?: (value: number) => string;
}) {
  return (
    <SliderPrimitive.Root
      ref={ref}
      className={cn("fm-slider", className)}
      {...props}
    >
      <SliderPrimitive.Track className="fm-slider__track">
        <SliderPrimitive.Range className="fm-slider__range" />
      </SliderPrimitive.Track>
      {(props.value ?? props.defaultValue ?? [0]).map((thumbValue, i) => {
        const thumbLabel = thumbLabels?.[i];
        const thumbKey = thumbLabel ?? DEFAULT_THUMB_KEYS[i] ?? `thumb-${thumbValue}`;
        return (
          <SliderPrimitive.Thumb
            aria-label={thumbLabel ?? ariaLabel}
            aria-labelledby={thumbLabel ? undefined : ariaLabelledBy}
            aria-valuetext={valueText?.(thumbValue)}
            className="fm-slider__thumb"
            key={thumbKey}
          />
        );
      })}
    </SliderPrimitive.Root>
  );
}
Slider.displayName = SliderPrimitive.Root.displayName;

export { Slider };
