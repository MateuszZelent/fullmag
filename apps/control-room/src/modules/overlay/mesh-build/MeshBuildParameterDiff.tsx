import type { MeshPolicyDiffRow } from "@/shared/domain/mesh/meshPolicyDiff";

function formatLength(value: unknown): string {
  if (typeof value !== "number" || !Number.isFinite(value)) return "unset";
  const abs = Math.abs(value);
  if (abs >= 1e-3) return `${(value * 1e3).toPrecision(4)} mm`;
  if (abs >= 1e-6) return `${(value * 1e6).toPrecision(4)} um`;
  if (abs >= 1e-9) return `${(value * 1e9).toPrecision(4)} nm`;
  return `${value.toExponential(3)} m`;
}

export interface MeshBuildParameterDiffProps {
  rows: readonly MeshPolicyDiffRow[];
}

const PARAM_LABELS: Record<string, string> = {
  maximum_element_size: "Max element size",
  minimum_element_size: "Min element size",
  maximum_element_growth_rate: "Growth rate",
  curvature_factor: "Curvature factor",
  mesh_strategy: "Mesh strategy",
  topology: "Requested topology",
  exact_layer_count: "Exact layer count",
  transition_policy: "Transition policy",
  element_family: "Element family",
  algorithm_2d: "Algorithm 2D",
  algorithm_3d: "Algorithm 3D",
  smoothing_steps: "Smoothing steps",
  order: "Order",
  edge_maximum_element_size: "Edge max size",
  corner_maximum_element_size: "Corner max size",
  transition_distance: "Transition distance",
  boundary_layer_count: "Boundary layer count",
  through_thickness_elements: "Element layers / node planes",
  size_preset: "Size preset",
  size_factor: "Size factor",
  airbox_hmax: "Max element size (Hmax)",
  airbox_hmin: "Min element size (Hmin)",
  hmax: "Max element size (h_max)",
  hmin: "Min element size (h_min)",
  padding: "Airbox padding",
  size: "Manual Airbox size",
  mode: "Airbox mode",
};

const LENGTH_PARAMETERS = new Set([
  "maximum_element_size", "minimum_element_size", "hmax", "hmin",
  "airbox_hmax", "airbox_hmin", "bulk_hmax", "bulk_hmin",
  "adaptive_h_max", "adaptive_h_min", "padding",
  "interface_maximum_element_size", "interface_hmax", "interface_thickness",
  "edge_maximum_element_size", "edge_hmax", "edge_thickness", "edge_transition_distance",
  "corner_maximum_element_size", "corner_hmax", "corner_extent", "corner_transition_distance",
  "transition_distance", "boundary_layer_thickness", "thickness",
  "near_element_size", "far_element_size",
]);

function humanizeParameterLabel(row: MeshPolicyDiffRow): string {
  const mapped = PARAM_LABELS[row.path] ?? PARAM_LABELS[row.path.split(".").at(-1) ?? ""];
  if (mapped) return mapped;
  const leaf = row.path.split(".").at(-1) ?? row.path;
  return leaf.replace(/_/g, " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function formatPolicyValue(path: string, value: string): string {
  const trimmed = value.trim();
  if (trimmed === "unset" || trimmed === "null" || trimmed === "MISSING" || !trimmed) return "unset";
  const parameter = path.split(".").at(-1);
  if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (Array.isArray(parsed) && parsed.every((entry) => typeof entry === "number" && Number.isFinite(entry))) {
        const formatted = parsed.map((entry) =>
          parameter && LENGTH_PARAMETERS.has(parameter)
            ? formatLength(entry)
            : Number(entry.toPrecision(4)).toString(),
        );
        return `[${formatted.join(", ")}]`;
      }
    } catch {
      // Keep original string if not valid JSON numeric array.
    }
  }
  const num = Number(trimmed);
  if (Number.isFinite(num)) {
    if (parameter === "through_thickness_elements" && Number.isInteger(num) && num > 0) {
      return `${num} ${num === 1 ? "layer" : "layers"} / ${num + 1} node planes`;
    }
    if (parameter && LENGTH_PARAMETERS.has(parameter)) {
      return formatLength(num);
    }
    const isGrowth = parameter === "growth_rate" || parameter === "maximum_element_growth_rate" ||
      parameter === "resolved_growth_rate" || parameter === "boundary_layer_stretching";
    if (isGrowth) {
      return `${num.toFixed(2)}x`;
    }
    if (parameter === "algorithm_2d" || parameter === "algorithm_3d") {
      if (parameter === "algorithm_2d") {
        if (num === 6) return "Frontal-Delaunay (6)";
        if (num === 1) return "MeshAdapt (1)";
        if (num === 2) return "Automatic (2)";
        if (num === 5) return "Delaunay (5)";
        if (num === 8) return "Frontal-Delaunay for Quads (8)";
      }
      if (parameter === "algorithm_3d") {
        if (num === 1) return "Delaunay (1)";
        if (num === 4) return "Frontal (4)";
        if (num === 7) return "MMG3D (7)";
        if (num === 9) return "HXT (9)";
      }
    }
  }
  return value;
}

export function MeshBuildParameterDiff({ rows }: MeshBuildParameterDiffProps) {
  if (rows.length === 0) {
    return (
      <section className="fm-mesh-build-confirm__section" aria-label="Mesh parameter changes">
        <h3 className="fm-mesh-build-confirm__section-title">Parameter Changes</h3>
        <p className="fm-mesh-build-confirm__empty">No pending policy changes.</p>
      </section>
    );
  }

  return (
    <section className="fm-mesh-build-confirm__section" aria-label="Mesh parameter changes">
      <h3 className="fm-mesh-build-confirm__section-title">Parameter Changes</h3>
      <table className="fm-mesh-build-confirm__diff">
        <thead>
          <tr className="fm-mesh-build-confirm__diff-row fm-mesh-build-confirm__diff-row--header">
            <th scope="col">Scope</th>
            <th scope="col">Parameter</th>
            <th scope="col">Current</th>
            <th scope="col">New</th>
            <th scope="col">Last realized</th>
            <th scope="col">Impact</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr
              className="fm-mesh-build-confirm__diff-row"
              data-state={row.state}
              key={`${row.scope}:${row.path}`}
            >
              <td className="fm-mesh-build-confirm__cell fm-mesh-build-confirm__cell--scope">
                {row.scope === "shared-domain" ? "Shared domain" : row.scope}
              </td>
              <td
                className="fm-mesh-build-confirm__cell fm-mesh-build-confirm__cell--label font-bold"
                data-path={row.path}
              >
                {humanizeParameterLabel(row)}
              </td>
              <td className="fm-mesh-build-confirm__cell fm-mesh-build-confirm__cell--current">
                {formatPolicyValue(row.path, row.currentValue)}
              </td>
              <td className="fm-mesh-build-confirm__cell fm-mesh-build-confirm__cell--draft font-bold">
                {formatPolicyValue(row.path, row.draftValue)}
              </td>
              <td className="fm-mesh-build-confirm__cell fm-mesh-build-confirm__cell--realized">
                {formatPolicyValue(row.path, row.realizedValue)}
              </td>
              <td className="fm-mesh-build-confirm__cell fm-mesh-build-confirm__cell--impact">
                {row.impact}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
