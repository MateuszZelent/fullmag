"use client";

import { BookOpen, Database, Plus, Search, Sparkles, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import type {
  MaterialLibraryEntryResource,
  MaterialLibraryResource,
  PublishedMaterialVersion,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useMaterialLibraryResource } from "@/kernel/resources/materialLibraryResources";
import { ELASTIC_SYMMETRY_LABELS, resolveMaterialClass } from "@/shared/domain/material/materialLibrary";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";

import { ELECTRON_GAMMA_PER_G } from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorActionContext } from "../../../template";
import {
  type BuiltInReferenceMaterial,
  computeExchangeLengthMeters,
  REFERENCE_MATERIALS_CATALOG,
  suggestNewMaterialId,
  type UnifiedObjectMaterialDraft,
} from "./materialShared";

type PickerCategory =
  | "all"
  | "ferromagnets"
  | "perpendicular-dmi"
  | "low-damping"
  | "elastic-solids"
  | "conductors";

const PICKER_CATEGORIES: readonly { readonly id: PickerCategory; readonly label: string }[] = [
  { id: "all", label: "All" },
  { id: "ferromagnets", label: "Ferromagnets" },
  { id: "perpendicular-dmi", label: "Perpendicular / DMI" },
  { id: "low-damping", label: "Low-Damping" },
  { id: "elastic-solids", label: "Elastic Solids" },
  { id: "conductors", label: "Conductors" },
];

function isElasticSolidPreset(preset: BuiltInReferenceMaterial): boolean {
  return preset.category === "Elastic Solids" || preset.materialClass === "elastic_solid";
}

function isPresetCompatibleWithDraft(
  preset: BuiltInReferenceMaterial,
  draft: Pick<UnifiedObjectMaterialDraft, "isElasticSolidBody" | "isMagneticBody">,
): boolean {
  const elasticPreset = isElasticSolidPreset(preset);
  if (draft.isElasticSolidBody) return elasticPreset;
  if (draft.isMagneticBody) return !elasticPreset;
  return !elasticPreset;
}

function matchesCategory(
  preset: BuiltInReferenceMaterial,
  category: PickerCategory,
): boolean {
  switch (category) {
    case "all":
      return true;
    case "ferromagnets":
      return preset.ms > 0;
    case "perpendicular-dmi":
      return (
        preset.ms > 0 &&
        (Math.abs(preset.ku1) > 0 || preset.dind !== 0 || preset.dbulk !== 0)
      );
    case "low-damping":
      return preset.ms > 0 && preset.alpha > 0 && preset.alpha <= 0.005;
    case "elastic-solids":
      return isElasticSolidPreset(preset);
    case "conductors":
      return preset.category === "Non-magnetic Conductors";
  }
}

function resolvePresetBadge(preset: BuiltInReferenceMaterial): {
  label: string;
  variant: "secondary" | "accent" | "default";
} {
  if (preset.materialClass === "elastic_solid" || preset.category === "Elastic Solids") {
    return { label: "Elastic Solid", variant: "default" };
  }
  if (preset.ms <= 0) {
    return { label: "Conductor", variant: "default" };
  }
  if (preset.dind !== 0 || preset.dbulk !== 0) {
    return { label: "Chiral / DMI", variant: "accent" };
  }
  if (Math.abs(preset.ku1) > 0) {
    return { label: "Uniaxial / PMA", variant: "accent" };
  }
  if (preset.alpha > 0 && preset.alpha <= 0.001) {
    return { label: "Low-α Ferrimagnet", variant: "secondary" };
  }
  return { label: "Ferromagnet", variant: "secondary" };
}

function formatAlpha(alpha: number): string {
  if (alpha < 0.001) return alpha.toFixed(4);
  if (alpha < 0.01) return alpha.toFixed(3);
  return alpha.toFixed(3).replace(/0$/, "");
}

function formatParamPills(
  preset: BuiltInReferenceMaterial,
): readonly { readonly symbol: string; readonly value: string }[] {
  if (preset.materialClass === "elastic_solid" || preset.category === "Elastic Solids") {
    const pills: { symbol: string; value: string }[] = [
      { symbol: "ρ", value: `${preset.density.toLocaleString("en-US")} kg/m³` },
    ];
    if (preset.elasticSymmetry) {
      pills.push({ symbol: "Sym", value: ELASTIC_SYMMETRY_LABELS[preset.elasticSymmetry] });
    }
    if (preset.elasticSymmetry === "isotropic" && preset.youngsModulusPa != null) {
      pills.push({ symbol: "E", value: `${(preset.youngsModulusPa / 1e9).toFixed(0)} GPa` });
      if (preset.poissonsRatio != null) {
        pills.push({ symbol: "ν", value: String(preset.poissonsRatio) });
      }
    } else if (preset.c11 != null) {
      pills.push({ symbol: "C11", value: `${(preset.c11 / 1e9).toFixed(1)} GPa` });
      if (preset.c44 != null) {
        pills.push({ symbol: "C44", value: `${(preset.c44 / 1e9).toFixed(1)} GPa` });
      }
    }
    return pills;
  }

  if (preset.ms <= 0) {
    return [
      { symbol: "σ", value: `${(preset.sigma / 1e6).toFixed(2)} MS/m` },
      { symbol: "ρ", value: `${preset.density.toLocaleString("en-US")} kg/m³` },
    ];
  }

  const pills: { symbol: string; value: string }[] = [
    { symbol: "Ms", value: `${(preset.ms / 1e3).toFixed(0)} kA/m` },
    { symbol: "Aex", value: `${(preset.aex * 1e12).toFixed(1)} pJ/m` },
    { symbol: "α", value: formatAlpha(preset.alpha) },
  ];
  if (Math.abs(preset.ku1) > 0) {
    pills.push({ symbol: "Ku1", value: `${(preset.ku1 / 1e3).toFixed(0)} kJ/m³` });
  }
  if (preset.dind !== 0) {
    pills.push({ symbol: "Dind", value: `${(preset.dind * 1e3).toFixed(1)} mJ/m²` });
  }
  if (Math.abs(preset.kc1) > 0) {
    pills.push({ symbol: "Kc1", value: `${(preset.kc1 / 1e3).toFixed(1)} kJ/m³` });
  }
  return pills;
}

export interface MaterialLibraryPickerDialogProps {
  readonly ctx: InspectorActionContext<UnifiedObjectMaterialDraft>;
  readonly existingIds: ReadonlySet<string>;
  readonly hasActiveModelMaterial: boolean;
  readonly onOpenFullCatalog: () => void;
}

function mapLibraryPropertiesToReference(input: {
  readonly id: string;
  readonly name: string;
  readonly materialClass: ReturnType<typeof resolveMaterialClass>;
  readonly properties: Record<string, unknown>;
  readonly fallback?: BuiltInReferenceMaterial;
}): BuiltInReferenceMaterial {
  const { id, name, materialClass, properties, fallback } = input;
  const num = (key: string, defaultVal: number): number => {
    const v = properties[key];
    return typeof v === "number" && Number.isFinite(v) ? v : defaultVal;
  };
  const optNum = (key: string, defaultVal?: number): number | undefined => {
    const v = properties[key];
    return typeof v === "number" && Number.isFinite(v) ? v : defaultVal;
  };
  const isElastic = materialClass === "elastic_solid";
  const ms = num("Ms", fallback?.ms ?? 0);
  const category: BuiltInReferenceMaterial["category"] = isElastic
    ? "Elastic Solids"
    : ms > 0
      ? "Ferromagnets & Ferrimagnets"
      : (fallback?.category ?? "Non-magnetic Conductors");

  return {
    id,
    name,
    category,
    materialClass,
    ms,
    aex: num("Aex", fallback?.aex ?? 0),
    alpha: num("alpha", fallback?.alpha ?? 0.01),
    landeG: num("lande_g", fallback?.landeG ?? 2.0),
    ku1: num("Ku1", fallback?.ku1 ?? 0),
    ku2: num("Ku2", fallback?.ku2 ?? 0),
    kc1: num("Kc1", fallback?.kc1 ?? 0),
    kc2: num("Kc2", fallback?.kc2 ?? 0),
    dind: num("Dind", fallback?.dind ?? 0),
    dbulk: num("Dbulk", fallback?.dbulk ?? 0),
    sigma: num("sigma", fallback?.sigma ?? 0),
    density: num("density_kg_m3", fallback?.density ?? 7800),
    elasticSymmetry:
      (typeof properties.elastic_symmetry === "string"
        ? (properties.elastic_symmetry as BuiltInReferenceMaterial["elasticSymmetry"])
        : fallback?.elasticSymmetry),
    youngsModulusPa: optNum("youngs_modulus_pa", fallback?.youngsModulusPa),
    poissonsRatio: optNum("poissons_ratio", fallback?.poissonsRatio),
    c11: optNum("c11_pa", fallback?.c11),
    c12: optNum("c12_pa", fallback?.c12),
    c44: optNum("c44_pa", fallback?.c44),
    c13: optNum("c13_pa", fallback?.c13),
    c33: optNum("c33_pa", fallback?.c33),
    c14: optNum("c14_pa", fallback?.c14),
    magnetoelasticKind:
      (typeof properties.magnetoelastic_kind === "string"
        ? (properties.magnetoelastic_kind as BuiltInReferenceMaterial["magnetoelasticKind"])
        : fallback?.magnetoelasticKind),
    b1: optNum("b1_j_m3", fallback?.b1),
    b2: optNum("b2_j_m3", fallback?.b2),
    lambdaS: optNum("lambda_s", fallback?.lambdaS),
  };
}

function mergeCatalogWithLiveLibrary(
  libraryData: MaterialLibraryResource | null,
): readonly BuiltInReferenceMaterial[] {
  if (!libraryData) return REFERENCE_MATERIALS_CATALOG;

  const staticByKey = new Map<string, BuiltInReferenceMaterial>();
  for (const item of REFERENCE_MATERIALS_CATALOG) {
    const normalizedId = item.id.replace(/^preset-/, "").toLowerCase();
    staticByKey.set(normalizedId, item);
  }

  const merged: BuiltInReferenceMaterial[] = [];
  const coveredKeys = new Set<string>();

  const pushEntry = (entry: MaterialLibraryEntryResource) => {
    const rawKey = entry.id.startsWith("builtin:")
      ? entry.id.slice("builtin:".length).toLowerCase()
      : entry.id.toLowerCase();
    const fallback = staticByKey.get(rawKey);
    if (fallback) coveredKeys.add(rawKey);
    merged.push(
      mapLibraryPropertiesToReference({
        id: entry.id.replace(/[^a-zA-Z0-9_-]+/g, "-"),
        name: entry.name,
        materialClass: resolveMaterialClass(entry),
        properties: (entry.properties ?? {}) as Record<string, unknown>,
        fallback,
      }),
    );
  };

  for (const entry of libraryData.entries ?? []) {
    pushEntry(entry);
  }

  for (const published of (libraryData.versions ?? []) as readonly PublishedMaterialVersion[]) {
    if (published.archived) continue;
    const ver = published.source?.version;
    const labelSuffix = ver ? ` (${ver.family}.${ver.version})` : "";
    merged.push(
      mapLibraryPropertiesToReference({
        id: published.source.catalog_id.replace(/[^a-zA-Z0-9_-]+/g, "-"),
        name: `${published.display_name || published.source.name}${labelSuffix}`,
        materialClass: resolveMaterialClass(published.source),
        properties: (published.source.properties ?? {}) as Record<string, unknown>,
      }),
    );
  }

  // Keep any static reference presets (e.g. conductors / extra elastic solids)
  // not represented in the workspace catalog.
  for (const item of REFERENCE_MATERIALS_CATALOG) {
    const key = item.id.replace(/^preset-/, "").toLowerCase();
    if (!coveredKeys.has(key)) {
      merged.push(item);
    }
  }
  return merged;
}

function LiveMaterialLibrarySync({
  enabled,
  onData,
}: {
  readonly enabled: boolean;
  readonly onData: (data: MaterialLibraryResource | null) => void;
}) {
  const library = useMaterialLibraryResource({ enabled });
  useEffect(() => {
    onData(library.data ?? null);
  }, [library.data, onData]);
  return null;
}

export function MaterialLibraryPickerDialog({
  ctx,
  existingIds,
  hasActiveModelMaterial,
  onOpenFullCatalog,
}: MaterialLibraryPickerDialogProps) {
  const kernel = useKernel();
  const canQueryLiveLibrary =
    typeof kernel?.api?.workspace?.listMaterials === "function";
  const [liveLibrary, setLiveLibrary] = useState<MaterialLibraryResource | null>(
    null,
  );
  const [pickerOpen, setPickerOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeCategory, setActiveCategory] = useState<PickerCategory>("all");

  const catalogPresets = useMemo(
    () => mergeCatalogWithLiveLibrary(liveLibrary),
    [liveLibrary],
  );

  const visibleCategories = useMemo(
    () =>
      PICKER_CATEGORIES.filter((category) =>
        ctx.draft.isElasticSolidBody
          ? category.id === "elastic-solids"
          : category.id !== "elastic-solids",
      ),
    [ctx.draft.isElasticSolidBody],
  );

  const filteredPresets = useMemo(() => {
    const q = query.trim().toLowerCase();
    return catalogPresets.filter((preset) => {
      if (!isPresetCompatibleWithDraft(preset, ctx.draft)) return false;
      if (!matchesCategory(preset, activeCategory)) return false;
      if (!q) return true;
      return (
        preset.name.toLowerCase().includes(q) ||
        preset.id.toLowerCase().includes(q) ||
        preset.category.toLowerCase().includes(q)
      );
    });
  }, [activeCategory, catalogPresets, ctx.draft, query]);

  const closePicker = () => {
    setPickerOpen(false);
  };

  const applyPreset = (preset: BuiltInReferenceMaterial) => {
    if (!isPresetCompatibleWithDraft(preset, ctx.draft)) return;
    const generatedId = suggestNewMaterialId(
      `${preset.id}-${ctx.draft.objectId || "obj"}`,
      existingIds,
    );
    const isElasticPreset = isElasticSolidPreset(preset);
    const hasPositiveMs = !isElasticPreset && preset.ms > 0;
    ctx.patchDraft({
      materialId: generatedId,
      newMaterialId: generatedId,
      materialName: preset.name,
      pendingNewMaterial: true,
      ...(isElasticPreset
        ? {
            materialClass: "elastic_solid",
            elasticityEnabled: true,
            magnetoelasticEnabled: false,
          }
        : {}),
      msSet: hasPositiveMs,
      ms: preset.ms,
      aexSet: hasPositiveMs || (!isElasticPreset && preset.aex > 0),
      aex: preset.aex,
      alpha: preset.alpha,
      landeG: preset.landeG,
      gamma: preset.landeG * ELECTRON_GAMMA_PER_G,
      uniaxialEnabled: !isElasticPreset && (Math.abs(preset.ku1) > 0 || Math.abs(preset.ku2) > 0),
      ku1: preset.ku1,
      ku2: preset.ku2,
      cubicEnabled: !isElasticPreset && (Math.abs(preset.kc1) > 0 || Math.abs(preset.kc2) > 0),
      kc1: preset.kc1,
      kc2: preset.kc2,
      dindSet: !isElasticPreset && preset.dind !== 0,
      dind: preset.dind,
      dbulkSet: !isElasticPreset && preset.dbulk !== 0,
      dbulk: preset.dbulk,
      sigma: preset.sigma,
      density: preset.density,
      ...(preset.elasticSymmetry ? { elasticSymmetry: preset.elasticSymmetry } : {}),
      ...(preset.youngsModulusPa !== undefined ? { youngsModulusPa: preset.youngsModulusPa } : {}),
      ...(preset.poissonsRatio !== undefined ? { poissonsRatio: preset.poissonsRatio } : {}),
      ...(preset.c11 !== undefined ? { c11: preset.c11 } : {}),
      ...(preset.c12 !== undefined ? { c12: preset.c12 } : {}),
      ...(preset.c44 !== undefined ? { c44: preset.c44 } : {}),
      ...(preset.c13 !== undefined ? { c13: preset.c13 } : {}),
      ...(preset.c33 !== undefined ? { c33: preset.c33 } : {}),
      ...(preset.c14 !== undefined ? { c14: preset.c14 } : {}),
      ...(preset.magnetoelasticKind ? { magnetoelasticKind: preset.magnetoelasticKind } : {}),
      ...(preset.b1 !== undefined ? { b1: preset.b1 } : {}),
      ...(preset.b2 !== undefined ? { b2: preset.b2 } : {}),
      ...(preset.lambdaS !== undefined ? { lambdaS: preset.lambdaS } : {}),
    });
    setQuery("");
    setActiveCategory("all");
    setPickerOpen(false);
  };

  return (
    <div className="flex flex-wrap gap-1.5" data-slot="material-assignment-actions">
      {canQueryLiveLibrary ? (
        <LiveMaterialLibrarySync enabled={pickerOpen} onData={setLiveLibrary} />
      ) : null}
      <Button
        size="sm"
        type="button"
        variant="secondary"
        onClick={() => {
          setActiveCategory(ctx.draft.isElasticSolidBody ? "elastic-solids" : "all");
          setPickerOpen(true);
        }}
      >
        <Sparkles aria-hidden="true" size={12} />
        <span>Assign from Library</span>
      </Button>
      <Dialog
        open={pickerOpen}
        onOpenChange={(next) => {
          setPickerOpen(next);
          if (!next) {
            setQuery("");
            setActiveCategory("all");
          }
        }}
      >
        <DialogContent
          className="gap-0 p-0 sm:max-w-2xl w-[min(672px,calc(100vw-2rem))]"
          data-slot="reference-materials-popover"
        >
          <DialogHeader className="relative border-b border-[var(--fm-border-subtle)] bg-[var(--fm-section-bg)] px-5 py-4 pr-12">
            <div className="flex items-center gap-2">
              <Sparkles
                aria-hidden="true"
                className="shrink-0 text-[var(--fm-accent-text)]"
                size={15}
              />
              <DialogTitle>Assign Reference Material</DialogTitle>
            </div>
            <DialogDescription className="text-xs text-[var(--fm-text-muted)]">
              Stage a curated micromagnetic standard on this object. Click Apply in the Material inspector to commit.
            </DialogDescription>
            <Button
              aria-label="Close reference material picker"
              className="absolute top-3.5 right-3.5"
              size="icon"
              type="button"
              variant="ghost"
              onClick={closePicker}
            >
              <X aria-hidden="true" size={14} />
            </Button>
          </DialogHeader>

          <div className="flex flex-col gap-3 px-5 py-4">
            <div className="flex flex-col gap-2.5">
              <div className="relative flex items-center">
                <Search
                  aria-hidden="true"
                  className="pointer-events-none absolute left-2.5 text-[var(--fm-text-muted)]"
                  size={14}
                />
                <Input
                  aria-label="Filter reference materials"
                  className="w-full pl-8 pr-8"
                  placeholder="Filter materials (Permalloy, CoFeB, YIG, Cobalt, Pt…)"
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
                {query ? (
                  <Button
                    aria-label="Clear filter"
                    className="absolute right-1 h-6 w-6"
                    size="icon"
                    type="button"
                    variant="ghost"
                    onClick={() => setQuery("")}
                  >
                    <X aria-hidden="true" size={12} />
                  </Button>
                ) : null}
              </div>

              <div
                aria-label="Material categories"
                className="flex flex-wrap items-center justify-between gap-2"
                role="group"
              >
                <div className="flex flex-wrap items-center gap-1.5">
                  {visibleCategories.map((category) => {
                    const active = activeCategory === category.id;
                    return (
                      <Button
                        key={category.id}
                        aria-pressed={active}
                        className={
                          active
                            ? "h-7 rounded-full border border-[var(--fm-accent)] bg-[var(--fm-accent-soft)] px-2.5 text-xs font-medium text-[var(--fm-accent-text)] hover:bg-[var(--fm-accent-soft)]"
                            : "h-7 rounded-full border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-2.5 text-xs font-normal text-[var(--fm-text-secondary)] hover:border-[var(--fm-border-default)] hover:bg-[var(--fm-bg-hover)] hover:text-[var(--fm-text-primary)]"
                        }
                        size="sm"
                        type="button"
                        variant="ghost"
                        onClick={() => setActiveCategory(category.id)}
                      >
                        {category.label}
                      </Button>
                    );
                  })}
                </div>
                <span className="font-mono text-xs tabular-nums text-[var(--fm-text-muted)]">
                  {filteredPresets.length}{" "}
                  {filteredPresets.length === 1 ? "material" : "materials"}
                </span>
              </div>
            </div>

            <div className="flex max-h-[400px] flex-col gap-2 overflow-y-auto pr-1">
              {filteredPresets.map((preset) => {
                const badge = resolvePresetBadge(preset);
                const lexMeters = computeExchangeLengthMeters(preset.ms, preset.aex);
                const paramPills = formatParamPills(preset);

                return (
                  <Button
                    key={preset.id}
                    className="flex h-auto w-full shrink-0 flex-col items-stretch justify-start gap-2 whitespace-normal rounded-lg border border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-3.5 py-2.5 text-left transition-colors hover:border-[var(--fm-border-control)] hover:bg-[var(--fm-bg-elevated)] focus-visible:border-[var(--fm-accent)]"
                    data-preset-id={preset.id}
                    size="sm"
                    type="button"
                    variant="ghost"
                    onClick={() => applyPreset(preset)}
                  >
                    <span className="flex w-full items-center justify-between gap-2">
                      <span className="flex min-w-0 items-center gap-2">
                        <span className="truncate text-sm font-semibold text-[var(--fm-text-primary)]">
                          {preset.name}
                        </span>
                        <Badge className="shrink-0" variant={badge.variant}>
                          {badge.label}
                        </Badge>
                      </span>
                      {lexMeters !== null ? (
                        <span className="shrink-0 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-2 py-0.5 font-mono text-xs tabular-nums text-[var(--fm-accent-text)]">
                          l_ex {(lexMeters * 1e9).toFixed(1)} nm
                        </span>
                      ) : (
                        <span className="shrink-0 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-2 py-0.5 font-mono text-xs tabular-nums text-[var(--fm-text-secondary)]">
                          Non-magnetic
                        </span>
                      )}
                    </span>

                    <span className="flex w-full flex-wrap items-center gap-1.5">
                      {paramPills.map((pill) => (
                        <span
                          key={pill.symbol}
                          className="inline-flex items-baseline gap-1 rounded border border-[var(--fm-border-default)] bg-[var(--fm-bg-surface)] px-2 py-0.5 font-mono text-xs tabular-nums"
                        >
                          <span className="text-[var(--fm-text-secondary)]">
                            {pill.symbol}
                          </span>
                          <span className="font-medium text-[var(--fm-text-primary)]">
                            {pill.value}
                          </span>
                        </span>
                      ))}
                    </span>
                  </Button>
                );
              })}

              {filteredPresets.length === 0 ? (
                <div className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-4 py-8 text-center">
                  <p className="text-xs text-[var(--fm-text-muted)]">
                    No reference materials match the current filter
                    {query.trim() ? ` “${query.trim()}”` : ""}.
                  </p>
                  <Button
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => {
                      setQuery("");
                      setActiveCategory(ctx.draft.isElasticSolidBody ? "elastic-solids" : "all");
                    }}
                  >
                    Reset filters
                  </Button>
                </div>
              ) : null}
            </div>
          </div>

          <DialogFooter className="items-center justify-between border-t border-[var(--fm-border-subtle)] bg-[var(--fm-bg-panel)] px-5 py-3">
            <Button
              size="sm"
              type="button"
              variant="ghost"
              onClick={() => {
                closePicker();
                onOpenFullCatalog();
              }}
            >
              <BookOpen aria-hidden="true" size={13} />
              <span>Open Full Material Database…</span>
            </Button>
            <Button
              size="sm"
              type="button"
              variant="secondary"
              onClick={closePicker}
            >
              Cancel
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Button
        size="sm"
        type="button"
        variant="secondary"
        onClick={() => {
          const newId = suggestNewMaterialId(
            `custom-${ctx.draft.objectId || "mat"}`,
            existingIds,
          );
          ctx.patchDraft({
            materialId: newId,
            newMaterialId: newId,
            materialName: `Custom (${ctx.draft.objectName})`,
            pendingNewMaterial: true,
          });
        }}
      >
        <Plus aria-hidden="true" size={12} />
        <span>Create Custom</span>
      </Button>

      <Button size="sm" type="button" variant="ghost" onClick={onOpenFullCatalog}>
        <BookOpen aria-hidden="true" size={12} />
        <span>Open Full Catalog</span>
      </Button>

      {hasActiveModelMaterial ? (
        <Button size="sm" type="button" variant="ghost" onClick={onOpenFullCatalog}>
          <Database aria-hidden="true" size={12} />
          <span>Save copy to database</span>
        </Button>
      ) : null}
    </div>
  );
}
