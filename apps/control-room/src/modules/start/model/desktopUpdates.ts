import { tauriInvoke } from "@/kernel/persistence/ProjectDocumentController";

export type UpdateRequest =
  | { readonly kind: "startup" | "check" }
  | { readonly kind: "configure"; readonly enabled: boolean }
  | { readonly kind: "download"; readonly version: string };

export type DesktopUpdate = {
  readonly installed: string;
  readonly platform: "windows-x86_64" | "linux-x86_64";
  readonly solver_profile: "native-mpi" | "native" | "reference";
  readonly automatic: boolean;
} & (
  | { readonly status: "idle" | "current" | "unavailable" }
  | { readonly status: "available"; readonly version: string }
);

const isTag = (value: unknown): value is string =>
  typeof value === "string" && value.length <= 128 && !value.includes("..") && !value.endsWith(".") &&
  /^v?\d+\.\d+\.\d+(?:[.-][0-9A-Za-z.-]+)?$/.test(value);

export function parseDesktopUpdate(value: unknown): DesktopUpdate | null {
  if (!value || typeof value !== "object") return null;
  const raw = value as Record<string, unknown>;
  if (!isTag(raw.installed) || typeof raw.automatic !== "boolean") return null;
  if (raw.platform !== "windows-x86_64" && raw.platform !== "linux-x86_64") return null;
  if (raw.solver_profile !== "reference" && raw.solver_profile !== "native" && raw.solver_profile !== "native-mpi") {
    return null;
  }
  const { installed, platform, solver_profile, automatic, status } = raw;
  if (status === "available" && isTag(raw.version)) {
    return { installed, platform, solver_profile, automatic, status, version: raw.version };
  }
  if (status !== "current" && status !== "idle" && status !== "unavailable") return null;
  return { installed, platform, solver_profile, automatic, status };
}

/** The host selects the asset. The renderer never receives or supplies a URL. */
export async function desktopUpdate(request: UpdateRequest): Promise<DesktopUpdate | null> {
  const invoke = tauriInvoke();
  if (!invoke || window.top !== window) return null;
  return parseDesktopUpdate(await invoke("desktop_updates", { request }));
}
