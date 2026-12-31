import { ArrowRight, CheckCircle2 } from "lucide-react";

import type { MeshPolicyDiffRow } from "@/shared/domain/mesh/meshPolicyDiff";

function trimPrecision(value: number, sigFigs = 4): string {
  return String(Number(value.toPrecision(sigFigs)));
}

function formatLength(value: unknown): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "Default";
  const abs = Math.abs(value);
  if (abs >= 1) return `${trimPrecision(value, 3)} m`;
  if (abs >= 1e-3) return `${trimPrecision(value * 1e3)} mm`;
  if (abs >= 1e-6) return `${trimPrecision(value * 1e6)} µm`;
  if (abs >= 1e-9) return `${trimPrecision(value * 1e9)} nm`;
  if (abs === 0) return "0 m";
  return `${value.toExponential(2)} m`;
}

export interface MeshBuildParameterDiffProps {
  rows: readonly MeshPolicyDiffRow[];
}

const PARAM_LABELS: Record<string, string> = {
  adaptive_h_max: "Adaptive max size",
  adaptive_h_min: "Adaptive min size",
  airbox_curvature_factor: "Airbox curvature factor",
  airbox_growth_rate: "Airbox growth rate",
  airbox_hmax: "Airbox max element size (Hmax)",
  airbox_hmin: "Airbox min element size (Hmin)",
  airbox_narrow_region_resolution: "Airbox narrow-region resolution",
  algorithm_2d: "2D meshing algorithm",
  algorithm_3d: "3D meshing algorithm",
  boundary_layer_count: "Boundary layer count",
  boundary_layer_thickness: "Boundary layer thickness",
  calibrate_for: "Calibration preset",
  center: "Airbox center",
  corner_maximum_element_size: "Corner max size",
  curvature_factor: "Curvature factor",
  edge_maximum_element_size: "Edge max size",
  element_family: "Element family",
  exact_layer_count: "Exact layer count",
  growth_rate: "Growth rate",
  hmax: "Max element size (h_max)",
  hmin: "Min element size (h_min)",
  maximum_element_growth_rate: "Growth rate",
  maximum_element_size: "Max element size",
  mesh_strategy: "Mesh strategy",
  minimum_element_size: "Min element size",
  mode: "Airbox mode",
  narrow_region_resolution: "Narrow-region resolution",
  narrow_regions: "Elements across thickness",
  optimize: "Mesh optimizer",
  optimize_iterations: "Optimizer iterations",
  optimize_method: "Optimizer method",
  optimize_threshold: "Optimizer threshold",
  order: "Element order",
  padding: "Airbox padding",
  realization_policy: "Region realization",
  size: "Manual Airbox size",
  size_factor: "Size factor",
  size_fields: "Size fields",
  size_preset: "Size preset",
  smoothing_steps: "Smoothing steps",
  surface_sampling: "Surface sampling",
  sweep_direction: "Sweep direction",
  sweep_face_meshing: "Sweep face meshing",
  through_thickness_distribution: "Layer distribution",
  through_thickness_element_ratio: "Layer thickness ratio",
  through_thickness_elements: "Element layers / node planes",
  through_thickness_symmetric: "Symmetric layers",
  topology: "Requested topology",
  transition_distance: "Transition distance",
  transition_policy: "Transition policy",
};

const LENGTH_PARAMETERS = new Set([
  "maximum_element_size",
  "minimum_element_size",
  "hmax",
  "hmin",
  "airbox_hmax",
  "airbox_hmin",
  "bulk_hmax",
  "bulk_hmin",
  "adaptive_h_max",
  "adaptive_h_min",
  "padding",
  "size",
  "center",
  "interface_maximum_element_size",
  "interface_hmax",
  "interface_thickness",
  "edge_maximum_element_size",
  "edge_hmax",
  "edge_thickness",
  "edge_transition_distance",
  "corner_maximum_element_size",
  "corner_hmax",
  "corner_extent",
  "corner_transition_distance",
  "transition_distance",
  "boundary_layer_thickness",
  "thickness",
  "near_element_size",
  "far_element_size",
]);

const ENUM_VALUE_LABELS: Record<string, string> = {
  auto: "Auto",
  coarse: "Coarse",
  conformal: "Conformal",
  extra_coarse: "Extra coarse",
  extra_fine: "Extra fine",
  false: "Disabled",
  fine: "Fine",
  free_tetrahedral: "Free tetrahedral",
  geometric: "Geometric",
  manual: "Manual",
  micromagnetics_dynamics: "Micromagnetics dynamics",
  micromagnetics_relaxation: "Micromagnetics relaxation",
  normal: "Normal",
  prismatic: "Prismatic",
  project: "Projected",
  projected: "Projected",
  pure_hex: "Pure hex",
  pure_prism: "Pure prism",
  pyramid_to_tetrahedra: "Pyramid → tet",
  quad_dominant: "Quad dominant",
  structured: "Structured",
  swept_hex: "Swept hex (hex8)",
  swept_prism: "Layered prism",
  tetrahedral: "Tetrahedral",
  thin_film_tetrahedral: "Thin-film tetrahedral",
  true: "Enabled",
  uniform: "Uniform",
  unstructured: "Unstructured",
};

const IMPACT_LABELS: Record<string, string> = {
  airbox: "Airbox",
  backend: "Optimizer",
  cost: "Performance",
  general: "General",
  geometry: "Topology",
  optimizer: "Optimizer",
  order: "Order",
  quality: "Quality",
  region: "Region",
  resolution: "Resolution",
  topology: "Topology",
};

function humanizeParameterLabel(row: MeshPolicyDiffRow): string {
  const leaf = row.path.split(".").at(-1) ?? row.path;
  const mapped = PARAM_LABELS[row.path] ?? PARAM_LABELS[leaf];
  if (mapped) return mapped;
  const spaced = leaf.replace(/_/g, " ").trim();
  if (!spaced) return row.label;
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
}

function humanizeScope(row: MeshPolicyDiffRow): string {
  if (row.scopeLabel && row.scopeLabel.trim().length > 0) {
    return row.scopeLabel;
  }
  switch (row.scope) {
    case "shared-domain":
      return "Shared domain";
    case "airbox":
      return "Airbox";
    case "object":
      return "Object";
    case "region":
      return "Region";
  }
}

function humanizeImpact(impact: string): string {
  return IMPACT_LABELS[impact.toLowerCase()] ?? "General";
}

function formatEnumFallback(raw: string): string {
  const lower = raw.toLowerCase();
  const known = ENUM_VALUE_LABELS[lower];
  if (known) return known;
  if (/^[a-z0-9]+(_[a-z0-9]+)+$/.test(raw)) {
    const words = raw.split("_").join(" ");
    return words.charAt(0).toUpperCase() + words.slice(1);
  }
  return raw;
}

export function formatPolicyValue(path: string, value: string): string {
  const trimmed = value.trim();
  if (
    trimmed === "unset" ||
    trimmed === "null" ||
    trimmed === "MISSING" ||
    !trimmed
  ) {
    return "Default";
  }
  const parameter = path.split(".").at(-1);
  if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (Array.isArray(parsed)) {
        if (parsed.length === 0) return "None";
        if (
          parsed.every((entry) => typeof entry === "number" && Number.isFinite(entry))
        ) {
          const formatted = parsed.map((entry) =>
            parameter && LENGTH_PARAMETERS.has(parameter)
              ? formatLength(entry)
              : trimPrecision(entry),
          );
          return formatted.join(" × ");
        }
        if (
          parameter === "size_fields" ||
          parsed.every(
            (entry) => Boolean(entry) && typeof entry === "object" && !Array.isArray(entry),
          )
        ) {
          const kinds = parsed
            .map((entry) => {
              const rec = entry as Record<string, unknown>;
              const rawKind =
                typeof rec.kind === "string"
                  ? rec.kind
                  : typeof rec.type === "string"
                    ? rec.type
                    : null;
              if (!rawKind) return null;
              const label = formatEnumFallback(rawKind);
              return label.charAt(0).toUpperCase() + label.slice(1);
            })
            .filter((kind): kind is string => Boolean(kind));
          const uniqueKinds = [...new Set(kinds)];
          const noun = parsed.length === 1 ? "field" : "fields";
          return uniqueKinds.length > 0
            ? `${parsed.length} ${noun} (${uniqueKinds.join(", ")})`
            : `${parsed.length} ${noun}`;
        }
      }
    } catch {
      // Keep original string if not valid JSON numeric array.
    }
  }
  const num = Number(trimmed);
  if (Number.isFinite(num)) {
    if (parameter === "order") {
      if (num === 1) return "P1 (linear)";
      if (num === 2) return "P2 (quadratic)";
      return `P${num}`;
    }
    if (
      parameter === "through_thickness_elements" &&
      Number.isInteger(num) &&
      num > 0
    ) {
      return `${num} ${num === 1 ? "layer" : "layers"} / ${num + 1} node planes`;
    }
    if (parameter && LENGTH_PARAMETERS.has(parameter)) {
      return formatLength(num);
    }
    const isGrowth =
      parameter === "growth_rate" ||
      parameter === "airbox_growth_rate" ||
      parameter === "maximum_element_growth_rate" ||
      parameter === "boundary_layer_stretching";
    if (isGrowth) {
      return `${Number(num.toFixed(2))}×`;
    }
    if (parameter === "algorithm_2d") {
      if (num === 6) return "Frontal-Delaunay (6)";
      if (num === 1) return "MeshAdapt (1)";
      if (num === 2) return "Automatic (2)";
      if (num === 5) return "Delaunay (5)";
      if (num === 8) return "Frontal-Delaunay Quads (8)";
    }
    if (parameter === "algorithm_3d") {
      if (num === 1) return "Delaunay (1)";
      if (num === 4) return "Frontal (4)";
      if (num === 7) return "MMG3D (7)";
      if (num === 10) return "HXT (10)";
    }
    return trimPrecision(num);
  }
  return formatEnumFallback(trimmed);
}

export function MeshBuildParameterDiff({ rows }: MeshBuildParameterDiffProps) {
  if (rows.length === 0) {
    return (
      <section
        aria-label="Mesh parameter changes"
        className="fm-mesh-build-confirm__no-diff"
      >
        <CheckCircle2
          aria-hidden="true"
          className="shrink-0 text-[var(--fm-text-muted)]"
          size={14}
        />
        <span>
          No policy changes — rebuilding with the current configuration.
        </span>
      </section>
    );
  }

  return (
    <section
      aria-label="Mesh parameter changes"
      className="fm-mesh-build-confirm__section"
    >
      <div className="fm-mesh-build-confirm__section-header">
        <h3 className="fm-mesh-build-confirm__section-title">
          Parameter Changes
        </h3>
        <span className="fm-mesh-build-confirm__count-pill">
          {rows.length} {rows.length === 1 ? "change" : "changes"}
        </span>
      </div>
      <div
        aria-label="Mesh parameter changes table"
        className="fm-mesh-build-confirm__diff-wrap"
        role="region"
        tabIndex={0}
      >
        <table className="fm-mesh-build-confirm__diff-table">
          <thead>
            <tr>
              <th scope="col">Parameter</th>
              <th scope="col">Change</th>
              <th scope="col">Scope</th>
              <th scope="col">Impact</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => {
              const currentText = formatPolicyValue(row.path, row.currentValue);
              const nextText = formatPolicyValue(row.path, row.draftValue);
              const impactKey = row.impact.toLowerCase();
              const impactLabel = humanizeImpact(row.impact);
              return (
                <tr
                  data-state={row.state}
                  key={`${row.scope}:${row.scopeLabel ?? ""}:${row.path}`}
                >
                  <td
                    className="fm-mesh-build-confirm__td-param"
                    data-path={row.path}
                  >
                    {humanizeParameterLabel(row)}
                  </td>
                  <td className="fm-mesh-build-confirm__td-change">
                    <span className="fm-mesh-build-confirm__change-flow">
                      <span className="fm-mesh-build-confirm__val-current">
                        {currentText}
                      </span>
                      <ArrowRight
                        aria-hidden="true"
                        className="fm-mesh-build-confirm__val-arrow"
                        size={11}
                      />
                      <span className="fm-mesh-build-confirm__val-next">
                        {nextText}
                      </span>
                    </span>
                    {row.state === "realized-drift" &&
                    row.realizedValue !== "unset" ? (
                      <span className="fm-mesh-build-confirm__val-drift">
                        realized: {formatPolicyValue(row.path, row.realizedValue)}
                      </span>
                    ) : null}
                  </td>
                  <td className="fm-mesh-build-confirm__td-scope">
                    {humanizeScope(row)}
                  </td>
                  <td className="fm-mesh-build-confirm__td-impact">
                    <span
                      className="fm-mesh-build-confirm__impact-pill"
                      data-impact={impactKey}
                    >
                      {impactLabel}
                    </span>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </section>
  );
}
