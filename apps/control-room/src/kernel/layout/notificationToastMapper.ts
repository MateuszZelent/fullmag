import type { ToastOptions } from "@/shared/ui/toastStore";

import {
  DATA_FIELD_META_PATH,
  DATA_FIELD_VECTOR_PATH,
} from "../api/apiPaths";
import type { KernelEventMap } from "../events/eventTypes";

const SUMMARY_LIMIT = 140;

export function mapMeshTopologyRenderedToToast(
  payload: KernelEventMap["mesh:topology-rendered"],
): ToastOptions {
  const id = `mesh-rendered:${payload.rendererId}:${payload.meshRevision}`;
  return {
    id,
    dedupeKey: id,
    source: "mesh",
    variant: "success",
    title: "Mesh built",
    description: `Mesh rev ${payload.meshRevision}; viewport updated by ${payload.rendererId}.`,
  };
}

export function mapResourceLoadFailedToToast(
  payload: KernelEventMap["resource:load-failed"],
): ToastOptions {
  const fieldContext = resolveFieldResourceContext(payload.resourceKey);
  const status = payload.status === null ? "unknown" : String(payload.status);
  const log = `resource:load-failed ${payload.source}`;
  const detailPrefix = fieldContext
    ? `Quantity ${fieldContext.quantityId}; ${fieldContext.operation}.`
    : "Runtime resource request failed.";
  const title = fieldContext ? "Quantity data unavailable" : "Resource load failed";
  const description = `${detailPrefix} ${summarizeFailureCause(payload.cause)}`;

  return {
    dedupeKey: `resource:error:${title}:${description}`,
    source: "resource",
    variant: "error",
    title,
    description,
    technical: `Resource ${payload.resourceKey}. Status ${status}. Cause ${payload.errorName}: ${payload.cause}. Situation ${payload.situation}. Log ${log}.`,
  };
}

/** First clause of an API cause, without its `code:` prefix or nested causes. */
function summarizeFailureCause(cause: string): string {
  const withoutCode = cause.replace(/^[a-z][a-z0-9_]*:\s*/, "");
  const firstClause = withoutCode.split(/\s\(|;\s/)[0]?.trim() ?? "";
  if (!firstClause) return "The request failed.";
  const sentence = firstClause.charAt(0).toUpperCase() + firstClause.slice(1);
  const bounded =
    sentence.length > SUMMARY_LIMIT
      ? `${sentence.slice(0, SUMMARY_LIMIT - 1)}…`
      : sentence;
  return /[.!?…]$/.test(bounded) ? bounded : `${bounded}.`;
}

function resolveFieldResourceContext(
  resourceKey: string,
): { operation: string; quantityId: string } | null {
  const metaQuantityId = extractFieldQuantityId(
    resourceKey,
    DATA_FIELD_META_PATH,
  );
  if (metaQuantityId) {
    return { operation: "field metadata request", quantityId: metaQuantityId };
  }

  const vectorQuantityId = extractFieldQuantityId(
    resourceKey,
    DATA_FIELD_VECTOR_PATH,
  );
  if (vectorQuantityId) {
    return { operation: "field vector request", quantityId: vectorQuantityId };
  }

  return null;
}

function extractFieldQuantityId(
  resourceKey: string,
  pathTemplate: string,
): string | null {
  const [prefix, suffix] = pathTemplate.split("{quantity_id}");
  if (!prefix || suffix === undefined) return null;
  const prefixIndex = resourceKey.indexOf(prefix);
  if (prefixIndex < 0) return null;
  const quantityStart = prefixIndex + prefix.length;
  const suffixIndex = resourceKey.indexOf(suffix, quantityStart);
  if (suffixIndex < 0) return null;
  const encodedQuantity = resourceKey.slice(quantityStart, suffixIndex);
  if (!encodedQuantity) return null;
  try {
    return decodeURIComponent(encodedQuantity);
  } catch {
    return encodedQuantity;
  }
}
