"use client";

import {
  AlertTriangle,
  Check,
  Copy,
  Cpu,
  Gpu,
  Layers,
  Pause,
  Play,
  RotateCcw,
  Square,
  X,
} from "lucide-react";
import { useState } from "react";

import type {
  MicroLabPoolControlAction,
  MicroLabPoolDetail,
  MicroLabPoolShardStatus,
  MicroLabPoolSummary,
} from "@/kernel/api/apiTypes";
import { Badge, type BadgeProps } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";

import { formatDurationMs } from "./microLabActivity";

function poolBadgeVariant(status: MicroLabPoolSummary["status"]): NonNullable<BadgeProps["variant"]> {
  switch (status) {
    case "running":
      return "success";
    case "provisioning":
      return "accent";
    case "paused":
      return "warning";
    case "failed":
      return "danger";
    case "completed":
      return "secondary";
    case "cancelled":
      return "default";
  }
}

export interface MicroLabSelectedPoolShard {
  readonly pool: MicroLabPoolDetail;
  readonly shard: MicroLabPoolShardStatus;
}

export interface MicroLabPoolMonitorProps {
  readonly pools: readonly MicroLabPoolSummary[];
  readonly poolDetails: Readonly<Record<string, MicroLabPoolDetail>>;
  readonly selectedShardKey: string | null;
  readonly onSelectShard: (selection: MicroLabSelectedPoolShard | null) => void;
  readonly onControlPool: (poolId: string, action: MicroLabPoolControlAction) => Promise<unknown>;
  readonly onRetryPool?: (poolId: string) => Promise<unknown>;
  readonly retryingPoolId?: string | null;
  readonly onRequestCancelPool: (pool: MicroLabPoolSummary) => void;
}

export function MicroLabPoolMonitor({
  pools,
  poolDetails,
  selectedShardKey,
  onSelectShard,
  onControlPool,
  onRetryPool,
  retryingPoolId,
  onRequestCancelPool,
}: MicroLabPoolMonitorProps) {
  if (pools.length === 0) return null;

  return (
    <section aria-label="Parallel headless sweep pools" className="fm-ml-pools">
      <div className="fm-ml-pools__head">
        <h2 className="fm-ml-pools__title">
          <Layers aria-hidden="true" size={14} />
          Parallel Headless Sweep Pools
          <span className="fm-ml-tab-count">{pools.length}</span>
        </h2>
      </div>

      <div className="fm-ml-pools__list">
        {pools.map((summary) => {
          const detail = poolDetails[summary.pool_id];
          const isTerminal =
            summary.status === "completed" ||
            summary.status === "failed" ||
            summary.status === "cancelled";
          const pct =
            summary.total_tasks > 0
              ? Math.round((summary.completed_tasks / summary.total_tasks) * 100)
              : 0;

          return (
            <article
              className="fm-ml-pool-card"
              data-pool-status={summary.status}
              key={summary.pool_id}
            >
              <div className="fm-ml-pool-card__top">
                <div className="fm-ml-pool-card__title-group">
                  <div className="fm-ml-pool-card__title-row">
                    <strong>{summary.name}</strong>
                    <Badge variant={poolBadgeVariant(summary.status)}>
                      {summary.status}
                    </Badge>
                    <span
                      className="fm-ml-partition-tag"
                      data-gpu={summary.partition === "proxima" || undefined}
                    >
                      {summary.requested_device === "gpu" ? (
                        <Gpu aria-hidden="true" size={11} />
                      ) : (
                        <Cpu aria-hidden="true" size={11} />
                      )}{" "}
                      {summary.partition} · {summary.requested_device}
                    </span>
                  </div>
                  <div className="fm-ml-pool-card__meta">
                    <span>
                      <strong>{summary.completed_tasks}</strong> / {summary.total_tasks} shards completed
                    </span>
                    <span>· {summary.max_workers} parallel workers</span>
                    {summary.queued_tasks > 0 && <span>· {summary.queued_tasks} queued</span>}
                    {summary.running_tasks > 0 && <span>· {summary.running_tasks} running</span>}
                    {summary.failed_tasks > 0 && (
                      <span className="fm-ml-pool-card__failed-count">
                        · {summary.failed_tasks} failed
                      </span>
                    )}
                  </div>
                </div>

                {(!isTerminal || (summary.failed_tasks > 0 && Boolean(onRetryPool))) && (
                  <div className="fm-ml-pool-card__actions">
                    {summary.failed_tasks > 0 && onRetryPool && (
                      <Button
                        aria-label={`Retry failed shards in ${summary.name}`}
                        disabled={!isTerminal || retryingPoolId === summary.pool_id}
                        onClick={() => void onRetryPool(summary.pool_id)}
                        size="sm"
                        type="button"
                        variant="secondary"
                      >
                        <RotateCcw aria-hidden="true" data-icon="inline-start" size={12} />
                        {retryingPoolId === summary.pool_id
                          ? "Retrying…"
                          : "Retry failed shards"}
                      </Button>
                    )}
                    {!isTerminal && (
                      <>
                        {summary.status === "paused" ? (
                          <Button
                            onClick={() => void onControlPool(summary.pool_id, "resume")}
                            size="sm"
                            type="button"
                            variant="secondary"
                          >
                            <Play aria-hidden="true" data-icon="inline-start" size={12} />
                            Resume pool
                          </Button>
                        ) : (
                          <Button
                            onClick={() => void onControlPool(summary.pool_id, "pause")}
                            size="sm"
                            type="button"
                            variant="ghost"
                          >
                            <Pause aria-hidden="true" data-icon="inline-start" size={12} />
                            Pause pool
                          </Button>
                        )}
                        <Button
                          aria-label={`Cancel pool ${summary.name}`}
                          onClick={() => onRequestCancelPool(summary)}
                          size="sm"
                          type="button"
                          variant="ghost"
                        >
                          <Square aria-hidden="true" data-icon="inline-start" size={12} />
                          Cancel pool
                        </Button>
                      </>
                    )}
                  </div>
                )}
              </div>

              <div className="fm-ml-pool-card__progress-row">
                {detail && detail.shards.length === summary.total_tasks && summary.total_tasks > 0 && summary.total_tasks <= 64 && (
                  <div aria-hidden="true" className="fm-ml-shard-track">
                    {detail.shards.map((shard) => (
                      <span key={shard.shard_id} data-status={shard.status} title={`${shard.label} · ${shard.status}`} />
                    ))}
                  </div>
                )}
                <progress
                  aria-label={`${summary.name} shard completion`}
                  max={Math.max(1, summary.total_tasks)}
                  value={summary.completed_tasks}
                />
                <span className="fm-ml-mono">{pct}%</span>
              </div>

              {detail && detail.workers.length > 0 && (
                <div aria-label="Worker slots" className="fm-ml-pool-workers" role="list">
                  {detail.workers.map((w) => (
                    <span
                      className="fm-ml-worker-pill"
                      data-status={w.status}
                      key={w.slot}
                      role="listitem"
                    >
                      Slot #{w.slot + 1}
                      {w.task_id ? ` · #${w.task_id}` : ""} · {w.status}
                      {w.current_shard_id ? ` (${w.current_shard_id})` : ""}
                    </span>
                  ))}
                </div>
              )}

              {detail && detail.shards.length > 0 && (
                <details className="fm-ml-log-details" open={summary.failed_tasks > 0}>
                  <summary>
                    Inspect shards ({detail.shards.length})
                    {summary.failed_tasks > 0
                      ? ` · ${summary.failed_tasks} with exceptions (click to inspect)`
                      : ""}
                  </summary>
                  <div className="fm-ml-log-details__body fm-ml-shard-grid">
                    {detail.shards.map((shard) => {
                      const key = `${detail.pool_id}:${shard.shard_id}`;
                      const selected = selectedShardKey === key;
                      return (
                        <button
                          aria-pressed={selected}
                          className="fm-ml-shard-chip"
                          data-selected={selected || undefined}
                          data-status={shard.status}
                          key={shard.shard_id}
                          onClick={() =>
                            onSelectShard(
                              selected ? null : { pool: detail, shard },
                            )
                          }
                          type="button"
                        >
                          <span className="fm-ml-shard-chip__label">{shard.label}</span>
                          <span className="fm-ml-mono">{shard.status}</span>
                        </button>
                      );
                    })}
                  </div>
                </details>
              )}
            </article>
          );
        })}
      </div>
    </section>
  );
}

export function MicroLabPoolShardInspector({
  selection,
  onClose,
}: {
  readonly selection: MicroLabSelectedPoolShard;
  readonly onClose: () => void;
}) {
  const { pool, shard } = selection;
  const [copied, setCopied] = useState(false);

  async function copyShardReport() {
    const text = [
      `Pool: ${pool.name} (${pool.pool_id})`,
      `Shard: ${shard.label} (${shard.shard_id})`,
      `Status: ${shard.status} · Attempts: ${shard.attempts}`,
      `Requested Device: ${pool.requested_device} · Partition: ${pool.partition}`,
      shard.resolved_execution
        ? `Resolved Execution: ${JSON.stringify(shard.resolved_execution)}`
        : null,
      shard.error_summary ? `Error Summary: ${shard.error_summary}` : null,
      shard.error_details ? `\n--- Traceback ---\n${shard.error_details}` : null,
    ]
      .filter(Boolean)
      .join("\n");
    try {
      await navigator.clipboard?.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2_000);
    } catch {
      // Ignore clipboard failures in restricted test environments.
    }
  }

  return (
    <aside
      aria-label={`Shard inspector for ${shard.label}`}
      className="fm-ml-inspector"
    >
      <div className="fm-inspector !bg-transparent" data-domain="study" data-slot="inspector-root">
        <div className="fm-inspector__header" data-slot="inspector-header">
          <div className="fm-inspector__path-bar" data-slot="inspector-path-bar">
            <span className="fm-inspector__breadcrumb">
              {pool.name} / {shard.shard_id}
            </span>
            <div className="fm-inspector__path-actions">
              <Button
                aria-label="Close shard inspector"
                onClick={onClose}
                size="icon"
                type="button"
                variant="ghost"
              >
                <X aria-hidden="true" size={14} />
              </Button>
            </div>
          </div>

          <div className="fm-inspector__identity" data-slot="inspector-identity">
            <span aria-hidden="true" className="fm-inspector__identity-icon">
              <Layers size={15} />
            </span>
            <div className="fm-inspector__identity-copy">
              <h2 className="fm-inspector__title">{shard.label}</h2>
              <div className="fm-inspector__subtitle">
                <span>
                  {pool.partition} · requested {pool.requested_device}
                </span>
              </div>
            </div>
            <span
              className="fm-inspector-state-pill"
              data-slot="inspector-state-pill"
              data-tone={
                shard.status === "failed"
                  ? "err"
                  : shard.status === "completed"
                    ? "ok"
                    : "info"
              }
            >
              <span aria-hidden="true" className="fm-inspector-state-pill__dot" />
              <span>{shard.status}</span>
            </span>
          </div>
        </div>

        <div className="fm-inspector__scroll fm-ml-inspector__scroll" data-slot="inspector-scroll">
          {shard.status === "failed" && (
            <div className="fm-ml-inspector__failure-banner" role="alert">
              <AlertTriangle aria-hidden="true" size={15} />
              <div>
                <strong>{shard.error_summary ?? "Shard execution failed"}</strong>
              </div>
            </div>
          )}

          <div className="fm-ml-inspector__section">
            <h3 className="fm-ml-inspector__section-title">Shard Provenance</h3>
            <dl className="fm-ml-kv-list">
              <div>
                <dt>Worker task</dt>
                <dd>{shard.worker_task_id ? `#${shard.worker_task_id}` : "Unassigned"}</dd>
              </div>
              <div>
                <dt>Attempts</dt>
                <dd>{shard.attempts}</dd>
              </div>
              <div>
                <dt>Elapsed</dt>
                <dd>{formatDurationMs(shard.elapsed_ms ?? null)}</dd>
              </div>
              {shard.resolved_execution != null && (
                <div>
                  <dt>Resolved lane</dt>
                  <dd className="fm-ml-mono">{JSON.stringify(shard.resolved_execution)}</dd>
                </div>
              )}
            </dl>
          </div>

          {(shard.error_details || shard.error_summary) && (
            <div className="fm-ml-inspector__section">
              <div className="fm-ml-inspector__section-head">
                <h3 className="fm-ml-inspector__section-title">Shard Exception &amp; Traceback</h3>
                <Button onClick={() => void copyShardReport()} size="sm" type="button" variant="ghost">
                  {copied ? <Check aria-hidden="true" size={13} /> : <Copy aria-hidden="true" size={13} />}
                  {copied ? "Copied" : "Copy"}
                </Button>
              </div>
              <pre className="fm-ml-log-well">
                <code>{shard.error_details ?? shard.error_summary}</code>
              </pre>
            </div>
          )}

          {shard.output_files.length > 0 && (
            <div className="fm-ml-inspector__section">
              <h3 className="fm-ml-inspector__section-title">
                Collected Result Artifacts ({shard.output_files.length})
              </h3>
              <ul className="fm-ml-file-list">
                {shard.output_files.map((f) => (
                  <li className="fm-ml-file-list__item" key={f.path}>
                    <span className="fm-ml-mono" title={f.sha256 ? `SHA-256: ${f.sha256}` : f.path}>
                      {f.path}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      </div>
    </aside>
  );
}
