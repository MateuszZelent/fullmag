import type {
  PlanarFieldOverlayState,
  VisualizationStatePatch,
  VisualizationStateResource,
} from "@/kernel/api/apiTypes";

type PlanarState = NonNullable<VisualizationStateResource["planar"]>;

export interface ActivePlanarFieldSpec {
  layer: PlanarFieldOverlayState | null;
  isOverlay: boolean;
  quantityId: string;
  component: PlanarState["component"];
  colormap: string;
  viewScope: PlanarState["view_scope"];
  range: PlanarState["range"];
}

/**
 * Resolves the active overlay layer in `planar.field_overlays` (2D-06):
 * prefers `preferredLayerId` when it matches a visible layer, otherwise the
 * first visible layer (top of stack), falling back to the first layer when all
 * are hidden, or `null` when `field_overlays` is empty (legacy mode).
 */
export function resolveActivePlanarFieldLayer(
  planar: Pick<PlanarState, "field_overlays"> | null | undefined,
  preferredLayerId?: string | null,
): PlanarFieldOverlayState | null {
  const overlays = planar?.field_overlays;
  if (!overlays || overlays.length === 0) return null;
  if (preferredLayerId) {
    const exactVisible = overlays.find(
      (layer) => layer.id === preferredLayerId && layer.visible !== false,
    );
    if (exactVisible) return exactVisible;
    const exactAny = overlays.find((layer) => layer.id === preferredLayerId);
    if (exactAny) return exactAny;
  }
  return overlays.find((layer) => layer.visible !== false) ?? overlays[0] ?? null;
}

/**
 * Single authoritative reader for the active 2D field quantity, component,
 * colormap, view scope, and range across shortcuts (V/X/Y/Z/M), CSV export,
 * Line-Cut Profile, and interactive colorbar controls.
 */
export function resolveActivePlanarFieldSpec(
  planar: PlanarState,
  preferredLayerId?: string | null,
): ActivePlanarFieldSpec {
  const layer = resolveActivePlanarFieldLayer(planar, preferredLayerId);
  if (layer) {
    return {
      colormap: layer.colormap ?? planar.colormap ?? "viridis",
      component: layer.component ?? planar.component ?? "magnitude",
      isOverlay: true,
      layer,
      quantityId: layer.quantity_id ?? planar.quantity_id ?? "",
      range: layer.range ?? planar.range,
      viewScope: layer.view_scope ?? planar.view_scope ?? { kind: "monitor_target" },
    };
  }
  return {
    colormap: planar.colormap ?? "viridis",
    component: planar.component ?? "magnitude",
    isOverlay: false,
    layer: null,
    quantityId: planar.quantity_id ?? "",
    range: planar.range,
    viewScope: planar.view_scope ?? { kind: "monitor_target" },
  };
}

/**
 * Builds an update targeting the active overlay in `planar.field_overlays`
 * when overlays exist, or top-level legacy `planar` fields otherwise.
 */
export function buildActivePlanarLayerUpdate(
  planar: PlanarState,
  layerPatch: Partial<Pick<PlanarFieldOverlayState, "colormap" | "component" | "quantity_id" | "range">>,
  preferredLayerId?: string | null,
): {
  patch: VisualizationStatePatch;
  touchedLayerId: string | null;
} {
  const activeLayer = resolveActivePlanarFieldLayer(planar, preferredLayerId);
  if (activeLayer && planar.field_overlays?.length) {
    const nextOverlays = planar.field_overlays.map((entry) =>
      entry.id === activeLayer.id
        ? { ...entry, ...layerPatch, id: entry.id, view_scope: entry.view_scope }
        : entry,
    );
    return {
      patch: {
        planar: {
          field_overlays: nextOverlays,
        },
      },
      touchedLayerId: activeLayer.id,
    };
  }
  return {
    patch: {
      planar: {
        ...(layerPatch.colormap !== undefined ? { colormap: layerPatch.colormap } : {}),
        ...(layerPatch.component !== undefined ? { component: layerPatch.component } : {}),
        ...(layerPatch.quantity_id !== undefined ? { quantity_id: layerPatch.quantity_id } : {}),
        ...(layerPatch.range !== undefined ? { range: layerPatch.range } : {}),
      },
    },
    touchedLayerId: null,
  };
}

/** Applies an overlay or legacy patch cleanly through `visualizationSync`. */
export function applyActivePlanarLayerUpdate(
  sync: {
    queuePatch: (patch: VisualizationStatePatch) => unknown;
    queuePlanarFieldOverlayPatch?: (patch: VisualizationStatePatch, touchedProfileId: string) => unknown;
    flushNow?: () => unknown;
  },
  update: { patch: VisualizationStatePatch; touchedLayerId: string | null },
  options?: { flush?: boolean },
): void {
  if (update.touchedLayerId && typeof sync.queuePlanarFieldOverlayPatch === "function") {
    sync.queuePlanarFieldOverlayPatch(update.patch, update.touchedLayerId);
  } else {
    sync.queuePatch(update.patch);
  }
  if (options?.flush) {
    void sync.flushNow?.();
  }
}
