import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { toast } from "@/shared/ui/toastStore";

/**
 * Starts a browser download of `url` without leaving the page. Used only when
 * no authenticated `ControlRoomApi` client is available (e.g. isolated unit tests).
 */
export function startDownload(url: string): void {
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.rel = "noopener";
  anchor.style.display = "none";
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
}

function relativeApiPathFromUrl(api: ControlRoomApi, url: string): string | null {
  const baseUrl = api.getBaseUrl().replace(/\/+$/, "");
  if (url.startsWith(`${baseUrl}/`)) {
    return url.slice(baseUrl.length);
  }
  if (url.startsWith("/")) {
    return url;
  }
  return null;
}

/**
 * Downloads a backend resource URL using authenticated `ControlRoomApi` fetch
 * (preserving `Authorization: Bearer` and credentials) and falls back to
 * `startDownload` only when no API client is mounted or the URL is external.
 */
export async function startAuthenticatedDownload(
  api: ControlRoomApi | null | undefined,
  url: string,
  fallbackFileName?: string,
): Promise<void> {
  if (!api) {
    startDownload(url);
    return;
  }
  const relativePath = relativeApiPathFromUrl(api, url);
  if (!relativePath) {
    startDownload(url);
    return;
  }
  try {
    await api.downloadBinaryToDevice(relativePath, { fallbackFileName });
  } catch (error) {
    toast.error(
      "Download failed",
      error instanceof Error ? error.message : String(error),
    );
  }
}

export const RESULTS_DOWNLOAD_NO_BACKEND =
  "Downloading results needs a Fullmag backend that serves the workspace database.";
export const RESULTS_DOWNLOAD_NO_FOLDER =
  "No result folder is linked to this project, so there is nothing to download.";
export const RESULTS_DOWNLOAD_FOLDER_MISSING = "The result folder is missing.";
