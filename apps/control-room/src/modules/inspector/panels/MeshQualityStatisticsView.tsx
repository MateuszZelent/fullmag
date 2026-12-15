import {
  MetricHistogramChart,
  SizeDistributionChart,
  type MeshSizeDistributionHoverBin,
} from "./MeshQualityChart";

import type {
  MeshQualityHeatmapMetricId,
  MeshQualityHistogramBin,
  MeshQualityMetric,
  MeshSizeDistribution,
  MeshQualityStatistics,
  MeshWorstElement,
} from "@/shared/domain/mesh/qualityStatistics";
import type { MeshQualityRefinementState } from "@/shared/domain/mesh/meshQualityRefinement";
import { Button } from "@/shared/ui/Button";
import { keyedOccurrences } from "@/shared/utils/keyedOccurrences";

import {
  formatCount,
  formatLength,
  formatValue,
  MeshResourceEmpty,
} from "./MeshResourceView";

function metricSummary(metric: MeshQualityMetric): string {
  const parts = [
    `min ${formatValue(metric.min)}`,
    metric.p05 === null ? null : `p05 ${formatValue(metric.p05)}`,
    `mean ${formatValue(metric.mean)}`,
  ].filter(Boolean);
  return parts.join(" / ");
}

function formatPercent(value: number | null): string {
  return value === null ? "unknown" : `${(value * 100).toPrecision(3)}%`;
}

function formatCountPercent(count: number | null, total: number | null): string {
  if (count === null || total === null || total <= 0) return "unknown";
  return formatPercent(count / total);
}

function histogramTotal(histogram: MeshQualityHistogramBin[]): number | null {
  const total = histogram.reduce((sum, bin) => sum + bin.count, 0);
  return total > 0 ? total : null;
}

function estimateBelowThresholdCount(metric: MeshQualityMetric): number | null {
  const threshold = metric.threshold;
  if (threshold === null) return null;
  const count = metric.histogram.reduce((sum, bin) => {
    if (bin.lo === null || bin.hi === null) return sum;
    if (bin.hi <= threshold) return sum + bin.count;
    if (bin.lo >= threshold) return sum;
    const width = bin.hi - bin.lo;
    if (width <= 0) return sum;
    const overlap = (threshold - bin.lo) / width;
    return sum + Math.round(bin.count * Math.max(0, Math.min(1, overlap)));
  }, 0);
  return count > 0 ? count : null;
}

function metricTargetSplit(
  metric: MeshQualityMetric,
  elementCount: number | null,
): {
  belowCount: number | null;
  meetsCount: number | null;
  total: number | null;
} {
  const total = elementCount ?? histogramTotal(metric.histogram);
  const belowCount =
    metric.belowThresholdCount ?? estimateBelowThresholdCount(metric);
  const meetsCount =
    belowCount !== null && total !== null ? Math.max(total - belowCount, 0) : null;
  return { belowCount, meetsCount, total };
}

function belowThresholdSummary(
  metric: MeshQualityMetric,
  elementCount: number | null,
): string | null {
  if (
    metric.belowThresholdCount === null &&
    metric.threshold === null &&
    metric.belowThresholdFraction === null
  ) {
    return null;
  }
  return `Below target ${formatCount(metric.belowThresholdCount)} / ${formatCount(
    elementCount,
  )} below ${formatValue(metric.threshold)} (${formatPercent(
    metric.belowThresholdFraction,
  )})`;
}

function formatDistributionValue(
  distribution: MeshSizeDistribution,
  value: number | null,
): string {
  if (value === null) return "unknown";
  return distribution.id === "edge_length" || distribution.id === "tetra_size"
    ? formatLength(value)
    : formatValue(value);
}

function SizeDistributionCard({
  distribution,
  onHoverBin,
}: {
  distribution: MeshSizeDistribution;
  onHoverBin?: (bin: MeshSizeDistributionHoverBin | null) => void;
}) {
  const hasHistogram = distribution.histogram.length > 0;
  return (
    <section className="fm-mesh-size-distribution">
      <div className="fm-mesh-size-distribution__header">
        <h4>{distribution.label}</h4>
        <span>
          min {formatDistributionValue(distribution, distribution.min)} / mean{" "}
          {formatDistributionValue(distribution, distribution.mean)} / max{" "}
          {formatDistributionValue(distribution, distribution.max)}
        </span>
      </div>
      <dl className="fm-mesh-size-distribution__stats">
        <div>
          <dt>Std</dt>
          <dd>{formatDistributionValue(distribution, distribution.std)}</dd>
        </div>
        {distribution.ratio !== null ? (
          <div>
            <dt>Ratio</dt>
            <dd>{formatValue(distribution.ratio)}</dd>
          </div>
        ) : null}
      </dl>
      {hasHistogram ? (
        <>
          <SizeDistributionChart
            distribution={distribution}
            onHoverBin={onHoverBin}
          />
          <ul
            aria-label={`${distribution.label} histogram bins`}
            className="fm-mesh-size-distribution__bins"
          >
            {keyedOccurrences(distribution.histogram, (bin) => bin.label).map(({ item: bin, key }) => (
              <li key={key}>
                <span>{bin.label}</span>
                <strong>{formatCount(bin.count)}</strong>
              </li>
            ))}
          </ul>
        </>
      ) : (
        <p className="fm-mesh-size-distribution__empty">
          No size-bin histogram is published; showing scalar range only.
        </p>
      )}
    </section>
  );
}

export function MeshQualityStatisticsView({
  onHoverSizeDistributionBin,
  onRefineWorstElement,
  onSelectMetric,
  onSelectWorstElement,
  refinementState,
  statistics,
}: {
  onHoverSizeDistributionBin?: (
    bin: MeshSizeDistributionHoverBin | null,
  ) => void;
  onRefineWorstElement?: () => void;
  onSelectMetric?: (metric: MeshQualityHeatmapMetricId) => void;
  onSelectWorstElement?: (element: MeshWorstElement) => void;
  refinementState?: MeshQualityRefinementState;
  statistics: MeshQualityStatistics | null;
}) {
  if (!statistics) {
    return <MeshResourceEmpty label="No mesh quality statistics are available." />;
  }

  return (
    <div className="fm-mesh-quality-view">
      <dl className="fm-mesh-quality-summary">
        <div>
          <dt>Source</dt>
          <dd>{statistics.qualitySource ?? "unknown"}</dd>
        </div>
        <div>
          <dt>Elements</dt>
          <dd>{formatCount(statistics.elementCount)}</dd>
        </div>
        <div>
          <dt>Volume ratio</dt>
          <dd>{formatValue(statistics.volumeRatio)}</dd>
        </div>
        <div>
          <dt>Mean edge</dt>
          <dd>{formatValue(statistics.edgeLength?.mean)}</dd>
        </div>
      </dl>

      {statistics.metrics.length > 0 ? (
        <div className="fm-mesh-quality-metrics">
          {statistics.metrics.map((metric) => {
            const thresholdSummary = belowThresholdSummary(
              metric,
              statistics.elementCount,
            );
            const split = metricTargetSplit(metric, statistics.elementCount);
            return (
              <section className="fm-mesh-quality-metric" key={metric.id}>
                <div className="fm-mesh-quality-metric__header">
                  <h4>{metric.label}</h4>
                  <span>{metricSummary(metric)}</span>
                  {thresholdSummary ? (
                    <span className="fm-mesh-quality-metric__threshold">
                      {thresholdSummary}
                    </span>
                  ) : null}
                  {onSelectMetric && (metric.id === "gamma" || metric.id === "sicn") ? (
                    <Button
                      className="fm-mesh-quality-metric__action"
                      data-metric-id={metric.id}
                      onClick={() => onSelectMetric(metric.id as MeshQualityHeatmapMetricId)}
                      size="sm"
                      type="button"
                      variant="secondary"
                    >
                      Show heatmap
                    </Button>
                  ) : null}
                </div>
                {split.belowCount !== null || split.meetsCount !== null ? (
                  <div className="fm-mesh-quality-band-grid">
                    <div className="fm-mesh-quality-band" data-status="warning">
                      <span>Below target</span>
                      <strong>{formatCount(split.belowCount)}</strong>
                      <small>
                        {formatCountPercent(split.belowCount, split.total)}
                      </small>
                    </div>
                    <div className="fm-mesh-quality-band" data-status="ready">
                      <span>Meets target</span>
                      <strong>{formatCount(split.meetsCount)}</strong>
                      <small>
                        {formatCountPercent(split.meetsCount, split.total)}
                      </small>
                    </div>
                  </div>
                ) : null}
                <MetricHistogramChart metric={metric} />
              </section>
            );
          })}
        </div>
      ) : (
        <MeshResourceEmpty label="No SICN or gamma histograms are available." />
      )}

      {statistics.sizeDistributions.length > 0 ? (
        <section className="fm-mesh-size-distributions">
          <div className="fm-mesh-size-distributions__header">
            <h4>Element size distributions</h4>
            <span>Published tetra-size, edge-length, and volume bins from the mesh report.</span>
          </div>
          {statistics.sizeDistributions.map((distribution) => (
            <SizeDistributionCard
              distribution={distribution}
              key={distribution.id}
              onHoverBin={onHoverSizeDistributionBin}
            />
          ))}
        </section>
      ) : (
        <MeshResourceEmpty label="No element-size distributions are available." />
      )}

      {statistics.warnings.length > 0 ? (
        <ul className="fm-mesh-quality-warnings">
          {statistics.warnings.map((warning) => (
            <li key={warning}>{warning}</li>
          ))}
        </ul>
      ) : null}

      {refinementState ? (
        <section
          className="fm-mesh-quality-refinement"
          data-status={refinementState.status}
        >
          <div>
            <h4>Quality refinement</h4>
            <p>{refinementState.reason}</p>
          </div>
          {refinementState.plan && onRefineWorstElement ? (
            <Button
              className="fm-mesh-quality-refinement__action"
              data-element-index={refinementState.plan.elementIndex}
              onClick={onRefineWorstElement}
              size="sm"
              type="button"
              variant="secondary"
            >
              Refine worst region
            </Button>
          ) : null}
        </section>
      ) : null}

      <section className="fm-mesh-quality-worst">
        <h4>Worst elements</h4>
        {statistics.worstElements.length > 0 ? (
          <div className="fm-mesh-detail-list">
            {statistics.worstElements.map((element) => {
              const content = (
                <>
                  <strong>Element {element.elementIndex}</strong>
                  <span>{element.scopeLabel}</span>
                  <small>
                    gamma {formatValue(element.gamma)} / SICN {formatValue(element.sicn)} / volume{" "}
                    {formatValue(element.volume)}
                  </small>
                </>
              );
              const key = `${element.elementIndex}:${element.scopeLabel}`;
              return onSelectWorstElement ? (
                <Button
                  className="fm-mesh-detail-list__item h-auto w-full items-stretch justify-start"
                  data-element-index={element.elementIndex}
                  data-status="warning"
                  key={key}
                  onClick={() => onSelectWorstElement(element)}
                  type="button"
                  variant="ghost"
                >
                  {content}
                </Button>
              ) : (
                <div
                  className="fm-mesh-detail-list__item"
                  data-status="warning"
                  key={key}
                >
                  {content}
                </div>
              );
            })}
          </div>
        ) : (
          <MeshResourceEmpty label="No per-element worst list is available." />
        )}
      </section>
    </div>
  );
}
