export interface MeshQualityHistogramBin {
  count: number;
  fraction: number;
  label: string;
  lo: number | null;
  hi: number | null;
}

export type MeshQualityMetricId = "gamma" | "sicn" | "skewness" | "aspect_ratio";
export type MeshQualityHeatmapMetricId = "gamma" | "sicn";

export interface MeshQualityMetric {
  belowThresholdCount: number | null;
  belowThresholdFraction: number | null;
  histogram: MeshQualityHistogramBin[];
  id: MeshQualityMetricId;
  label: string;
  max: number | null;
  mean: number | null;
  min: number | null;
  p05: number | null;
  threshold: number | null;
}

export interface MeshWorstElement {
  centroid: [number, number, number] | null;
  elementIndex: number;
  gamma: number | null;
  scopeLabel: string;
  sicn: number | null;
  volume: number | null;
}

export interface MeshSizeDistribution {
  histogram: MeshQualityHistogramBin[];
  id: "edge_length" | "tetra_size" | "volume";
  label: string;
  max: number | null;
  mean: number | null;
  min: number | null;
  ratio: number | null;
  std: number | null;
}

export interface MeshQualityStatistics {
  /** Identity of the mesh used to rank the elements, if published with the ranking. */
  generationId?: string | null;
  edgeLength: {
    max: number | null;
    mean: number | null;
    min: number | null;
    std: number | null;
  } | null;
  elementCount: number | null;
  meshName: string | null;
  metrics: MeshQualityMetric[];
  qualitySource: string | null;
  sizeDistributions: MeshSizeDistribution[];
  volumeRatio: number | null;
  warnings: string[];
  worstElements: MeshWorstElement[];
  worstElementsByMetric: {
    gamma: MeshWorstElement[];
    sicn: MeshWorstElement[];
  };
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

interface CadSampleEstimate {
  samples: number;
  maximum: number;
  upperEstimate: number;
}

export interface MeshGeometryDiagnostics {
  order: 1 | 2;
  attempts: number | null;
  minDetJ: number | null;
  minRelativeDetJ: number | null;
  resolution: number | null;
  curve: CadSampleEstimate | null;
  surface: CadSampleEstimate | null;
  domains: Array<{
    marker: number;
    count: number;
    volumeM3: number | null;
    relativeDetJ: { min: number; p05: number; median: number } | null;
  }>;
}

function positive(value: unknown): number | null {
  const v = asNumber(value);
  return v !== null && v > 0 ? v : null;
}

function count(value: unknown): number | null {
  const v = positive(value);
  return v !== null && Number.isSafeInteger(v) ? v : null;
}

function sampledCad(value: unknown, resolution: number | null): CadSampleEstimate | null {
  const raw = asRecord(value);
  const samples = count(raw?.samples);
  const maximum = asNumber(raw?.maximum_m);
  const upperEstimate = asNumber(raw?.upper_estimate_m);
  if (!samples || maximum === null || maximum < 0 || upperEstimate === null ||
      upperEstimate < maximum || resolution === null) return null;
  const expected = maximum + resolution;
  if (!Number.isFinite(expected) ||
      Math.abs(upperEstimate - expected) > 8 * Number.EPSILON * expected) return null;
  return { samples, maximum, upperEstimate };
}

function domainCounts(stats: Record<string, unknown>, order: 1 | 2): MeshGeometryDiagnostics["domains"] {
  const total = count(asRecord(stats.global)?.element_count);
  if (!total || !Array.isArray(stats.scopes)) return [];
  const domains: MeshGeometryDiagnostics["domains"] = [];
  const markers = new Set<number>();
  let sum = 0;
  for (const raw of stats.scopes) {
    const scope = asRecord(raw);
    if (scope?.marker == null) continue;
    const marker = asNumber(scope.marker);
    const cells = count(scope.element_count);
    if (marker === null || !Number.isSafeInteger(marker) || marker < 0 || marker > 0xffffffff ||
        markers.has(marker) || !cells) return [];
    markers.add(marker);
    const volume = asRecord(scope.volume);
    const definition = order === 2
      ? "quadratic_tet10_jacobian_integral"
      : "absolute_canonical_tetrahedral_decomposition";
    const volumeM3 = volume?.unit === "m^3" && volume.definition === definition
      ? positive(volume.total)
      : null;
    domains.push({ marker, count: cells, volumeM3, relativeDetJ: null });
    sum += cells;
  }
  return sum === total ? domains : [];
}

function withTet10Bounds(
  domains: MeshGeometryDiagnostics["domains"], report: Record<string, unknown>,
): MeshGeometryDiagnostics["domains"] {
  const rows = asRecord(report.relative_det_j_by_marker);
  const globalMin = positive(report.min_relative_det_j);
  if (!rows || !globalMin || !positive(report.min_det_j_m3) ||
      Object.keys(rows).length !== domains.length) return domains;

  // Return the unmodified counts on any inconsistency. Partial sets would
  // make a domain comparison look complete after reclassification.
  const result: MeshGeometryDiagnostics["domains"] = [];
  let minimum = Infinity;
  for (const domain of domains) {
    const row = asRecord(rows[String(domain.marker)]);
    if (!row || row.element_count !== domain.count) return domains;
    const min = positive(row.min);
    const p05 = positive(row.p05);
    const median = positive(row.median);
    if (!min || !p05 || !median || min > p05 || p05 > median) return domains;
    minimum = Math.min(minimum, min);
    result.push({ ...domain, relativeDetJ: { min, p05, median } });
  }
  return minimum === globalMin ? result : domains;
}

/** The mesh generation owns both the diagnostics and the domain counts. */
export function normalizeMeshGeometryDiagnostics(
  value: unknown, generation: string | null,
): MeshGeometryDiagnostics | null {
  const stats = asRecord(value);
  const report = asRecord(stats?.geometry_diagnostics);
  if (!generation || !stats || stats.generation_id !== generation ||
      report?.schema_version !== "mesh_geometry_diagnostics.v1") return null;
  const order = report.resolved_order;
  if (order !== 1 && order !== 2) return null;
  const domains = domainCounts(stats, order);
  const rawResolution = asNumber(report.resolution_m);
  const resolution = order === 2 && rawResolution !== null && rawResolution >= 0
    ? rawResolution : null;
  return {
    order, attempts: count(report.attempt_count), resolution,
    minDetJ: positive(report.min_det_j_m3),
    minRelativeDetJ: positive(report.min_relative_det_j),
    curve: sampledCad(report.curve, resolution),
    surface: sampledCad(report.surface, resolution),
    domains: order === 2 ? withTet10Bounds(domains, report) : domains,
  };
}

function asVector3(value: unknown): [number, number, number] | null {
  if (!Array.isArray(value) || value.length < 3) return null;
  const x = asNumber(value[0]);
  const y = asNumber(value[1]);
  const z = asNumber(value[2]);
  return x === null || y === null || z === null ? null : [x, y, z];
}

function metricLabel(id: MeshQualityMetricId): string {
  switch (id) {
    case "sicn":
      return "SICN";
    case "gamma":
      return "Gamma (γ)";
    case "skewness":
      return "Skewness";
    case "aspect_ratio":
      return "Aspect Ratio";
  }
}

function formatBinNumber(value: number): string {
  const abs = Math.abs(value);
  if (abs > 0 && (abs < 1e-3 || abs >= 1e4)) {
    return value.toExponential(2);
  }
  return value.toFixed(3);
}

function formatBinLabel(lo: number | null, hi: number | null): string {
  if (lo === null || hi === null) return "unbounded";
  return `${formatBinNumber(lo)} to ${formatBinNumber(hi)}`;
}

function normalizeHistogram(
  value: unknown,
  fallbackLo: number,
  fallbackHi: number,
): MeshQualityHistogramBin[] {
  if (!Array.isArray(value)) return [];

  const rawBins: Omit<MeshQualityHistogramBin, "fraction">[] = [];
  value.forEach((entry, index) => {
    const record = asRecord(entry);
    if (record) {
      const lo = asNumber(record.lo);
      const hi = asNumber(record.hi);
      rawBins.push({
        count: asNumber(record.count) ?? 0,
        hi,
        label: formatBinLabel(lo, hi),
        lo,
      });
      return;
    }

    const count = asNumber(entry);
    if (count !== null) {
      const width = (fallbackHi - fallbackLo) / value.length;
      const lo = fallbackLo + width * index;
      const hi = fallbackLo + width * (index + 1);
      rawBins.push({
        count,
        hi,
        label: formatBinLabel(lo, hi),
        lo,
      });
    }
  });

  const maxCount = Math.max(...rawBins.map((bin) => bin.count), 0);
  return rawBins.map((bin) => ({
    ...bin,
    fraction: maxCount > 0 ? bin.count / maxCount : 0,
  }));
}

function normalizeMetric(
  id: MeshQualityMetricId,
  value: unknown,
): MeshQualityMetric | null {
  const record = asRecord(value);
  if (!record) return null;
  const maxVal = asNumber(record.max);
  const fallbackLo = id === "sicn" ? -1 : id === "aspect_ratio" ? 1 : 0;
  const fallbackHi = id === "aspect_ratio" ? Math.max(maxVal ?? 10, 1.01) : 1;
  const histogram = normalizeHistogram(record.histogram, fallbackLo, fallbackHi);
  const hasMetric =
    histogram.length > 0 ||
    asNumber(record.min) !== null ||
    asNumber(record.mean) !== null ||
    maxVal !== null ||
    asNumber(record.p05) !== null;
  if (!hasMetric) return null;
  return {
    belowThresholdCount:
      asNumber(record.below_threshold_count) ??
      asNumber(record.above_threshold_count),
    belowThresholdFraction:
      asNumber(record.below_threshold_fraction) ??
      asNumber(record.above_threshold_fraction),
    histogram,
    id,
    label: metricLabel(id),
    max: maxVal,
    mean: asNumber(record.mean),
    min: asNumber(record.min),
    p05: asNumber(record.p05),
    threshold: asNumber(record.threshold),
  };
}

function normalizeSizeDistribution(
  id: MeshSizeDistribution["id"],
  label: string,
  value: unknown,
): MeshSizeDistribution | null {
  const record = asRecord(value);
  if (!record) return null;
  const min = asNumber(record.min);
  const max = asNumber(record.max);
  const histogram = normalizeHistogram(record.histogram, min ?? 0, max ?? 1);
  const mean = asNumber(record.mean);
  const std = asNumber(record.std);
  const ratio = asNumber(record.ratio);
  const hasDistribution =
    histogram.length > 0 ||
    min !== null ||
    mean !== null ||
    max !== null ||
    std !== null ||
    ratio !== null;
  if (!hasDistribution) return null;
  return {
    histogram,
    id,
    label,
    max,
    mean,
    min,
    ratio,
    std,
  };
}

function normalizeWorstElements(value: unknown): MeshWorstElement[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry) => {
    const record = asRecord(entry);
    const elementIndex = asNumber(record?.element_index);
    if (record === null || elementIndex === null) return [];
    return [
      {
        centroid: asVector3(record.centroid),
        elementIndex,
        gamma: asNumber(record.gamma),
        scopeLabel: asString(record.scope_label) ?? "Shared domain",
        sicn: asNumber(record.sicn),
        volume: asNumber(record.volume),
      },
    ];
  });
}

export function normalizeMeshQualityStatistics(
  value: unknown,
): MeshQualityStatistics | null {
  const record = asRecord(value);
  if (!record) return null;
  const global = asRecord(record.global) ?? asRecord(record.global_scope);
  if (!global) return null;

  const metrics = [
    normalizeMetric("sicn", global.sicn),
    normalizeMetric("gamma", global.gamma),
    normalizeMetric("skewness", global.skewness),
    normalizeMetric("aspect_ratio", global.aspect_ratio),
  ].filter((metric): metric is MeshQualityMetric => metric !== null);
  // A geometry-order flag alone does not establish how an archived
  // report integrated its volumes. Only the metric definition does.
  const integrated = asRecord(global.volume)?.definition === "quadratic_tet10_jacobian_integral";
  const legacyCurved = !integrated && asRecord(record.geometry_diagnostics)?.resolved_order === 2;
  const chords = asRecord(global.edge_length)?.definition === "corner_chords_per_cell" || legacyCurved;
  const edgeLengthDistribution = normalizeSizeDistribution(
    "edge_length",
    chords ? "Edge chord length" : "Edge length",
    global.edge_length,
  );
  const tetraSizeDistribution = normalizeSizeDistribution(
    "tetra_size",
    integrated ? "Volume-equivalent size" : legacyCurved ? "Corner tetra size" : "Tetra size",
    global.characteristic_size,
  );
  const volumeDistribution = normalizeSizeDistribution(
    "volume",
    integrated ? "Tet10 volume" : legacyCurved ? "Corner tetra volume" : "Element volume",
    global.volume,
  );
  const warnings = Array.isArray(global.warnings)
    ? global.warnings.flatMap((warning) => {
        const text = asString(warning);
        return text ? [text] : [];
      })
    : [];

  return {
    edgeLength: asRecord(global.edge_length)
      ? {
          max: asNumber(asRecord(global.edge_length)?.max),
          mean: asNumber(asRecord(global.edge_length)?.mean),
          min: asNumber(asRecord(global.edge_length)?.min),
          std: asNumber(asRecord(global.edge_length)?.std),
        }
      : null,
    elementCount: asNumber(global.element_count),
    generationId: asString(record.generation_id),
    meshName: asString(record.mesh_name),
    metrics,
    qualitySource: asString(record.quality_source),
    sizeDistributions: [
      tetraSizeDistribution,
      edgeLengthDistribution,
      volumeDistribution,
    ].filter(
      (distribution): distribution is MeshSizeDistribution =>
        distribution !== null,
    ),
    volumeRatio: asNumber(asRecord(global.volume)?.ratio),
    warnings,
    worstElements: normalizeWorstElements(record.worst_elements),
    worstElementsByMetric: {
      gamma: normalizeWorstElements(
        asRecord(record.worst_elements_by_metric)?.gamma,
      ),
      sicn: normalizeWorstElements(
        asRecord(record.worst_elements_by_metric)?.sicn,
      ),
    },
  };
}
