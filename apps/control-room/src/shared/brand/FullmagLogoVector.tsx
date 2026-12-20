import type { SVGProps } from "react";

import type { BrandLogoTheme } from "./fullmagLogoGeometry";

export type BrandLogoVariant = "mark" | "icon" | "compact";

export interface FullmagLogoVectorProps extends SVGProps<SVGSVGElement> {
  readonly theme?: BrandLogoTheme;
  readonly variant?: BrandLogoVariant;
}

const BRAND_ASSET_HREF: Record<BrandLogoVariant, Record<BrandLogoTheme, string>> = {
  mark: {
    dark: "/brand/fullmag-logo-vector.svg",
    light: "/brand/fullmag-logo-mark-light.svg",
  },
  icon: {
    dark: "/brand/fullmag-logo-dark.svg",
    light: "/brand/fullmag-logo-light.svg",
  },
  compact: {
    dark: "/brand/fullmag-mark-compact-dark.svg",
    light: "/brand/fullmag-mark-compact-light.svg",
  },
};

export function FullmagLogoVector({
  theme = "dark",
  variant = "mark",
  ...props
}: FullmagLogoVectorProps) {
  const isCompact = variant === "compact";
  const viewBox = isCompact ? "0 0 64 40" : "0 0 640 640";
  const width = isCompact ? 64 : 640;
  const height = isCompact ? 40 : 640;
  const href = BRAND_ASSET_HREF[variant][theme];

  return (
    <svg viewBox={viewBox} xmlns="http://www.w3.org/2000/svg" {...props}>
      <image
        href={href}
        width={width}
        height={height}
        preserveAspectRatio="xMidYMid meet"
      />
    </svg>
  );
}
