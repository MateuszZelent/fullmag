"use client";

import { Box, FolderOpen, Plus, Shapes, Trash2, Upload } from "lucide-react";
import { useCallback, useRef, useState } from "react";

import { resolveStlSessionRelativePath } from "@/kernel/authoring/importedStlImport";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { validateWoodpile, type WoodpileParams } from "@/shared/domain/geometry/woodpile";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

import {
  ANGLE_UNITS,
  buildObjectSelection,
  formatLengthAuto,
  LENGTH_UNITS,
} from "../../../panels/model-roots/SpecInspectorHost";
import type { InspectorSectionSpec } from "../../../template";

import { WoodpileFields } from "./WoodpileFields";
import {
  createPolygonVertexRow,
  primitiveKindDisplayLabel,
  validateArchWaveguide,
  validateSimplePolygon,
  validateTorusRadii,
  validateTubeRadii,
  validateWrinkleShell,
  type ObjectGeometrySpecDraft,
  type PolygonVertexRow,
} from "./geometryShared";

/* ── Controlled Polygon Vertex Input (0 defaultValue) ── */

function formatVertexNm(meters: number): string {
  return String(Number((meters * 1e9).toFixed(3)));
}

function PolygonVertexAxisInput({
  ariaLabel,
  valueMeters,
  onChangeMeters,
}: {
  ariaLabel: string;
  valueMeters: number;
  onChangeMeters: (nextMeters: number) => void;
}) {
  const canonicalText = formatVertexNm(valueMeters);
  const [rawText, setRawText] = useState(canonicalText);
  const [prevMeters, setPrevMeters] = useState(valueMeters);
  const [lastCommittedMeters, setLastCommittedMeters] = useState(valueMeters);

  if (!Object.is(valueMeters, prevMeters)) {
    setPrevMeters(valueMeters);
    if (!Object.is(valueMeters, lastCommittedMeters)) {
      setLastCommittedMeters(valueMeters);
      setRawText(canonicalText);
    }
  }

  return (
    <Input
      aria-label={ariaLabel}
      inputMode="decimal"
      spellCheck={false}
      type="text"
      value={rawText}
      onBlur={() => {
        const trimmed = rawText.trim();
        const parsed = trimmed.length > 0 ? Number(trimmed) : Number.NaN;
        if (Number.isFinite(parsed)) {
          const nextMeters = parsed * 1e-9;
          setLastCommittedMeters(nextMeters);
          if (!Object.is(nextMeters, valueMeters)) {
            onChangeMeters(nextMeters);
          }
          setRawText(formatVertexNm(nextMeters));
        } else {
          setRawText(canonicalText);
        }
      }}
      onChange={(event) => {
        const nextText = event.target.value;
        setRawText(nextText);
        const trimmed = nextText.trim();
        const parsed = trimmed.length > 0 ? Number(trimmed) : Number.NaN;
        if (Number.isFinite(parsed)) {
          const nextMeters = parsed * 1e-9;
          setLastCommittedMeters(nextMeters);
          if (!Object.is(nextMeters, valueMeters)) {
            onChangeMeters(nextMeters);
          }
        }
      }}
    />
  );
}

function MeshAssetPathField({
  value,
  onChange,
}: {
  readonly value: string;
  readonly onChange: (nextPath: string) => void;
}) {
  const kernel = useOptionalKernel();
  const uploadInputRef = useRef<HTMLInputElement | null>(null);
  const [busy, setBusy] = useState(false);
  const [statusError, setStatusError] = useState<string | null>(null);

  const canBrowseServer = Boolean(kernel?.hasServerFileBrowserHost?.());
  const canUploadToSession = Boolean(kernel?.api?.sessionFiles?.upload);

  const handleBrowse = useCallback(async () => {
    if (!kernel?.hasServerFileBrowserHost?.() || !kernel.requestServerFileBrowser) return;
    setStatusError(null);
    try {
      const picked = await kernel.requestServerFileBrowser({
        mode: "open-file",
        title: "Select surface mesh asset",
        confirmLabel: "Select Mesh",
        initialPath: value.trim() || undefined,
        extensions: [".stl", ".msh", ".mesh.json"],
        allowUpload: true,
      });
      if (!picked?.path) return;
      let nextPath = picked.path;
      if (kernel.api?.sessionFiles?.list) {
        try {
          const listing = await kernel.api.sessionFiles.list();
          const relative = resolveStlSessionRelativePath(
            picked.path,
            listing.session_dir,
          );
          if (relative) {
            nextPath = relative;
          }
        } catch {
          // Keep full server path if session dir metadata is unavailable.
        }
      }
      onChange(nextPath);
    } catch (err) {
      setStatusError(
        err instanceof Error ? err.message : "Could not browse server files.",
      );
    }
  }, [kernel, onChange, value]);

  const handleUploadFile = useCallback(
    async (file: File) => {
      if (!kernel?.api?.sessionFiles?.upload) return;
      setBusy(true);
      setStatusError(null);
      try {
        const result = await kernel.api.sessionFiles.upload(file, {
          targetDir: "assets",
          conflictPolicy: "rename",
        }).promise;
        const entry = result.uploaded?.[0];
        if (!entry) {
          throw new Error("Upload completed without returning a session file path.");
        }
        onChange(entry.relative_path || entry.absolute_path);
      } catch (err) {
        setStatusError(
          err instanceof Error ? err.message : "Could not upload mesh file.",
        );
      } finally {
        setBusy(false);
      }
    },
    [kernel, onChange],
  );

  return (
    <div className="flex flex-col gap-1.5" data-slot="mesh-asset-path-field">
      <div className="flex items-center gap-1.5">
        <Input
          aria-label="Surface mesh asset ID / path"
          className="flex-1 font-mono text-xs"
          disabled={busy}
          placeholder="assets/waveguide_manifold.stl"
          spellCheck={false}
          type="text"
          value={value}
          onChange={(event) => {
            setStatusError(null);
            onChange(event.target.value);
          }}
        />
        {canBrowseServer ? (
          <Button
            disabled={busy}
            size="sm"
            title="Pick a mesh file from the server or session directory"
            type="button"
            variant="secondary"
            onClick={() => void handleBrowse()}
          >
            <FolderOpen aria-hidden="true" size={12} />
            <span>Browse…</span>
          </Button>
        ) : null}
        {canUploadToSession ? (
          <>
            <Input
              ref={uploadInputRef}
              accept=".stl,.msh,.mesh.json"
              aria-label="Upload mesh asset file"
              className="sr-only"
              type="file"
              onChange={(event) => {
                const file = event.target.files?.[0];
                event.target.value = "";
                if (file) {
                  void handleUploadFile(file);
                }
              }}
            />
            <Button
              disabled={busy}
              size="sm"
              title="Upload a local mesh file into the session assets directory"
              type="button"
              variant="secondary"
              onClick={() => uploadInputRef.current?.click()}
            >
              <Upload aria-hidden="true" size={12} />
              <span>{busy ? "Uploading…" : "Upload…"}</span>
            </Button>
          </>
        ) : null}
      </div>
      {statusError ? (
        <span className="text-xs text-red-300" role="alert">
          {statusError}
        </span>
      ) : null}
    </div>
  );
}

export interface GeometryShapeSectionOptions {
  materialOptions: readonly { id: string; label: string }[];
}

export function buildGeometryShapeSections({
  materialOptions,
}: GeometryShapeSectionOptions): InspectorSectionSpec<ObjectGeometrySpecDraft>[] {
  return [
    {
      id: "geometry-shape-kind",
      modeTabId: "shape",
      title: "Primitive family",
      icon: Shapes,
      defaultOpen: true,
      showWhen: (d) => !d.compositeSummary,
      summary: (d) => primitiveKindDisplayLabel(d.primitiveKind),
      rows: [
        {
          key: "draftName",
          type: "text",
          label: "New object name",
          showWhen: (d) => d.mode === "draft-new",
          validate: (val) => (val.trim().length === 0 ? "Object name is required." : null),
        },
        {
          key: "materialRef",
          type: "reference",
          label: "Material",
          targetKindLabel: "Material",
          showWhen: (d) => d.mode === "draft-new",
          allowNone: { label: "Unassigned" },
          options: () => materialOptions,
        },
        {
          key: "regionName",
          type: "text",
          label: "Region",
          placeholder: "Optional region name",
          showWhen: (d) => d.mode === "draft-new",
        },
        {
          key: "primitiveKind",
          type: "select",
          label: "Primitive kind",
          structural: true,
          options: [
            { value: "Box", label: "Box (rectangular prism)", group: "Analytic solids" },
            { value: "Cylinder", label: "Cylinder / disk", group: "Analytic solids" },
            { value: "Ellipsoid", label: "Ellipsoid", group: "Analytic solids" },
            { value: "Sphere", label: "Sphere", group: "Analytic solids" },
            { value: "Woodpile", label: "Woodpile (FEM)", group: "Shells & rings" },
            { value: "Tube", label: "Tube (hollow cylinder / ring)", group: "Shells & rings" },
            { value: "Cone", label: "Cone / truncated frustum", group: "Shells & rings" },
            { value: "Torus", label: "Torus", group: "Shells & rings" },
            {
              value: "ArchWaveguide",
              label: "Arch waveguide (3D curved strip)",
              group: "Waveguides & extrusions",
            },
            {
              value: "WrinkleShell",
              label: "Wrinkle shell (curved vdW flake)",
              group: "Shells & rings",
            },
            {
              value: "PolygonExtrusion",
              label: "Polygon Prism (2D contour)",
              group: "Waveguides & extrusions",
            },
            {
              value: "ImportedMesh",
              label: "Imported surface / CAD mesh",
              group: "External assets",
            },
          ],
        },
        {
          key: "symmetryAxis",
          type: "segmented",
          label: "Principal axis",
          showWhen: (d) =>
            d.primitiveKind === "Cylinder" ||
            d.primitiveKind === "Tube" ||
            d.primitiveKind === "Cone" ||
            d.primitiveKind === "Torus" ||
            d.primitiveKind === "PolygonExtrusion",
          options: [
            { value: "x", label: "X" },
            { value: "y", label: "Y" },
            { value: "z", label: "Z" },
          ],
        },
      ],
    },
    {
      id: "geometry-shape-dimensions",
      modeTabId: "shape",
      title: "Parametric dimensions",
      icon: Box,
      defaultOpen: true,
      showWhen: (d) => !d.compositeSummary,
      rows: [
        {
          key: "woodpile",
          type: "custom",
          wide: true,
          label: "Alternating rods",
          showWhen: (d) => d.primitiveKind === "Woodpile",
          validate: (p) => validateWoodpile(p as WoodpileParams),
          render: (ctx) => (
            <WoodpileFields
              key={ctx.draft.objectId}
              objectId={ctx.draft.mode === "committed" ? ctx.draft.objectId : undefined}
              value={ctx.draft.woodpile}
              onChange={(p) => ctx.setField("woodpile", p)}
              onOpenRules={ctx.draft.mode === "committed" ? () => {
                const selection = buildObjectSelection(ctx.draft.objectId, "object.mesh", "Mesh");
                if (selection.ref?.type === "scene-object") {
                  ctx.selectNode({ ...selection, ref: { ...selection.ref, initialMeshTab: "refinement" } });
                }
              } : undefined}
            />
          ),
        },
        /* Box & Ellipsoid */
        {
          key: "sizeX",
          type: "quantity",
          label: "Extent X",
          symbol: (
            <>
              L<sub>x</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Box" || d.primitiveKind === "Ellipsoid",
          validate: (v) => (v > 0 ? null : "Extent X must be strictly positive."),
        },
        {
          key: "sizeY",
          type: "quantity",
          label: "Extent Y",
          symbol: (
            <>
              L<sub>y</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Box" || d.primitiveKind === "Ellipsoid",
          validate: (v) => (v > 0 ? null : "Extent Y must be strictly positive."),
        },
        {
          key: "sizeZ",
          type: "quantity",
          label: "Thickness Z",
          symbol: (
            <>
              L<sub>z</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Box" || d.primitiveKind === "Ellipsoid",
          validate: (v) => (v > 0 ? null : "Thickness Z must be strictly positive."),
        },

        /* Cylinder & Sphere */
        {
          key: "radius",
          type: "quantity",
          label: "Radius",
          symbol: <>R</>,
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Cylinder" || d.primitiveKind === "Sphere",
          validate: (v) => (v > 0 ? null : "Radius R must be strictly positive."),
        },
        {
          key: "height",
          type: "quantity",
          label: "Height / thickness",
          symbol: <>h</>,
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) =>
            d.primitiveKind === "Cylinder" ||
            d.primitiveKind === "Tube" ||
            d.primitiveKind === "Cone" ||
            d.primitiveKind === "ArchWaveguide" ||
            d.primitiveKind === "PolygonExtrusion",
          validate: (v) => (v > 0 ? null : "Height h must be strictly positive."),
        },

        /* Tube */
        {
          key: "innerRadius",
          type: "quantity",
          label: "Inner radius",
          symbol: (
            <>
              R<sub>in</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Tube",
          validate: (v, d) => validateTubeRadii(v, d.outerRadius),
        },
        {
          key: "outerRadius",
          type: "quantity",
          label: "Outer radius",
          symbol: (
            <>
              R<sub>out</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Tube",
          validate: (v, d) => validateTubeRadii(d.innerRadius, v),
        },

        /* Cone */
        {
          key: "bottomRadius",
          type: "quantity",
          label: "Bottom radius",
          symbol: (
            <>
              R<sub>1</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          showWhen: (d) => d.primitiveKind === "Cone",
          validate: (v, d) =>
            v < 0
              ? "Bottom radius must be non-negative."
              : v + d.topRadius <= 0
                ? "At least one cone radius must be strictly positive."
                : null,
        },
        {
          key: "topRadius",
          type: "quantity",
          label: "Top radius",
          symbol: (
            <>
              R<sub>2</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          showWhen: (d) => d.primitiveKind === "Cone",
          validate: (v, d) =>
            v < 0
              ? "Top radius must be non-negative."
              : d.bottomRadius + v <= 0
                ? "At least one cone radius must be strictly positive."
                : null,
        },

        /* Torus */
        {
          key: "majorRadius",
          type: "quantity",
          label: "Major ring radius",
          symbol: (
            <>
              R<sub>maj</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Torus",
          validate: (v, d) => validateTorusRadii(v, d.minorRadius),
        },
        {
          key: "minorRadius",
          type: "quantity",
          label: "Minor tube radius",
          symbol: (
            <>
              r<sub>min</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "Torus",
          validate: (v, d) => validateTorusRadii(d.majorRadius, v),
        },

        /* ArchWaveguide */
        {
          key: "archProfile",
          type: "segmented",
          label: "Arch profile",
          structural: true,
          showWhen: (d) => d.primitiveKind === "ArchWaveguide",
          options: [
            { value: "parabolic_arch", label: "Parabolic arch" },
            { value: "circular_arc", label: "Circular arc" },
          ],
        },
        {
          key: "length",
          type: "quantity",
          label: "Span length",
          symbol: <>L</>,
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "ArchWaveguide",
          validate: (v, d) => validateArchWaveguide({ ...d, length: v }).errors.length ?? null,
        },
        {
          key: "width",
          type: "quantity",
          label: "Strip width",
          symbol: <>w</>,
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "ArchWaveguide" || d.primitiveKind === "WrinkleShell",
          validate: (v, d) => {
            if (d.primitiveKind === "WrinkleShell") {
              return validateWrinkleShell({ ...d, width: v }).errors.width ?? null;
            }
            const res = validateArchWaveguide({ ...d, width: v });
            return res.errors.width ?? res.errors.archRadius ?? null;
          },
        },
        {
          key: "archHeight",
          type: "quantity",
          label: "Apex arch height",
          symbol: (
            <>
              h<sub>arch</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          showWhen: (d) =>
            d.primitiveKind === "ArchWaveguide" && d.archProfile === "parabolic_arch",
          validate: (v, d) =>
            validateArchWaveguide({ ...d, archHeight: v }).errors.archHeight ?? null,
        },
        {
          key: "archRadius",
          type: "quantity",
          label: "Centerline arc radius",
          symbol: (
            <>
              R<sub>arc</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) =>
            d.primitiveKind === "ArchWaveguide" && d.archProfile === "circular_arc",
          validate: (v, d) =>
            validateArchWaveguide({ ...d, archRadius: v }).errors.archRadius ?? null,
        },
        {
          key: "archAngleRad",
          type: "quantity",
          label: "Opening angle",
          symbol: <>&Delta;&theta;</>,
          units: ANGLE_UNITS,
          defaultDisplayUnit: "deg",
          showWhen: (d) =>
            d.primitiveKind === "ArchWaveguide" && d.archProfile === "circular_arc",
          validate: (v, d) =>
            validateArchWaveguide({ ...d, archAngleRad: v }).errors.archAngleRad ?? null,
        },
        {
          key: "z0",
          type: "quantity",
          label: "Base elevation",
          symbol: (
            <>
              z<sub>0</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          showWhen: (d) =>
            d.primitiveKind === "ArchWaveguide" || d.primitiveKind === "WrinkleShell",
        },
        /* WrinkleShell */
        {
          key: "wrinklePeriodY",
          type: "quantity",
          label: "Periodic length along Y",
          symbol: (
            <>
              L<sub>y</sub>
            </>
          ),
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "WrinkleShell",
          validate: (v, d) =>
            validateWrinkleShell({ ...d, wrinklePeriodY: v }).errors.wrinklePeriodY ?? null,
        },
        {
          key: "wrinkleThickness",
          type: "quantity",
          label: "Shell thickness",
          symbol: <>t</>,
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "WrinkleShell",
          hint: "Normal shell thickness t; must satisfy t/2 < min R_curv to prevent focal caustics.",
          validate: (v, d) =>
            validateWrinkleShell({ ...d, wrinkleThickness: v }).errors.wrinkleThickness ?? null,
        },
        {
          key: "wrinkleProfileExpr",
          type: "expression",
          label: "Mid-surface profile h(x)",
          symbol: <>h(x)</>,
          placeholder: "45e-9 * exp(-(x / 120e-9)**2)",
          allowedVariables: ["x"],
          showWhen: (d) => d.primitiveKind === "WrinkleShell",
          hint: "Analytic 1D wrinkle profile h(x) in meters extruded along y with exact normal offset ±t/2.",
          validate: (v, d) =>
            validateWrinkleShell({ ...d, wrinkleProfileExpr: v }).errors.wrinkleProfileExpr ?? null,
        },
        {
          key: "wrinkleMembraneStrain",
          type: "number",
          label: "In-plane membrane strain",
          symbol: (
            <>
              &epsilon;<sub>0</sub>
            </>
          ),
          step: 0.001,
          showWhen: (d) => d.primitiveKind === "WrinkleShell",
          hint: "Uniform membrane strain ε_0 superposed on Kirchhoff–Love bending strain −ζ κ(x).",
          validate: (v, d) =>
            validateWrinkleShell({ ...d, wrinkleMembraneStrain: v }).errors.wrinkleMembraneStrain ??
            null,
        },
        {
          key: "wrinkleC13OverC33",
          type: "number",
          label: "Plane-stress ratio C13 / C33",
          symbol: (
            <>
              C<sub>13</sub>/C<sub>33</sub>
            </>
          ),
          step: 0.05,
          showWhen: (d) => d.primitiveKind === "WrinkleShell",
          hint: "Out-of-plane relaxation ε_nn = −(C13/C33) ε_ss (≈ 0.25 for layered CGT).",
          validate: (v, d) =>
            validateWrinkleShell({ ...d, wrinkleC13OverC33: v }).errors.wrinkleC13OverC33 ?? null,
        },
        {
          type: "readonly",
          label: "Derived apex rise",
          mono: true,
          showWhen: (d) =>
            d.primitiveKind === "ArchWaveguide" && d.archProfile === "circular_arc",
          format: (d) => {
            const rise = d.archRadius * (1 - Math.cos(Math.abs(d.archAngleRad) / 2));
            return formatLengthAuto(rise) ?? "0 nm";
          },
        },

        /* PolygonExtrusion — Single Controlled Vertex Editor */
        {
          key: "polygonVertices",
          type: "custom",
          label: "2D contour vertices (nm)",
          wide: true,
          showWhen: (d) => d.primitiveKind === "PolygonExtrusion",
          validate: (verts) => validateSimplePolygon(verts as readonly PolygonVertexRow[]),
          render: (ctx) => (
            <div className="flex flex-col gap-1.5" data-slot="polygon-vertex-editor">
              {ctx.draft.polygonVertices.map((vtx, idx) => (
                <div key={vtx._rowId} className="flex items-center gap-1.5">
                  <span className="w-6 font-mono text-xs text-[var(--fm-text-muted)]">
                    V{idx + 1}
                  </span>
                  <PolygonVertexAxisInput
                    ariaLabel={`Vertex ${idx + 1} X (nm)`}
                    valueMeters={vtx.x_m}
                    onChangeMeters={(nextXm) =>
                      ctx.setField(
                        "polygonVertices",
                        ctx.draft.polygonVertices.map((item) =>
                          item._rowId === vtx._rowId ? { ...item, x_m: nextXm } : item,
                        ),
                      )
                    }
                  />
                  <PolygonVertexAxisInput
                    ariaLabel={`Vertex ${idx + 1} Y (nm)`}
                    valueMeters={vtx.y_m}
                    onChangeMeters={(nextYm) =>
                      ctx.setField(
                        "polygonVertices",
                        ctx.draft.polygonVertices.map((item) =>
                          item._rowId === vtx._rowId ? { ...item, y_m: nextYm } : item,
                        ),
                      )
                    }
                  />
                  <Button
                    aria-label={`Remove vertex ${idx + 1}`}
                    disabled={ctx.draft.polygonVertices.length <= 3}
                    size="icon"
                    type="button"
                    variant="ghost"
                    onClick={() =>
                      ctx.setField(
                        "polygonVertices",
                        ctx.draft.polygonVertices.filter((item) => item._rowId !== vtx._rowId),
                      )
                    }
                  >
                    <Trash2 aria-hidden="true" size={12} />
                  </Button>
                </div>
              ))}
              <Button
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => {
                  const last = ctx.draft.polygonVertices.at(-1);
                  ctx.setField("polygonVertices", [
                    ...ctx.draft.polygonVertices,
                    createPolygonVertexRow((last?.x_m ?? 0) + 20e-9, last?.y_m ?? 0),
                  ]);
                }}
              >
                <Plus aria-hidden="true" size={12} />
                <span>Add Polygon Vertex</span>
              </Button>
            </div>
          ),
        },

        /* ImportedMesh */
        {
          key: "meshAssetPath",
          type: "custom",
          label: "Surface mesh asset ID / path",
          wide: true,
          showWhen: (d) => d.primitiveKind === "ImportedMesh",
          validate: (v) =>
            typeof v !== "string" || v.trim().length === 0
              ? "Provide a session mesh asset identifier or path."
              : null,
          render: (ctx) => (
            <MeshAssetPathField
              value={ctx.draft.meshAssetPath}
              onChange={(nextPath) => ctx.setField("meshAssetPath", nextPath)}
            />
          ),
        },
        {
          key: "meshUnitScale",
          type: "quantity",
          label: "Coordinate unit scale",
          units: LENGTH_UNITS,
          defaultDisplayUnit: "nm",
          min: 0,
          minExclusive: true,
          showWhen: (d) => d.primitiveKind === "ImportedMesh",
          validate: (v) =>
            Number.isFinite(v) && v > 0
              ? null
              : "Coordinate unit scale must be strictly positive.",
        },
      ],
    },
  ];
}
