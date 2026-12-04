"use client";

import { Layers } from "lucide-react";

import {
  isNearIncompressiblePoisson,
  NEAR_INCOMPRESSIBLE_POISSON_THRESHOLD,
} from "@/shared/domain/material/elasticMath";
import { Badge } from "@/shared/ui/Badge";

export interface IncompressibleMechanicsStatusBadgeProps {
  readonly nuEff: number | null;
  readonly displacementOrder?: number | null;
  readonly useTaylorHoodP2P1?: boolean | null;
  readonly compact?: boolean;
}

export function IncompressibleMechanicsStatusBadge({
  nuEff,
  displacementOrder,
  useTaylorHoodP2P1,
  compact = false,
}: IncompressibleMechanicsStatusBadgeProps) {
  if (nuEff === null || !Number.isFinite(nuEff)) return null;

  const autoNearIncompressible = isNearIncompressiblePoisson(nuEff);
  const taylorHoodActive = autoNearIncompressible || useTaylorHoodP2P1 === true;
  const effectiveOrder = displacementOrder ?? (taylorHoodActive ? 2 : 1);

  if (!taylorHoodActive) {
    if (compact) return null;
    return (
      <div
        className="flex flex-wrap items-center justify-between gap-2 rounded-[var(--fm-radius-sm)] border border-[var(--fm-border)] bg-[var(--fm-surface-1)] px-2.5 py-1.5 text-xs text-[var(--fm-text-muted)]"
        data-testid="incompressible-mechanics-status"
      >
        <span>Effective Voigt Poisson ratio ν_eff</span>
        <span className="font-mono text-[var(--fm-text)]">{nuEff.toFixed(4)}</span>
      </div>
    );
  }

  return (
    <div
      className="flex flex-col gap-1.5 rounded-[var(--fm-radius-sm)] border border-[var(--fm-accent)]/40 bg-[var(--fm-surface-1)] px-2.5 py-2 text-xs"
      data-testid="incompressible-mechanics-status"
    >
      <div className="flex flex-wrap items-center justify-between gap-1.5">
        <span className="inline-flex items-center gap-1 font-medium text-[var(--fm-text)]">
          <Layers aria-hidden="true" className="h-3.5 w-3.5 text-[var(--fm-accent)]" />
          <span>Near-incompressible mixed u–p active</span>
        </span>
        <Badge variant="accent">
          Taylor-Hood P2/P1 · order {effectiveOrder}
        </Badge>
      </div>
      <p className="text-[var(--fm-text-muted)]">
        Voigt effective Poisson ratio{" "}
        <code className="font-mono text-[var(--fm-text)]">
          ν_eff = {nuEff.toFixed(5)} ≥ {NEAR_INCOMPRESSIBLE_POISSON_THRESHOLD}
        </code>{" "}
        automatically enables locking-free <strong>Taylor-Hood P2/P1</strong> on 3D FEM (
        <code>displacement_order = {effectiveOrder}</code>,{" "}
        <code>use_taylor_hood_p2_p1 = true</code>) and staggered <strong>mixed u–p</strong>{" "}
        saddle-point solves on 3D FDM (native <code>pressure</code> field).
      </p>
    </div>
  );
}
