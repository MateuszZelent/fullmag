"use client";

import { FileWarning, ImageOff } from "lucide-react";
import { useState } from "react";

import { useAuthenticatedBlobUrl } from "@/kernel/api/authenticatedMedia";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { useOptionalRuntimeContext } from "@/kernel/runtime/useRuntimeContext";

import { pinThumbnail } from "../model/thumbnailCache";
import type { ProjectStatus } from "../model/types";

export interface ProjectThumbProps {
  readonly src?: string;
  readonly status: ProjectStatus;
  /** Rows load lazily; the inspector preview is what the user is looking at. */
  readonly eager?: boolean;
  readonly size: "row" | "card" | "preview" | "continue";
}

function Placeholder({ missing }: { readonly missing: boolean }) {
  const Icon = missing ? FileWarning : ImageOff;
  return (
    <span aria-hidden="true" className="fm-start-thumb__placeholder" data-missing={missing}>
      <Icon size={16} />
    </span>
  );
}

function resolveAuthenticatedApiThumbPath(
  api: ControlRoomApi | null | undefined,
  src: string | undefined,
  requiresAuth: boolean,
): string | null {
  if (!api || !src) return null;
  const hasAuth = Boolean(api.getAuthToken()) || requiresAuth;
  if (!hasAuth) return null;
  if (src.startsWith("blob:") || src.startsWith("data:")) return null;
  const baseUrl = api.getBaseUrl().replace(/\/+$/, "");
  if (src.startsWith(`${baseUrl}/`)) {
    return src.slice(baseUrl.length);
  }
  if (src.startsWith("/")) {
    return src;
  }
  return null;
}

function ThumbImage({ eager, src }: { readonly eager: boolean; readonly src: string }) {
  const [failed, setFailed] = useState(false);
  if (failed) return <Placeholder missing={false} />;
  // The data plane already delivers a thumbnail, including browser-local blob URLs.
  // The adjacent project title supplies the accessible name.
  /* eslint-disable @next/next/no-img-element */
  return (
    // react-doctor-disable-next-line react-doctor/nextjs-no-img-element -- Browser-local thumbnails have no server optimizer.
    <img
      alt=""
      className="fm-start-thumb__img"
      decoding="async"
      loading={eager ? "eager" : "lazy"}
      onError={() => setFailed(true)}
      onLoad={(event) => pinThumbnail(src, event.currentTarget)}
      src={src}
    />
  );
  /* eslint-enable @next/next/no-img-element */
}

/**
 * A render is data, so the frame keeps the viewport background in both themes
 * and a project with no result shows a muted placeholder, never a broken image.
 * When Bearer auth is active, backend thumbnails are fetched via authenticated
 * `Blob` URLs (`useAuthenticatedBlobUrl`) rather than bare `<img src>`.
 */
export function ProjectThumb({ eager = false, size, src, status }: ProjectThumbProps) {
  const kernel = useOptionalKernel();
  const runtimeCtx = useOptionalRuntimeContext();
  const missing = status === "missing";
  const authThumbPath = missing
    ? null
    : resolveAuthenticatedApiThumbPath(
        kernel?.api,
        src,
        Boolean(runtimeCtx?.authRequired),
      );
  const authenticatedBlob = useAuthenticatedBlobUrl(kernel?.api, authThumbPath);
  const resolvedSrc = authThumbPath ? (authenticatedBlob.url ?? undefined) : src;

  return (
    <span className={`fm-start-thumb fm-start-thumb--${size}`} data-slot="thumbnail">
      {missing || !resolvedSrc || authenticatedBlob.error ? (
        <Placeholder missing={missing} />
      ) : (
        // Keyed so a changed source resets the failed state instead of
        // inheriting the previous image's error.
        <ThumbImage eager={eager} key={resolvedSrc} src={resolvedSrc} />
      )}
    </span>
  );
}
