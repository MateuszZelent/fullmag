"use client";

import { useEffect, useId, useState } from "react";
import { ArrowUpRight, RotateCcw } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { Separator } from "@/shared/ui/Separator";
import { Slider } from "@/shared/ui/Slider";
import { Switch } from "@/shared/ui/Switch";

import {
  DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
  DEFAULT_VIEWPORT_3D_TRIM_STATE,
  applyViewport3DTrimPreset,
  resolveViewport3DTrimAxisAlignedPlanarSlice,
  sameViewport3DDynamicCameraPeelState,
  sameViewport3DTrimState,
  type Viewport3DDynamicPeelMode,
  type Viewport3DDynamicPeelStyle,
  type Viewport3DTrimAxis,
  type Viewport3DTrimMode,
  type Viewport3DTrimPreset,
  type Viewport3DTrimScope,
  type Viewport3DTrimState,
} from "../viewport3dTrimModel";
import { useViewport3DCommandState, viewport3dStore } from "../viewport3dStore";

export interface Viewport3DTrimPopoverProps {
  hasSelectedObject: boolean;
  onInspectIn2D?: () => void;
  projection?: "perspective" | "orthographic";
}

const TRIM_PRESETS: readonly {
  readonly id: Viewport3DTrimPreset;
  readonly label: string;
}[] = [
  { id: "half-x", label: "Half X" },
  { id: "half-y", label: "Half Y" },
  { id: "half-z", label: "Half Z" },
  { id: "quarter", label: "Quarter" },
  { id: "octant", label: "Octant" },
  { id: "slab-z", label: "Slab" },
];

const TRIM_MODES: readonly {
  readonly value: Viewport3DTrimMode;
  readonly label: string;
}[] = [
  { value: "off", label: "Off" },
  { value: "plane", label: "Plane" },
  { value: "box", label: "Box" },
  { value: "corner", label: "Octant" },
];

const TRIM_SCOPES: readonly {
  readonly value: Viewport3DTrimScope;
  readonly label: string;
}[] = [
  { value: "scene", label: "Whole scene" },
  { value: "selected", label: "Selected" },
];

const AXES: readonly {
  readonly axis: Viewport3DTrimAxis;
  readonly index: 0 | 1 | 2;
  readonly label: string;
}[] = [
  { axis: "x", index: 0, label: "X" },
  { axis: "y", index: 1, label: "Y" },
  { axis: "z", index: 2, label: "Z" },
];

const PEEL_MODES: readonly {
  readonly value: Viewport3DDynamicPeelMode;
  readonly label: string;
}[] = [
  { value: "depth-plane", label: "View plane" },
  { value: "radial-sphere", label: "Radial lens" },
];

const PEEL_STYLES: readonly {
  readonly value: Viewport3DDynamicPeelStyle;
  readonly label: string;
}[] = [
  { value: "alpha", label: "Smooth fade" },
  { value: "dither", label: "Exact dither" },
];

function isPresetActive(
  trim: Viewport3DTrimState,
  preset: Viewport3DTrimPreset,
): boolean {
  if (trim.mode === "off") return false;
  const target = applyViewport3DTrimPreset(trim, preset);
  return (
    trim.mode === target.mode &&
    trim.axis === target.axis &&
    Math.abs(trim.position - target.position) < 1e-4 &&
    trim.invert === target.invert &&
    Math.abs(trim.azimuthDeg - target.azimuthDeg) < 1e-4 &&
    Math.abs(trim.elevationDeg - target.elevationDeg) < 1e-4 &&
    trim.boxMin.every((v, idx) => Math.abs(v - target.boxMin[idx]!) < 1e-4) &&
    trim.boxMax.every((v, idx) => Math.abs(v - target.boxMax[idx]!) < 1e-4) &&
    trim.cornerOrigin.every(
      (v, idx) => Math.abs(v - target.cornerOrigin[idx]!) < 1e-4,
    ) &&
    trim.cornerSign.every((v, idx) => v === target.cornerSign[idx])
  );
}

function formatTrimStatus(
  trim: Viewport3DTrimState,
  peelEnabled: boolean,
): string {
  const parts: string[] = [];
  if (trim.mode === "off") {
    parts.push("3D trim off");
  } else if (trim.mode === "plane") {
    parts.push(
      `3D plane trim on ${trim.axis.toUpperCase()} at ${Math.round(trim.position * 100)}%`,
    );
  } else if (trim.mode === "box") {
    parts.push("3D box trim active");
  } else {
    parts.push("3D octant cutaway active");
  }
  parts.push(
    peelEnabled
      ? "dynamic camera proximity peel enabled"
      : "dynamic camera proximity peel disabled",
  );
  return parts.join(", ");
}

function formatTrimModeBadge(mode: Viewport3DTrimMode): string {
  switch (mode) {
    case "plane":
      return "Plane";
    case "box":
      return "Box";
    case "corner":
      return "Octant";
    default:
      return "Off";
  }
}

export function Viewport3DTrimPopover({
  hasSelectedObject,
  onInspectIn2D,
  projection = "perspective",
}: Viewport3DTrimPopoverProps) {
  const idPrefix = useId();
  const { widgets } = useViewport3DCommandState();
  const trim = widgets.trim;
  const peel = widgets.dynamicCameraPeel;
  const trimActive = trim.mode !== "off";
  const trimModified = !sameViewport3DTrimState(
    trim,
    DEFAULT_VIEWPORT_3D_TRIM_STATE,
  );
  const peelModified = !sameViewport3DDynamicCameraPeelState(
    peel,
    DEFAULT_VIEWPORT_3D_DYNAMIC_CAMERA_PEEL_STATE,
  );
  const planarSliceMatch = resolveViewport3DTrimAxisAlignedPlanarSlice(trim);
  const liveStatusText = formatTrimStatus(trim, peel.enabled);
  const [announcedStatus, setAnnouncedStatus] = useState(liveStatusText);

  useEffect(() => {
    const timer = setTimeout(() => {
      setAnnouncedStatus(liveStatusText);
    }, 180);
    return () => clearTimeout(timer);
  }, [liveStatusText]);

  return (
    <div className="fm-viewport-3d-trim" data-testid="viewport-trim-popover">
      <div
        aria-labelledby={`${idPrefix}-trim-heading`}
        className="fm-viewport-3d-trim__section"
      >
        <div className="fm-viewport-3d-trim__header">
          <div className="fm-viewport-3d-trim__title-group">
            <h3 className="fm-viewport-3d-trim__title" id={`${idPrefix}-trim-heading`}>
              3D Trim
            </h3>
            <span
              className="fm-viewport-3d-trim__badge"
              data-active={trimActive ? "true" : "false"}
            >
              {formatTrimModeBadge(trim.mode)}
            </span>
          </div>
          <div className="fm-viewport-3d-trim__header-actions">
            <Button
              aria-label="Reset 3D trim"
              className="fm-viewport-3d-trim__reset"
              data-testid="viewport-trim-reset"
              disabled={!trimModified}
              onClick={() => viewport3dStore.resetTrim()}
              size="sm"
              type="button"
              variant="ghost"
            >
              <RotateCcw aria-hidden="true" size={12} />
              Reset
            </Button>
          </div>
        </div>

        <div
          aria-label="Trim presets"
          className="fm-viewport-3d-trim__presets"
          role="group"
        >
          <Button
            aria-pressed={!trimActive}
            className="fm-viewport-3d-trim__preset-btn"
            data-testid="viewport-trim-preset-off"
            onClick={() => viewport3dStore.setTrim({ mode: "off" })}
            size="sm"
            type="button"
            variant="ghost"
          >
            Off
          </Button>
          {TRIM_PRESETS.map(({ id, label }) => {
            const active = isPresetActive(trim, id);
            return (
              <Button
                aria-pressed={active}
                className="fm-viewport-3d-trim__preset-btn"
                data-testid={`viewport-trim-preset-${id}`}
                key={id}
                onClick={() => viewport3dStore.applyTrimPreset(id)}
                size="sm"
                type="button"
                variant="ghost"
              >
                {label}
              </Button>
            );
          })}
        </div>

        <div className="fm-viewport-3d-trim__row">
          <span className="fm-viewport-3d-trim__label">Mode</span>
          <div
            aria-label="Trim mode"
            className="fm-viewport-3d-trim__segmented"
            role="group"
          >
            {TRIM_MODES.map(({ label, value }) => (
              <Button
                aria-pressed={trim.mode === value}
                className="fm-viewport-3d-trim__segment-btn"
                data-testid={`viewport-trim-mode-${value}`}
                key={value}
                onClick={() => viewport3dStore.setTrim({ mode: value })}
                size="sm"
                type="button"
                variant="ghost"
              >
                {label}
              </Button>
            ))}
          </div>
        </div>

        <div className="fm-viewport-3d-trim__row">
          <span className="fm-viewport-3d-trim__label">Scope</span>
          <div
            aria-label="Trim scope"
            className="fm-viewport-3d-trim__segmented"
            role="group"
          >
            {TRIM_SCOPES.map(({ label, value }) => {
              const disabled = value === "selected" && !hasSelectedObject;
              return (
                <Button
                  aria-describedby={
                    disabled ? `${idPrefix}-scope-hint` : undefined
                  }
                  aria-pressed={trim.scope === value}
                  className="fm-viewport-3d-trim__segment-btn"
                  data-testid={`viewport-trim-scope-${value}`}
                  disabled={disabled}
                  key={value}
                  onClick={() => viewport3dStore.setTrim({ scope: value })}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  {label}
                </Button>
              );
            })}
          </div>
          {!hasSelectedObject ? (
            <p className="fm-viewport-3d-trim__hint" id={`${idPrefix}-scope-hint`}>
              Select an object in the scene to trim it independently.
            </p>
          ) : null}
        </div>

        {trim.mode === "plane" ? (
          <>
            <div className="fm-viewport-3d-trim__row">
              <span className="fm-viewport-3d-trim__label">Cut axis</span>
              <div className="fm-viewport-3d-trim__axis-bar">
                <div
                  aria-label="Trim plane axis"
                  className="fm-viewport-3d-trim__segmented"
                  role="group"
                >
                  {AXES.map(({ axis, label }) => (
                    <Button
                      aria-pressed={trim.axis === axis}
                      className="fm-viewport-3d-trim__segment-btn"
                      data-testid={`viewport-trim-axis-${axis}`}
                      key={axis}
                      onClick={() => viewport3dStore.setTrim({ axis })}
                      size="sm"
                      type="button"
                      variant="ghost"
                    >
                      {label}
                    </Button>
                  ))}
                </div>
                <Button
                  aria-pressed={trim.invert}
                  className="fm-viewport-3d-trim__flip-btn"
                  data-testid="viewport-trim-flip"
                  onClick={() => viewport3dStore.setTrim({ invert: !trim.invert })}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  Flip
                </Button>
              </div>
            </div>

            <div className="fm-viewport-3d-trim__row">
              <div className="fm-viewport-3d-trim__label-row">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-pos-label`}>
                  Position
                </span>
                <span className="fm-viewport-3d-trim__value">
                  {Math.round(trim.position * 100)}%
                </span>
              </div>
              <Slider
                aria-labelledby={`${idPrefix}-pos-label`}
                className="fm-viewport-3d-trim__slider"
                max={100}
                min={0}
                onValueChange={([next]) => {
                  if (next !== undefined) {
                    viewport3dStore.setTrim({ position: next / 100 });
                  }
                }}
                step={1}
                value={[Math.round(trim.position * 100)]}
                valueText={(v) => `${v}%`}
              />
            </div>

            <div className="fm-viewport-3d-trim__row">
              <div className="fm-viewport-3d-trim__label-row">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-az-label`}>
                  Tilt azimuth
                </span>
                <span className="fm-viewport-3d-trim__value">
                  {Math.round(trim.azimuthDeg)}°
                </span>
              </div>
              <Slider
                aria-labelledby={`${idPrefix}-az-label`}
                className="fm-viewport-3d-trim__slider"
                max={180}
                min={-180}
                onValueChange={([next]) => {
                  if (next !== undefined) {
                    viewport3dStore.setTrim({ azimuthDeg: next });
                  }
                }}
                step={1}
                value={[Math.round(trim.azimuthDeg)]}
                valueText={(v) => `${v} degrees`}
              />
            </div>

            <div className="fm-viewport-3d-trim__row">
              <div className="fm-viewport-3d-trim__label-row">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-el-label`}>
                  Tilt elevation
                </span>
                <span className="fm-viewport-3d-trim__value">
                  {Math.round(trim.elevationDeg)}°
                </span>
              </div>
              <Slider
                aria-labelledby={`${idPrefix}-el-label`}
                className="fm-viewport-3d-trim__slider"
                max={90}
                min={-90}
                onValueChange={([next]) => {
                  if (next !== undefined) {
                    viewport3dStore.setTrim({ elevationDeg: next });
                  }
                }}
                step={1}
                value={[Math.round(trim.elevationDeg)]}
                valueText={(v) => `${v} degrees`}
              />
            </div>
          </>
        ) : null}

        {trim.mode === "box" ? (
          <>
            {AXES.map(({ axis, index, label }) => {
              const minPct = Math.round(trim.boxMin[index] * 100);
              const maxPct = Math.round(trim.boxMax[index] * 100);
              const labelId = `${idPrefix}-box-${axis}-label`;
              return (
                <div className="fm-viewport-3d-trim__row" key={axis}>
                  <div className="fm-viewport-3d-trim__label-row">
                    <span className="fm-viewport-3d-trim__label" id={labelId}>
                      {label} range
                    </span>
                    <span className="fm-viewport-3d-trim__value">
                      {minPct}%–{maxPct}%
                    </span>
                  </div>
                  <Slider
                    aria-labelledby={labelId}
                    className="fm-viewport-3d-trim__slider"
                    max={100}
                    min={0}
                    minStepsBetweenThumbs={2}
                    onValueChange={([lo, hi]) => {
                      if (lo === undefined || hi === undefined) return;
                      const nextMin: [number, number, number] = [
                        trim.boxMin[0],
                        trim.boxMin[1],
                        trim.boxMin[2],
                      ];
                      const nextMax: [number, number, number] = [
                        trim.boxMax[0],
                        trim.boxMax[1],
                        trim.boxMax[2],
                      ];
                      nextMin[index] = lo / 100;
                      nextMax[index] = hi / 100;
                      viewport3dStore.setTrim({ boxMin: nextMin, boxMax: nextMax });
                    }}
                    step={1}
                    thumbLabels={[`${label} minimum`, `${label} maximum`]}
                    value={[minPct, maxPct]}
                    valueText={(v) => `${v}%`}
                  />
                </div>
              );
            })}
            <div className="fm-viewport-3d-trim__toggle">
              <div className="fm-viewport-3d-trim__toggle-copy">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-box-invert-label`}>
                  Invert region
                </span>
                <span className="fm-viewport-3d-trim__hint">
                  Carve out the box instead of keeping its interior.
                </span>
              </div>
              <Switch
                aria-labelledby={`${idPrefix}-box-invert-label`}
                checked={trim.invert}
                onCheckedChange={(checked) =>
                  viewport3dStore.setTrim({ invert: checked })
                }
              />
            </div>
          </>
        ) : null}

        {trim.mode === "corner" ? (
          <>
            {AXES.map(({ axis, index, label }) => {
              const pct = Math.round(trim.cornerOrigin[index] * 100);
              const sign = trim.cornerSign[index];
              const labelId = `${idPrefix}-corner-${axis}-label`;
              return (
                <div className="fm-viewport-3d-trim__row" key={axis}>
                  <div className="fm-viewport-3d-trim__label-row">
                    <span className="fm-viewport-3d-trim__label" id={labelId}>
                      {label} apex
                    </span>
                    <span className="fm-viewport-3d-trim__value">{pct}%</span>
                  </div>
                  <div className="fm-viewport-3d-trim__corner-row">
                    <Button
                      aria-label={`Flip ${label} cutaway direction`}
                      className="fm-viewport-3d-trim__sign-btn"
                      data-testid={`viewport-trim-corner-sign-${axis}`}
                      onClick={() => {
                        const nextSign: [1 | -1, 1 | -1, 1 | -1] = [
                          trim.cornerSign[0],
                          trim.cornerSign[1],
                          trim.cornerSign[2],
                        ];
                        nextSign[index] = sign === 1 ? -1 : 1;
                        viewport3dStore.setTrim({ cornerSign: nextSign });
                      }}
                      size="sm"
                      type="button"
                      variant="ghost"
                    >
                      {sign === 1 ? `+${label}` : `−${label}`}
                    </Button>
                    <Slider
                      aria-labelledby={labelId}
                      className="fm-viewport-3d-trim__slider"
                      max={100}
                      min={0}
                      onValueChange={([next]) => {
                        if (next === undefined) return;
                        const nextOrigin: [number, number, number] = [
                          trim.cornerOrigin[0],
                          trim.cornerOrigin[1],
                          trim.cornerOrigin[2],
                        ];
                        nextOrigin[index] = next / 100;
                        viewport3dStore.setTrim({ cornerOrigin: nextOrigin });
                      }}
                      step={1}
                      value={[pct]}
                      valueText={(v) => `${v}%`}
                    />
                  </div>
                </div>
              );
            })}
            <div className="fm-viewport-3d-trim__toggle">
              <div className="fm-viewport-3d-trim__toggle-copy">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-corner-invert-label`}>
                  Keep removed wedge
                </span>
                <span className="fm-viewport-3d-trim__hint">
                  Show only the isolated octant piece.
                </span>
              </div>
              <Switch
                aria-labelledby={`${idPrefix}-corner-invert-label`}
                checked={trim.invert}
                onCheckedChange={(checked) =>
                  viewport3dStore.setTrim({ invert: checked })
                }
              />
            </div>
          </>
        ) : null}

        {trimActive ? (
          <>
            <div className="fm-viewport-3d-trim__toggle">
              <div className="fm-viewport-3d-trim__toggle-copy">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-cap-label`}>
                  Interior cap
                </span>
                <span className="fm-viewport-3d-trim__hint" id={`${idPrefix}-cap-hint`}>
                  Fill cut faces with magnetic texture or field values.
                </span>
              </div>
              <Switch
                aria-describedby={`${idPrefix}-cap-hint`}
                aria-labelledby={`${idPrefix}-cap-label`}
                checked={trim.showCap}
                data-testid="viewport-trim-cap-toggle"
                onCheckedChange={(checked) =>
                  viewport3dStore.setTrim({ showCap: checked })
                }
              />
            </div>

            <div className="fm-viewport-3d-trim__toggle">
              <div className="fm-viewport-3d-trim__toggle-copy">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-guide-label`}>
                  Cut guide
                </span>
                <span className="fm-viewport-3d-trim__hint" id={`${idPrefix}-guide-hint`}>
                  Show translucent cut plane and drag handle in 3D.
                </span>
              </div>
              <Switch
                aria-describedby={`${idPrefix}-guide-hint`}
                aria-labelledby={`${idPrefix}-guide-label`}
                checked={trim.showGuide}
                data-testid="viewport-trim-guide-toggle"
                onCheckedChange={(checked) =>
                  viewport3dStore.setTrim({ showGuide: checked })
                }
              />
            </div>

            {onInspectIn2D && planarSliceMatch ? (
              <Button
                className="fm-viewport-3d-trim__inspect-2d"
                data-testid="viewport-trim-open-2d"
                onClick={onInspectIn2D}
                size="sm"
                type="button"
                variant="secondary"
              >
                <ArrowUpRight aria-hidden="true" size={14} />
                Inspect {planarSliceMatch.plane.toUpperCase()} slice in 2D View
              </Button>
            ) : null}
          </>
        ) : null}
      </div>

      <Separator />

      <div
        aria-labelledby={`${idPrefix}-peel-heading`}
        className="fm-viewport-3d-trim__section"
      >
        <div className="fm-viewport-3d-trim__header">
          <div className="fm-viewport-3d-trim__title-group">
            <h3 className="fm-viewport-3d-trim__title" id={`${idPrefix}-peel-heading`}>
              Camera Peel
            </h3>
            <span
              className="fm-viewport-3d-trim__badge"
              data-active={peel.enabled ? "true" : "false"}
            >
              {peel.enabled ? "On" : "Off"}
            </span>
          </div>
          <div className="fm-viewport-3d-trim__header-actions">
            {peelModified ? (
              <Button
                aria-label="Reset dynamic camera peel"
                className="fm-viewport-3d-trim__reset"
                data-testid="viewport-peel-reset"
                onClick={() => viewport3dStore.resetDynamicCameraPeel()}
                size="sm"
                type="button"
                variant="ghost"
              >
                <RotateCcw aria-hidden="true" size={12} />
                Reset
              </Button>
            ) : null}
            <Switch
              aria-label="Enable dynamic camera peel"
              checked={peel.enabled}
              data-testid="viewport-peel-toggle"
              onCheckedChange={(checked) =>
                viewport3dStore.setDynamicCameraPeel({ enabled: checked })
              }
            />
          </div>
        </div>

        <p className="fm-viewport-3d-trim__hint">
          {projection === "orthographic"
            ? "Zoom in to smoothly peel away nearest layers with a transparency gradient in orthographic view."
            : "Approach an object to smoothly peel away its nearest layers with a transparency gradient."}
        </p>

        {peel.enabled ? (
          <>
            <div className="fm-viewport-3d-trim__row">
              <span className="fm-viewport-3d-trim__label">Scope</span>
              <div
                aria-label="Camera peel scope"
                className="fm-viewport-3d-trim__segmented"
                role="group"
              >
                {TRIM_SCOPES.map(({ label, value }) => {
                  const disabled = value === "selected" && !hasSelectedObject;
                  return (
                    <Button
                      aria-pressed={peel.scope === value}
                      className="fm-viewport-3d-trim__segment-btn"
                      data-testid={`viewport-peel-scope-${value}`}
                      disabled={disabled}
                      key={value}
                      onClick={() =>
                        viewport3dStore.setDynamicCameraPeel({ scope: value })
                      }
                      size="sm"
                      type="button"
                      variant="ghost"
                    >
                      {label}
                    </Button>
                  );
                })}
              </div>
            </div>

            <div className="fm-viewport-3d-trim__row">
              <span className="fm-viewport-3d-trim__label">Peel shape</span>
              <div
                aria-label="Camera peel shape"
                className="fm-viewport-3d-trim__segmented"
                role="group"
              >
                {PEEL_MODES.map(({ label, value }) => (
                  <Button
                    aria-pressed={peel.mode === value}
                    className="fm-viewport-3d-trim__segment-btn"
                    data-testid={`viewport-peel-mode-${value}`}
                    key={value}
                    onClick={() =>
                      viewport3dStore.setDynamicCameraPeel({ mode: value })
                    }
                    size="sm"
                    type="button"
                    variant="ghost"
                  >
                    {label}
                  </Button>
                ))}
              </div>
            </div>

            <div className="fm-viewport-3d-trim__row">
              <span className="fm-viewport-3d-trim__label">Fade style</span>
              <div
                aria-label="Camera peel fade style"
                className="fm-viewport-3d-trim__segmented"
                role="group"
              >
                {PEEL_STYLES.map(({ label, value }) => (
                  <Button
                    aria-pressed={peel.style === value}
                    className="fm-viewport-3d-trim__segment-btn"
                    data-testid={`viewport-peel-style-${value}`}
                    key={value}
                    onClick={() =>
                      viewport3dStore.setDynamicCameraPeel({ style: value })
                    }
                    size="sm"
                    type="button"
                    variant="ghost"
                  >
                    {label}
                  </Button>
                ))}
              </div>
            </div>

            <div className="fm-viewport-3d-trim__row">
              <div className="fm-viewport-3d-trim__label-row">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-peel-depth-label`}>
                  Peel depth
                </span>
                <span className="fm-viewport-3d-trim__value">
                  {Math.round(peel.depthFraction * 100)}%
                </span>
              </div>
              <Slider
                aria-labelledby={`${idPrefix}-peel-depth-label`}
                className="fm-viewport-3d-trim__slider"
                max={150}
                min={0}
                onValueChange={([next]) => {
                  if (next !== undefined) {
                    viewport3dStore.setDynamicCameraPeel({
                      depthFraction: next / 100,
                    });
                  }
                }}
                step={1}
                value={[Math.round(peel.depthFraction * 100)]}
                valueText={(v) => `${v}%`}
              />
            </div>

            <div className="fm-viewport-3d-trim__row">
              <div className="fm-viewport-3d-trim__label-row">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-peel-soft-label`}>
                  Fade softness
                </span>
                <span className="fm-viewport-3d-trim__value">
                  {Math.round(peel.softnessFraction * 100)}%
                </span>
              </div>
              <Slider
                aria-labelledby={`${idPrefix}-peel-soft-label`}
                className="fm-viewport-3d-trim__slider"
                max={100}
                min={5}
                onValueChange={([next]) => {
                  if (next !== undefined) {
                    viewport3dStore.setDynamicCameraPeel({
                      softnessFraction: next / 100,
                    });
                  }
                }}
                step={1}
                value={[Math.round(peel.softnessFraction * 100)]}
                valueText={(v) => `${v}%`}
              />
            </div>

            <div className="fm-viewport-3d-trim__toggle">
              <div className="fm-viewport-3d-trim__toggle-copy">
                <span className="fm-viewport-3d-trim__label" id={`${idPrefix}-peel-rim-label`}>
                  Fade edge highlight
                </span>
                <span className="fm-viewport-3d-trim__hint" id={`${idPrefix}-peel-rim-hint`}>
                  Subtle luminous cue along the peeling front only.
                </span>
              </div>
              <Switch
                aria-describedby={`${idPrefix}-peel-rim-hint`}
                aria-labelledby={`${idPrefix}-peel-rim-label`}
                checked={peel.highlightRim}
                data-testid="viewport-peel-rim-toggle"
                onCheckedChange={(checked) =>
                  viewport3dStore.setDynamicCameraPeel({ highlightRim: checked })
                }
              />
            </div>
          </>
        ) : null}
      </div>

      <div
        className="fm-viewport-3d-trim__sr-only"
        role="status"
      >
        {announcedStatus}
      </div>
    </div>
  );
}
