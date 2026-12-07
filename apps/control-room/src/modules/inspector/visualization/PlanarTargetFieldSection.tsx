"use client";

import { useState } from "react";
import {
  ArrowRightLeft,
  CircleDashed,
  Grip,
  Layers3,
  MoveUpRight,
  Palette,
  ScanLine,
  Square,
  Triangle,
  Waves,
} from "lucide-react";

import {
  PLANAR_CONTOUR_LEVELS_DEFAULT,
  PLANAR_CONTOUR_LEVELS_MAX,
  PLANAR_CONTOUR_LEVELS_MIN,
} from "@/kernel/visualization/planarSectionModel";
import { DIRECTION_COLORMAP, isDirectionColormap } from "@/shared/visualization/directionColor";
import { Button } from "@/shared/ui/Button";
import { NumericDraftInput } from "@/shared/ui/NumericDraftInput";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

import { FieldRow } from "../primitives/FieldRow";
import { FormField } from "../primitives/FormField";
import { InspectorGroup } from "../primitives/InspectorGroup";
import { ColorField } from "../panels/ObjectVisualizationTargetSection";
import { SCALAR_COLOR_PALETTE_ITEMS } from "../panels/ObjectVisualizationPanelModel";
import {
  PLANAR_RANGE_MODE_ITEMS,
  PLANAR_VECTOR_COLOR_MODE_ITEMS,
  PLANAR_VECTOR_LENGTH_MODE_ITEMS,
  planarRangeForMode,
} from "./presentationSemantics";
import { VisualizationDisplayPassesControl } from "./VisualizationInspectorControls";
import {
  effectivePass,
  isScalarQuantityOption,
  layerPassFlag,
  layerPassPatch,
  layerVisible,
  patchFieldLayer,
  PLANAR_FIELD_LAYERS_MAX,
  removeFieldLayer,
  type PlanarFieldLayer,
  type PlanarFieldQuantityOption,
  type PlanarLayerPass,
  type PlanarLayerState,
} from "./planarFieldLayers";
import { PLANAR_FIELD_LAYERS_FULL_REASON, type PlanarFieldLayerCandidate } from "./PlanarFieldLayerList";
import { planarFieldShownText, quantityName } from "./PlanarTargetFieldSection.model";
import { planarColormapGradientCss, renderQuantitySymbol } from "./planarFormatting";
import { PlanarSliderRow } from "./PlanarSliderRow";

type PlanarRange = PlanarFieldLayer["range"];
type PlanarVectorStyle = PlanarFieldLayer["vector_style"];

export interface PlanarLayerWriteOptions {
  /** Send at once: the change alters sample identity (quantity, component). */
  flush?: boolean;
}

/** Disabled reason per pass; omitted passes are available. */
export type PlanarLayerPassReasons = Partial<Record<PlanarLayerPass, string>>;

type PassItem = { pass: PlanarLayerPass; label: string; icon: typeof Square };

/** The two everyday passes, shown directly under the quantity. */
const MAIN_PASS_ITEMS: readonly PassItem[] = [
  { pass: "raster", label: "Color", icon: Square },
  { pass: "vectors", label: "Vectors", icon: MoveUpRight },
];

/** Less common passes, kept in the "More drawing" group. */
const MORE_PASS_ITEMS: readonly PassItem[] = [
  { pass: "points", label: "Points", icon: Grip },
  { pass: "mesh", label: "Mesh", icon: Triangle },
  { pass: "contours", label: "Contours", icon: CircleDashed },
  { pass: "streamlines", label: "Streamlines", icon: Waves },
];

const QUICK_VECTOR_COMPONENT_OPTIONS = [
  { label: "Dir", value: "direction" },
  { label: "x", value: "x" },
  { label: "y", value: "y" },
  { label: "z", value: "z" },
  { label: "|v|", value: "magnitude" },
] as const;

const NOT_VECTOR_REASON = "The selected quantity has no vector components.";
const SCALAR_COMPONENT_REASON = "Scalar field — single component.";
const NO_QUANTITY_VALUE = "";

function defaultComponent(option: PlanarFieldQuantityOption | undefined): string {
  return option?.components.find((component) => component.value === "frobenius")?.value
    ?? option?.components.find((component) => component.value === "magnitude")?.value
    ?? option?.components[0]?.value
    ?? "magnitude";
}

function quantityComponentSupportsVectors(
  quantity: PlanarFieldQuantityOption | undefined,
  component: string,
): boolean {
  const outputKind = quantity?.components.find((option) => option.value === component)?.outputKind;
  return outputKind === undefined ? quantity?.vector ?? false : outputKind === "vector";
}

function defaultScalarColormap(current: string): string {
  return isDirectionColormap(current)
    ? SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis"
    : current;
}

/**
 * "Field in <target>" (spec 23 §5): what the selected target shows and the
 * one place where its quantity is chosen. Without an own layer, choosing a
 * quantity is the explicit edit that creates it.
 */
export function PlanarTargetFieldSection({
  allowRemove = true,
  contourLevels = PLANAR_CONTOUR_LEVELS_DEFAULT,
  emptyTarget,
  inherited = null,
  layer,
  layers,
  passReasons,
  quantities,
  targetLabel,
  targetReason,
  vectorBudget,
  viewMasks,
  onAdd,
  onContourLevelsChange,
  onVectorBudgetChange,
  onWrite,
}: {
  /** Allow removing this layer from the live 2D view (disabled in constrained Analyze views). */
  allowRemove?: boolean;
  /** Multi-level iso-contour count (3..15) shared with the 2D HUD. */
  contourLevels?: number;
  /** Selected target that has no layer yet; choosing a quantity creates it. */
  emptyTarget?: PlanarFieldLayerCandidate | null;
  /** Layer that draws the target while it has no own layer (the `all` layer). */
  inherited?: PlanarFieldLayer | null;
  layer: PlanarFieldLayer | null;
  layers: readonly PlanarFieldLayer[];
  passReasons?: PlanarLayerPassReasons;
  quantities: readonly PlanarFieldQuantityOption[];
  targetLabel: string;
  targetReason?: string;
  /** View-wide vector sampling budget (`planar.resolution.vector_budget`). */
  vectorBudget?: number;
  viewMasks: PlanarLayerState;
  onAdd: (candidate: PlanarFieldLayerCandidate, quantityId?: string) => void;
  onContourLevelsChange?: (levels: number) => void;
  onVectorBudgetChange?: (budget: number) => void;
  onWrite: (layers: PlanarFieldLayer[], touchedLayerId: string, options?: PlanarLayerWriteOptions) => void;
}) {
  const [validationErrors, setValidationErrors] = useState<Record<string, string | null>>({});
  const [refusal, setRefusal] = useState<string | null>(null);

  if (!layer) {
    if (!emptyTarget) {
      return (
        <InspectorGroup icon={<ScanLine aria-hidden="true" size={16} strokeWidth={1.75} />} title="Field">
          <p className="fm-planar-layer-editor__empty">
            Select an object, region, mesh part, layer, or Airbox in the model tree, or pick a row in Field layers.
          </p>
        </InspectorGroup>
      );
    }
    const createOptions = emptyTarget.target !== "all" && emptyTarget.target.kind === "airbox"
      ? quantities.filter((quantity) => quantity.id !== "m")
      : quantities;
    const create = (quantityId: string) => {
      if (!quantityId || targetReason !== undefined) return;
      if (layers.length >= PLANAR_FIELD_LAYERS_MAX) {
        setRefusal(PLANAR_FIELD_LAYERS_FULL_REASON);
        return;
      }
      setRefusal(null);
      onAdd(emptyTarget, quantityId);
    };
    return (
      <InspectorGroup
        badge={inherited ? "Inherited" : "Not drawn"}
        icon={<ScanLine aria-hidden="true" size={16} strokeWidth={1.75} />}
        title={`Field in ${emptyTarget.label}`}
      >
        {targetReason ? <FieldRow label="Availability" value={targetReason} /> : null}
        <FieldRow label="Shown" value={planarFieldShownText(null, inherited, quantities)} />
        <FormField
          disabled={targetReason !== undefined || createOptions.length === 0}
          hint={inherited
            ? `Choose a quantity to give ${emptyTarget.label} its own setting.`
            : `Choose a quantity to draw it in ${emptyTarget.label}.`}
          label="Quantity"
          type="select"
          value={NO_QUANTITY_VALUE}
          onChange={(event) => create(event.currentTarget.value)}
        >
          <option disabled value={NO_QUANTITY_VALUE}>
            {inherited ? `As All objects (${quantityName(quantities, inherited.quantity_id)})` : "Choose a quantity…"}
          </option>
          {createOptions.map((quantity) => (
            <option key={quantity.id} value={quantity.id}>{quantity.label} ({quantity.unit || "1"})</option>
          ))}
        </FormField>
        {refusal ? <p className="fm-planar-layer-list__refusal" role="status">{refusal}</p> : null}
      </InspectorGroup>
    );
  }

  const layerId = layer.id;
  const validationError = validationErrors[layerId] ?? null;
  const setValidationError = (message: string | null) =>
    setValidationErrors((current) => ({ ...current, [layerId]: message }));
  // The Airbox carries no magnetization.
  const quantityOptions = layer.view_scope.kind === "airbox"
    ? quantities.filter((quantity) => quantity.id !== "m")
    : quantities;
  const write = (patch: Partial<PlanarFieldLayer>, options?: PlanarLayerWriteOptions) =>
    onWrite(patchFieldLayer(layers, layerId, patch), layerId, options);

  const selectedQuantity = quantityOptions.find((quantity) => quantity.id === layer.quantity_id);
  const scalarQuantity = isScalarQuantityOption(selectedQuantity);
  const componentOptions = selectedQuantity?.components
    ?? [{ value: String(layer.component), label: String(layer.component) }];
  const vectorQuantity = selectedQuantity
    ? quantityComponentSupportsVectors(selectedQuantity, String(layer.component))
    : layer.quantity_id === "m";
  const supportsQuickVectorSelector = Boolean(
    selectedQuantity?.vector &&
    componentOptions.some((option) => option.value === "x") &&
    componentOptions.some((option) => option.value === "y") &&
    componentOptions.some((option) => option.value === "z"),
  );
  const quickComponentValue = isDirectionColormap(layer.colormap)
    ? "direction"
    : ["x", "y", "z", "magnitude"].includes(String(layer.component))
      ? String(layer.component)
      : "";
  const paletteItems = vectorQuantity
    ? [{ label: "HSL Direction", value: DIRECTION_COLORMAP }, ...SCALAR_COLOR_PALETTE_ITEMS]
    : SCALAR_COLOR_PALETTE_ITEMS;
  const activeColormap = !vectorQuantity && isDirectionColormap(layer.colormap)
    ? SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis"
    : layer.colormap;
  const range = layer.range ?? { mode: "auto" as const, min: null, max: null };
  const vectorStyle = layer.vector_style;
  const disabled = targetReason !== undefined;
  const vectorHint = !vectorQuantity ? NOT_VECTOR_REASON : targetReason;
  const visible = layerVisible(layer);
  const quantitySymbol = renderQuantitySymbol(layer.quantity_id);
  // An object, part, region, or layer falls back to the `all` layer; others leave the view.
  const fallsBackToAll = (
    layer.view_scope.kind === "object" ||
    layer.view_scope.kind === "mesh_part" ||
    layer.view_scope.kind === "region" ||
    layer.view_scope.kind === "layer"
  ) && layers.some((entry) => entry.id === "all");

  const changeQuantity = (nextQuantityId: string) => {
    const nextQuantity = quantityOptions.find((quantity) => quantity.id === nextQuantityId);
    if (!nextQuantity || disabled) return;
    const nextComponent = defaultComponent(nextQuantity);
    const nextVectors = quantityComponentSupportsVectors(nextQuantity, nextComponent);
    write({
      quantity_id: nextQuantityId,
      component: nextComponent as PlanarFieldLayer["component"],
      colormap: !nextQuantity.vector && isDirectionColormap(layer.colormap)
        ? SCALAR_COLOR_PALETTE_ITEMS[0]?.value ?? "viridis"
        : layer.colormap,
      ...(!nextVectors ? { vectors_visible: false, streamlines_visible: false } : {}),
    }, { flush: true });
  };

  const changeComponent = (component: string) => {
    const vectors = quantityComponentSupportsVectors(selectedQuantity, component);
    write({
      component: component as PlanarFieldLayer["component"],
      ...(isDirectionColormap(layer.colormap) && component !== "orientation"
        ? { colormap: defaultScalarColormap(layer.colormap) }
        : {}),
      ...(!vectors ? { vectors_visible: false, streamlines_visible: false } : {}),
    }, { flush: true });
  };

  const changeQuickComponent = (value: string) => {
    if (disabled || scalarQuantity) return;
    if (value === "direction") {
      write({
        component: "magnitude",
        colormap: DIRECTION_COLORMAP,
      }, { flush: true });
      return;
    }
    write({
      component: value as PlanarFieldLayer["component"],
      colormap: defaultScalarColormap(layer.colormap),
    }, { flush: true });
  };

  const updateManualRangeNumber = (field: "min" | "max", value: number | null) => {
    if (value === null || !Number.isFinite(value)) {
      setValidationError("Range limits must be finite SI values.");
      return;
    }
    const next = {
      mode: "manual" as const,
      min: range.mode === "manual" ? range.min : -1,
      max: range.mode === "manual" ? range.max : 1,
      [field]: value,
    };
    if (typeof next.min !== "number" || typeof next.max !== "number" || next.min >= next.max) {
      setValidationError("Manual range requires minimum < maximum.");
      return;
    }
    setValidationError(null);
    write({ range: next });
  };

  const patchVectorStyle = (next: Partial<PlanarVectorStyle>) =>
    write({ vector_style: { ...vectorStyle, ...next } });

  const passItems = (items: readonly PassItem[]) => items.map(({ pass, label, icon: Icon }) => {
    const state = effectivePass(layer, viewMasks, pass);
    const vectorPass = pass === "vectors" || pass === "streamlines";
    const reason = vectorPass && !vectorQuantity ? NOT_VECTOR_REASON : passReasons?.[pass];
    return {
      ariaLabel: `Toggle ${label}`,
      // An unavailable pass can still be switched off, never on.
      disabled: disabled || !visible || (reason !== undefined && !layerPassFlag(layer, pass)),
      icon: <Icon aria-hidden="true" size={13} strokeWidth={1.75} />,
      id: pass,
      label,
      note: state === "masked" ? (pass === "raster" ? "hidden in this view" : "hidden in toolbar") : undefined,
      pressed: state !== "off",
      onToggle: () => write(layerPassPatch(pass, !layerPassFlag(layer, pass))),
    };
  });
  const morePassReasons = Object.entries(passReasons ?? {})
    .filter(([pass]) => MORE_PASS_ITEMS.some((item) => item.pass === pass));
  const morePassesOn = MORE_PASS_ITEMS.flatMap(({ pass, label }) =>
    effectivePass(layer, viewMasks, pass) !== "off" ? [label] : [],
  );
  const contoursEnabled = effectivePass(layer, viewMasks, "contours") !== "off" || layerPassFlag(layer, "contours");

  return (
    <InspectorGroup
      badge={scalarQuantity ? "Scalar" : "Own setting"}
      icon={<ScanLine aria-hidden="true" size={16} strokeWidth={1.75} />}
      title={`Field in ${targetLabel}`}
    >
      {targetReason ? <FieldRow label="Availability" value={targetReason} /> : null}
      <div className="fm-planar-target-summary" data-slot="planar-target-summary">
        {quantitySymbol ? <span className="fm-planar-target-summary__symbol">{quantitySymbol}</span> : null}
        <div className="fm-planar-target-summary__body">
          <FieldRow label="Shown" value={planarFieldShownText(layer, null, quantities)} />
        </div>
      </div>
      {!visible ? (
        <div className="fm-inspector-toolbar">
          <Button size="sm" type="button" variant="secondary" onClick={() => write({ visible: true })}>
            Show {targetLabel} in the 2D view
          </Button>
        </div>
      ) : null}
      <FormField
        disabled={disabled || quantityOptions.length === 0}
        hint={targetReason}
        label="Quantity"
        type="select"
        value={layer.quantity_id}
        onChange={(event) => changeQuantity(event.currentTarget.value)}
      >
        {!quantityOptions.some((quantity) => quantity.id === layer.quantity_id) ? (
          <option disabled value={layer.quantity_id}>{layer.quantity_id} (unavailable)</option>
        ) : null}
        {quantityOptions.map((quantity) => (
          <option key={quantity.id} value={quantity.id}>{quantity.label} ({quantity.unit || "1"})</option>
        ))}
      </FormField>
      {supportsQuickVectorSelector || scalarQuantity ? (
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Vector component</span>
          <SegmentedControl<string>
            aria-label="Vector component"
            disabled={disabled || scalarQuantity}
            options={QUICK_VECTOR_COMPONENT_OPTIONS.map((option) => ({
              label: option.label,
              value: option.value,
              disabled: disabled || scalarQuantity,
            }))}
            value={scalarQuantity ? "magnitude" : quickComponentValue}
            onValueChange={changeQuickComponent}
          />
          {scalarQuantity ? (
            <span className="fm-inspector-form-field__hint">{SCALAR_COMPONENT_REASON}</span>
          ) : null}
        </div>
      ) : null}
      <FormField
        disabled={disabled || scalarQuantity || componentOptions.length <= 1}
        hint={scalarQuantity ? SCALAR_COMPONENT_REASON : targetReason}
        label="Component"
        type="select"
        value={String(layer.component)}
        onChange={(event) => changeComponent(event.currentTarget.value)}
      >
        {componentOptions.map((component) => (
          <option key={component.value} value={component.value}>{component.label}</option>
        ))}
      </FormField>
      <div className="fm-inspector-form-field">
        <span className="fm-inspector-form-field__label">Show</span>
        <VisualizationDisplayPassesControl items={passItems(MAIN_PASS_ITEMS)} />
      </div>
      <InspectorGroup
        collapsible
        defaultOpen
        icon={<Palette aria-hidden="true" size={16} strokeWidth={1.75} />}
        summary={paletteItems.find((item) => item.value === activeColormap)?.label ?? activeColormap}
        title="Coloring"
        variant="nav"
      >
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Color map</span>
          <div
            aria-label="Color map palette"
            className="fm-planar-cmap-grid"
            data-slot="planar-colormap-grid"
            role="group"
          >
            {paletteItems.map((item) => {
              const selected = activeColormap === item.value;
              return (
                <button
                  key={item.value}
                  aria-pressed={selected}
                  className="fm-planar-cmap-card"
                  disabled={disabled}
                  type="button"
                  onClick={() => write({ colormap: item.value })}
                >
                  <span
                    aria-hidden="true"
                    className="fm-planar-cmap-card__strip"
                    style={{ background: planarColormapGradientCss(item.value) }}
                  />
                  <span className="fm-planar-cmap-card__label">{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Range mode</span>
          <SegmentedControl
            aria-label="Range mode"
            columns={3}
            disabled={disabled}
            options={PLANAR_RANGE_MODE_ITEMS.map((item) => ({
              label: item.label,
              value: item.value,
              disabled,
            }))}
            value={range.mode}
            onValueChange={(value) => {
              setValidationError(null);
              write({ range: planarRangeForMode(value as PlanarRange["mode"], range) });
            }}
          />
          {validationError ? (
            <span className="fm-inspector-form-field__hint fm-inspector-form-field__hint--error">
              {validationError}
            </span>
          ) : null}
        </div>
        {range.mode === "manual" ? (
          <div className="fm-planar-crop-grid">
            <label className="fm-inspector-form-field">
              <span className="fm-inspector-form-field__label">Range minimum</span>
              <NumericDraftInput
                aria-label="Range minimum"
                commitOnChange
                disabled={disabled}
                value={typeof range.min === "number" ? range.min : null}
                onCommit={(next) => updateManualRangeNumber("min", next)}
              />
            </label>
            <label className="fm-inspector-form-field">
              <span className="fm-inspector-form-field__label">Range maximum</span>
              <NumericDraftInput
                aria-label="Range maximum"
                commitOnChange
                disabled={disabled}
                value={typeof range.max === "number" ? range.max : null}
                onCommit={(next) => updateManualRangeNumber("max", next)}
              />
            </label>
          </div>
        ) : null}
        <PlanarSliderRow
          disabled={disabled}
          formatValue={(value) => `${Math.round(value * 100)}%`}
          label="Raster opacity"
          max={1}
          min={0}
          step={0.05}
          value={layer.raster_opacity}
          onChange={(value) => {
            setValidationError(null);
            write({ raster_opacity: value });
          }}
        />
      </InspectorGroup>
      <InspectorGroup
        collapsible
        defaultOpen={false}
        icon={<ArrowRightLeft aria-hidden="true" size={16} strokeWidth={1.75} />}
        summary={vectorQuantity ? `${vectorStyle.scale.toFixed(1)}× · ${Math.round(vectorStyle.opacity * 100)}%` : "Scalar field"}
        title="Vectors"
        variant="nav"
      >
        {vectorBudget !== undefined && onVectorBudgetChange ? (
          <PlanarSliderRow
            disabled={disabled || !vectorQuantity}
            formatValue={(value) => `${Math.round(value)}`}
            hint={vectorHint}
            label="Vector density"
            max={8000}
            min={100}
            step={100}
            value={vectorBudget}
            onChange={onVectorBudgetChange}
          />
        ) : null}
        <PlanarSliderRow
          disabled={disabled || !vectorQuantity}
          formatValue={(value) => `${value.toFixed(1)}×`}
          hint={vectorHint}
          label="Vector scale"
          max={3}
          min={0.2}
          step={0.1}
          value={vectorStyle.scale}
          onChange={(value) => patchVectorStyle({ scale: value })}
        />
        <PlanarSliderRow
          disabled={disabled || !vectorQuantity}
          formatValue={(value) => `${Math.round(value * 100)}%`}
          hint={vectorHint}
          label="Vector opacity"
          max={1}
          min={0}
          step={0.05}
          value={vectorStyle.opacity}
          onChange={(value) => patchVectorStyle({ opacity: value })}
        />
        <PlanarSliderRow
          disabled={disabled || !vectorQuantity}
          formatValue={(value) => `${value.toFixed(1)} px`}
          hint={vectorHint}
          label="Vector thickness"
          max={6}
          min={0.2}
          step={0.1}
          value={vectorStyle.thickness}
          onChange={(value) => patchVectorStyle({ thickness: value })}
        />
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Vector length mode</span>
          <SegmentedControl<string>
            aria-label="Vector length mode"
            columns={2}
            disabled={disabled || !vectorQuantity}
            options={PLANAR_VECTOR_LENGTH_MODE_ITEMS.map((item) => ({
              label: item.label,
              value: item.value,
              disabled: disabled || !vectorQuantity,
            }))}
            value={vectorStyle.length_mode}
            onValueChange={(value) => patchVectorStyle({ length_mode: value })}
          />
        </div>
        <div className="fm-inspector-form-field">
          <span className="fm-inspector-form-field__label">Vector color mode</span>
          <SegmentedControl<string>
            aria-label="Vector color mode"
            columns={3}
            disabled={disabled || !vectorQuantity}
            options={PLANAR_VECTOR_COLOR_MODE_ITEMS.map((item) => ({
              label: item.label,
              value: item.value,
              disabled: disabled || !vectorQuantity,
            }))}
            value={vectorStyle.color_mode}
            onValueChange={(value) => patchVectorStyle({ color_mode: value })}
          />
        </div>
        {vectorStyle.color_mode === "monochrome" ? (
          <ColorField disabled={disabled || !vectorQuantity} label="Vector color" value={vectorStyle.monochrome_color} onChange={(color) => patchVectorStyle({ monochrome_color: color })} />
        ) : null}
      </InspectorGroup>
      <InspectorGroup
        collapsible
        defaultOpen={false}
        icon={<Layers3 aria-hidden="true" size={16} strokeWidth={1.75} />}
        summary={morePassesOn.length > 0 ? `${morePassesOn.join(", ")}${contoursEnabled ? ` · ${contourLevels} iso` : ""}` : "Off"}
        title="More drawing"
        variant="nav"
      >
        <VisualizationDisplayPassesControl items={passItems(MORE_PASS_ITEMS)} />
        {onContourLevelsChange ? (
          <PlanarSliderRow
            disabled={disabled || !visible}
            formatValue={(value) => `${Math.round(value)} iso`}
            label="Contour levels"
            max={PLANAR_CONTOUR_LEVELS_MAX}
            min={PLANAR_CONTOUR_LEVELS_MIN}
            step={2}
            value={contourLevels}
            onChange={onContourLevelsChange}
          />
        ) : null}
        {morePassReasons.length > 0 ? (
          <p className="fm-planar-layer-editor__reasons">
            {morePassReasons.map(([pass, reason]) => `${pass}: ${reason}`).join(" ")}
          </p>
        ) : null}
      </InspectorGroup>
      {allowRemove ? (
        <div className="fm-inspector-toolbar">
          <Button
            disabled={disabled}
            disabledReason={targetReason}
            size="sm"
            type="button"
            variant="secondary"
            onClick={() => onWrite(removeFieldLayer(layers, layerId), layerId, { flush: true })}
          >
            {fallsBackToAll ? "Use All objects setting" : "Remove from 2D view"}
          </Button>
        </div>
      ) : null}
    </InspectorGroup>
  );
}
