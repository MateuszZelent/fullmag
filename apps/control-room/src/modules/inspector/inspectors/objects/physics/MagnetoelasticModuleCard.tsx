"use client";

import { Waves } from "lucide-react";

import { Badge } from "@/shared/ui/Badge";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { ShapeNormalVectorEditor } from "@/shared/ui/material";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Switch } from "@/shared/ui/Switch";

export type MagnetoelasticLawKindOption = "cubic" | "isotropic" | "hexagonal";
export type AnisotropyReferenceOption = "stress_free" | "clamped";

export interface MagnetoelasticModuleCardValue {
  lawKind: MagnetoelasticLawKindOption;
  b1: number;
  b2: number;
  b3Pa: number;
  b4Pa: number;
  lambdaS: number;
  includeLatticeRotation: boolean;
  includeBarnettGyromagnetic: boolean;
  includeShapeRotation: boolean;
  shapeNormal: readonly [number, number, number];
  anisotropyReference: AnisotropyReferenceOption;
}

export interface MagnetoelasticModuleCardProps {
  value: MagnetoelasticModuleCardValue;
  onChange?: (patch: Partial<MagnetoelasticModuleCardValue>) => void;
  readOnly?: boolean;
}

export function MagnetoelasticModuleCard({
  value,
  onChange,
  readOnly = false,
}: MagnetoelasticModuleCardProps) {
  return (
    <div
      className="flex flex-col gap-3 rounded-[var(--fm-radius-md)] border border-[var(--fm-border)] bg-[var(--fm-surface-2)] p-3"
      data-testid="magnetoelastic-module-card"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-medium text-[var(--fm-text)]">
          <Waves aria-hidden="true" className="h-3.5 w-3.5 text-[var(--fm-accent)]" />
          <span>Bidirectional Magnetoelastic Coupling</span>
        </div>
        <Badge variant="secondary">Ω_FM · Voigt [xx,yy,zz,yz,xz,xy]</Badge>
      </div>

      <div className="grid grid-cols-2 gap-2 text-xs">
        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Coupling law</span>
          <Select
            disabled={readOnly || !onChange}
            value={value.lawKind}
            onValueChange={(next) =>
              onChange?.({ lawKind: next as MagnetoelasticLawKindOption })
            }
          >
            <SelectTrigger aria-label="Magnetoelastic coupling law">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="cubic">Cubic (B1, B2)</SelectItem>
              <SelectItem value="isotropic">Isotropic (λ_s)</SelectItem>
              <SelectItem value="hexagonal">Hexagonal (B1..B4)</SelectItem>
            </SelectContent>
          </Select>
        </label>

        <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
          <span>Anisotropy reference</span>
          <Select
            disabled={readOnly || !onChange}
            value={value.anisotropyReference}
            onValueChange={(next) =>
              onChange?.({ anisotropyReference: next as AnisotropyReferenceOption })
            }
          >
            <SelectTrigger aria-label="Anisotropy thermodynamic reference">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="stress_free">Stress-free (eigenstrain)</SelectItem>
              <SelectItem value="clamped">Clamped (fixed strain)</SelectItem>
            </SelectContent>
          </Select>
        </label>

        {value.lawKind === "isotropic" ? (
          <label className="col-span-2 flex flex-col gap-1 text-[var(--fm-text-muted)]">
            <span>Saturation magnetostriction λ_s [1]</span>
            <NumericDraftInput
              aria-label="Saturation magnetostriction lambda_s"
              commitOnChange
              disabled={readOnly || !onChange}
              value={Number.isFinite(value.lambdaS) ? value.lambdaS : null}
              onCommit={(next) => {
                if (next !== null && Number.isFinite(next)) {
                  onChange?.({ lambdaS: next });
                }
              }}
            />
          </label>
        ) : (
          <>
            <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
              <span>B1 [MJ/m³]</span>
              <NumericDraftInput
                aria-label="Magnetoelastic constant B1 MJ/m^3"
                commitOnChange
                disabled={readOnly || !onChange}
                value={Number.isFinite(value.b1) ? value.b1 / 1e6 : null}
                onCommit={(next) => {
                  if (next !== null && Number.isFinite(next)) {
                    onChange?.({ b1: next * 1e6 });
                  }
                }}
              />
            </label>
            <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
              <span>B2 [MJ/m³]</span>
              <NumericDraftInput
                aria-label="Magnetoelastic constant B2 MJ/m^3"
                commitOnChange
                disabled={readOnly || !onChange}
                value={Number.isFinite(value.b2) ? value.b2 / 1e6 : null}
                onCommit={(next) => {
                  if (next !== null && Number.isFinite(next)) {
                    onChange?.({ b2: next * 1e6 });
                  }
                }}
              />
            </label>
            {value.lawKind === "hexagonal" ? (
              <>
                <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
                  <span>B3 [MJ/m³]</span>
                  <NumericDraftInput
                    aria-label="Magnetoelastic constant B3 MJ/m^3"
                    commitOnChange
                    disabled={readOnly || !onChange}
                    value={Number.isFinite(value.b3Pa) ? value.b3Pa / 1e6 : null}
                    onCommit={(next) => {
                      if (next !== null && Number.isFinite(next)) {
                        onChange?.({ b3Pa: next * 1e6 });
                      }
                    }}
                  />
                </label>
                <label className="flex flex-col gap-1 text-[var(--fm-text-muted)]">
                  <span>B4 [MJ/m³]</span>
                  <NumericDraftInput
                    aria-label="Magnetoelastic constant B4 MJ/m^3"
                    commitOnChange
                    disabled={readOnly || !onChange}
                    value={Number.isFinite(value.b4Pa) ? value.b4Pa / 1e6 : null}
                    onCommit={(next) => {
                      if (next !== null && Number.isFinite(next)) {
                        onChange?.({ b4Pa: next * 1e6 });
                      }
                    }}
                  />
                </label>
              </>
            ) : null}
          </>
        )}
      </div>

      <p className="text-xs text-[var(--fm-text-muted)]" data-testid="magnetoelastic-law-units-note">
        {value.lawKind === "isotropic" ? "λₛ is dimensionless." : (
          <>Couplings are displayed in MJ/m³ and stored in J/m³ (Pa).{" "}
            {value.lawKind === "hexagonal"
              ? "B₁ couples to in-plane strain. B₂ and B₃ couple the axial magnetization to basal dilation and axial strain, respectively. B₄ couples to xz and yz shear."
              : "B₁ couples to normal strain and B₂ to engineering shear."}
          </>
        )}{" "}
        Stress-free uses free-crystal anisotropy with eigenstrain. Clamped uses anisotropy at fixed
        strain with explicit elastic and magnetoelastic energy.
      </p>

      <div className="flex flex-col gap-2 text-xs text-[var(--fm-text-muted)]">
        <div className="flex items-center justify-between gap-2">
          <span>Include lattice rotation (Melcher ω_rot torque)</span>
          <Switch
            aria-label="Include lattice rotation Melcher torque"
            checked={value.includeLatticeRotation}
            disabled={readOnly || !onChange}
            onCheckedChange={(checked) => onChange?.({ includeLatticeRotation: checked })}
          />
        </div>

        <div className="flex items-center justify-between gap-2">
          <div className="flex flex-col">
            <span className="text-[var(--fm-text)]">
              Barnett gyromagnetic &amp; Einstein-de Haas
            </span>
            <span className="text-xs">
              H_Barnett = −Ω_lat / γ₀ [A/m] in the rotating frame. Lab-frame evolution
              uses Gilbert damping. Reciprocal Einstein–de Haas stress σ_EdH.
            </span>
          </div>
          <Switch
            aria-label="Include Barnett gyromagnetic and Einstein-de Haas coupling"
            checked={value.includeBarnettGyromagnetic}
            disabled={readOnly || !onChange}
            onCheckedChange={(checked) =>
              onChange?.({ includeBarnettGyromagnetic: checked })
            }
          />
        </div>

        <div className="flex items-center justify-between gap-2">
          <div className="flex flex-col">
            <span className="text-[var(--fm-text)]">
              Nanson surface-tilt shape anisotropy
            </span>
            <span className="text-xs">
              δn = −(I − n₀n₀ᵀ)(∇u)ᵀn₀, projected onto the tangent plane.
            </span>
          </div>
          <Switch
            aria-label="Include Nanson surface-tilt shape anisotropy"
            checked={value.includeShapeRotation}
            disabled={readOnly || !onChange}
            onCheckedChange={(checked) => onChange?.({ includeShapeRotation: checked })}
          />
        </div>
      </div>

      {value.includeShapeRotation ? (
        <ShapeNormalVectorEditor
          active={value.includeShapeRotation}
          disabled={readOnly || !onChange}
          value={value.shapeNormal}
          onChange={(shapeNormal) => onChange?.({ shapeNormal })}
        />
      ) : null}
    </div>
  );
}
