import type { BuildIdentitySnapshot, WebGlProfile } from "@testlab/contracts";

import {
  formatSessionScopeHeader,
  type SessionScopePin,
  type SessionScopeTracker,
} from "./session-seeder.js";

export interface WebGlContextHealthSnapshot {
  readonly hasContext: boolean;
  readonly isContextLost: boolean;
  readonly renderer: string;
  readonly drawingBuffer: readonly [number, number];
}

export interface FiveGateDomReadinessProbe {
  checkWorkspaceShellMounted(): Promise<boolean>;
  readWebGlHealth(): Promise<WebGlContextHealthSnapshot | null>;
  waitTwoAnimationFrames(): Promise<void>;
  getStartupFatalErrors(): readonly string[];
}

export interface PlaywrightPageReadinessTarget {
  evaluate<R, Arg = void>(
    pageFunction: (arg: Arg) => R | Promise<R>,
    arg?: Arg,
  ): Promise<R>;
}

export function buildWebGlChromiumArgs(profile: WebGlProfile): string[] {
  if (profile === "nvidia_egl") {
    return [
      "--use-gl=angle",
      "--use-angle=gl-egl",
      "--ignore-gpu-blocklist",
      "--enable-gpu-rasterization",
      "--enable-zero-copy",
    ];
  }
  return [
    "--use-gl=angle",
    "--use-angle=swiftshader-webgl",
    "--enable-unsafe-swiftshader",
    "--ignore-gpu-blocklist",
    "--enable-webgl2-compute-context",
  ];
}

export function attestWebGlRenderer(
  profile: WebGlProfile,
  unmaskedRenderer: string,
  allocatedGpuModel?: string | null,
): void {
  const renderer = unmaskedRenderer.trim();
  if (!renderer) {
    if (profile === "nvidia_egl") {
      throw new Error(
        "WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN: UNMASKED_RENDERER_WEBGL is empty under nvidia_egl profile.",
      );
    }
    throw new Error(
      `WEBGL_RENDERER_UNAVAILABLE: UNMASKED_RENDERER_WEBGL is empty for profile '${profile}'.`,
    );
  }

  if (profile === "nvidia_egl") {
    if (/swiftshader|llvmpipe|softpipe|lavapipe|software/i.test(renderer)) {
      throw new Error(
        `WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN: software fallback renderer '${renderer}' detected under nvidia_egl profile.`,
      );
    }
    if (!/nvidia/i.test(renderer)) {
      throw new Error(
        `WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN: expected hardware NVIDIA renderer under nvidia_egl profile, observed '${renderer}'.`,
      );
    }
    if (allocatedGpuModel && allocatedGpuModel.trim().length > 0) {
      const normalizedModel = allocatedGpuModel
        .replace(/^nvidia\s+/i, "")
        .replace(/^geforce\s+/i, "")
        .trim()
        .toLowerCase();
      if (normalizedModel.length > 0 && !renderer.toLowerCase().includes(normalizedModel)) {
        throw new Error(
          `WEBGL_NVIDIA_EGL_FALLBACK_FORBIDDEN: renderer '${renderer}' does not match allocated GPU model '${allocatedGpuModel}'.`,
        );
      }
    }
    return;
  }

  if (!/swiftshader/i.test(renderer)) {
    throw new Error(
      `WEBGL_SWIFTSHADER_MISMATCH: expected SwiftShader renderer for profile 'swiftshader', observed '${renderer}'.`,
    );
  }
}

export function createPlaywrightDomReadinessProbe(
  page: PlaywrightPageReadinessTarget,
  startupFatalErrors: readonly string[] = [],
): FiveGateDomReadinessProbe {
  return {
    async checkWorkspaceShellMounted(): Promise<boolean> {
      return await page.evaluate(() => {
        const doc = (globalThis as unknown as { document?: { querySelector?: (s: string) => unknown } })
          .document;
        if (!doc || typeof doc.querySelector !== "function") return false;
        return Boolean(
          doc.querySelector(
            '[data-project-document-state], [data-state="no-session"], [data-testid="control-room-shell"], [data-testid="viewport-3d"]',
          ),
        );
      });
    },
    async readWebGlHealth(): Promise<WebGlContextHealthSnapshot | null> {
      return await page.evaluate(() => {
        const win = globalThis as unknown as {
          __FULLMAG_TEST_HOOKS__?: {
            getWebGLHealth?: () => {
              hasContext: boolean;
              isContextLost: boolean;
              renderer: string;
              drawingBuffer: [number, number];
            } | null;
          };
          document?: {
            querySelector?: (selector: string) => {
              getContext?: (kind: string) => {
                readonly RENDERER: number;
                readonly drawingBufferWidth: number;
                readonly drawingBufferHeight: number;
                isContextLost: () => boolean;
                getExtension: (name: string) => { UNMASKED_RENDERER_WEBGL?: number } | null;
                getParameter: (pname: number) => unknown;
              } | null;
            } | null;
          };
        };
        const hooked = win.__FULLMAG_TEST_HOOKS__?.getWebGLHealth?.();
        if (hooked) {
          return hooked;
        }
        const canvas =
          win.document?.querySelector?.('[data-testid="viewport-3d"] canvas') ??
          win.document?.querySelector?.("canvas");
        if (!canvas || typeof canvas.getContext !== "function") {
          return null;
        }
        const gl = canvas.getContext("webgl2") ?? canvas.getContext("webgl");
        if (!gl) {
          return {
            hasContext: false,
            isContextLost: false,
            renderer: "",
            drawingBuffer: [0, 0] as const,
          };
        }
        const lost = Boolean(gl.isContextLost());
        let renderer = "";
        if (!lost) {
          const ext = gl.getExtension("WEBGL_debug_renderer_info");
          const unmasked =
            ext && typeof ext.UNMASKED_RENDERER_WEBGL === "number"
              ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL)
              : null;
          const fallback = gl.getParameter(gl.RENDERER);
          renderer =
            typeof unmasked === "string" && unmasked.length > 0
              ? unmasked
              : typeof fallback === "string"
                ? fallback
                : "";
        }
        return {
          hasContext: true,
          isContextLost: lost,
          renderer,
          drawingBuffer: [gl.drawingBufferWidth || 0, gl.drawingBufferHeight || 0] as const,
        };
      });
    },
    async waitTwoAnimationFrames(): Promise<void> {
      await page.evaluate(
        () =>
          new Promise<void>((resolve) => {
            const raf = (
              globalThis as unknown as {
                requestAnimationFrame?: (cb: () => void) => number;
              }
            ).requestAnimationFrame;
            if (typeof raf === "function") {
              raf(() => raf(() => resolve()));
            } else {
              setTimeout(() => setTimeout(resolve, 16), 16);
            }
          }),
      );
    },
    getStartupFatalErrors(): readonly string[] {
      return startupFatalErrors;
    },
  };
}

export interface AwaitFiveGateReadinessOptions {
  readonly apiBaseUrl: string;
  readonly scopeTracker: SessionScopeTracker;
  readonly webglProfile: WebGlProfile;
  readonly requestedCommitSha?: string | null;
  readonly allocatedGpuModel?: string | null;
  readonly expectNoSession?: boolean;
  readonly requireActiveSession?: boolean;
  readonly requireViewport3d?: boolean;
  readonly timeoutMs?: number;
  readonly authToken?: string | null;
  readonly domProbe?: FiveGateDomReadinessProbe;
  readonly page?: PlaywrightPageReadinessTarget;
  readonly startupFatalErrors?: readonly string[];
}

export interface FiveGateReadinessResult {
  readonly gitCommit: string | null;
  readonly buildIdentity: BuildIdentitySnapshot | null;
  readonly sessionScope: SessionScopePin | null;
  readonly webglHealth: WebGlContextHealthSnapshot | null;
}

export async function awaitFiveGateReadiness(
  options: AwaitFiveGateReadinessOptions,
): Promise<FiveGateReadinessResult> {
  const base = options.apiBaseUrl.replace(/\/+$/, "");
  const timeoutMs = Math.max(1000, options.timeoutMs ?? 30_000);
  const deadline = Date.now() + timeoutMs;
  const headers: Record<string, string> = { Accept: "application/json" };
  if (options.authToken && options.authToken.trim().length > 0) {
    headers.Authorization = `Bearer ${options.authToken.trim()}`;
  }

  // ── Gate 1: API Health & Build Identity Pin ──
  let healthOk = false;
  for (const healthPath of ["/v2/platform/health", "/v2/health"]) {
    const res = await fetch(`${base}${healthPath}`, { method: "GET", headers });
    if (res.ok) {
      healthOk = true;
      break;
    }
    if (res.status !== 404) {
      throw new Error(`GATE_1_API_HEALTH_FAILED: ${healthPath} returned HTTP ${res.status}.`);
    }
  }
  if (!healthOk) {
    throw new Error(`GATE_1_API_HEALTH_FAILED: ${base} did not respond 200 on /v2/platform/health.`);
  }

  let buildIdentity: BuildIdentitySnapshot | null = null;
  let gitCommit: string | null = null;
  const openApiRes = await fetch(`${base}/v2/platform/openapi.json`, {
    method: "GET",
    headers,
  });
  if (openApiRes.ok) {
    const text = await openApiRes.text();
    const doc = text
      ? (JSON.parse(text) as {
          "x-fullmag-build-identity"?: {
            built_at_utc?: string | null;
            git_commit?: string | null;
            worktree_state?: "clean" | "dirty" | "unknown" | null;
            source_snapshot_sha256?: string | null;
            product_version?: string | null;
          };
          info?: {
            version?: string;
            "x-fullmag-build-identity"?: {
              built_at_utc?: string | null;
              git_commit?: string | null;
              worktree_state?: "clean" | "dirty" | "unknown" | null;
              source_snapshot_sha256?: string | null;
              product_version?: string | null;
            };
          };
        })
      : null;
    const rawIdent =
      doc?.["x-fullmag-build-identity"] ?? doc?.info?.["x-fullmag-build-identity"];
    if (rawIdent) {
      gitCommit =
        typeof rawIdent.git_commit === "string" && rawIdent.git_commit.trim().length > 0
          ? rawIdent.git_commit.trim()
          : null;
      buildIdentity = {
        built_at_utc: rawIdent.built_at_utc ?? null,
        git_commit: gitCommit,
        worktree_state: rawIdent.worktree_state ?? null,
        source_snapshot_sha256: rawIdent.source_snapshot_sha256 ?? null,
        product_version: rawIdent.product_version ?? doc?.info?.version ?? null,
      };
    }
  } else if (options.requestedCommitSha) {
    throw new Error(
      `BINARY_COMMIT_MISMATCH: unable to fetch /v2/platform/openapi.json to verify requested commit '${options.requestedCommitSha}' (HTTP ${openApiRes.status}).`,
    );
  }

  if (options.requestedCommitSha && options.requestedCommitSha.trim().length > 0) {
    const expected = options.requestedCommitSha.trim().toLowerCase();
    const observed = gitCommit ? gitCommit.toLowerCase() : "";
    if (!observed || observed !== expected) {
      throw new Error(
        `BINARY_COMMIT_MISMATCH: requested git_commit '${options.requestedCommitSha.trim()}', backend reported '${gitCommit ?? "missing"}'.`,
      );
    }
  }

  // ── Gate 2: Session Scope Tracker Sync ──
  const sessionScope = await options.scopeTracker.refreshFromStatus();
  if (options.expectNoSession === true && sessionScope !== null) {
    throw new Error(
      `GATE_2_UNEXPECTED_ACTIVE_SESSION: expected no-session state, found '${sessionScope.session_id}'.`,
    );
  }
  if (options.requireActiveSession === true && sessionScope === null) {
    throw new Error(
      "GATE_2_MISSING_ACTIVE_SESSION: expected an active seeded session, but /v2/sessions/current/status returned 404.",
    );
  }

  const probe =
    options.domProbe ??
    (options.page
      ? createPlaywrightDomReadinessProbe(options.page, options.startupFatalErrors ?? [])
      : null);

  // ── Gate 3: DOM Workspace Shell Mounted & Hydration Clean ──
  if (probe) {
    let shellMounted = await probe.checkWorkspaceShellMounted();
    while (!shellMounted && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 100));
      shellMounted = await probe.checkWorkspaceShellMounted();
    }
    if (!shellMounted) {
      throw new Error(
        "GATE_3_WORKSPACE_SHELL_NOT_MOUNTED: Control Room DOM workspace shell did not mount within readiness budget.",
      );
    }
    const earlyErrors = probe.getStartupFatalErrors();
    if (earlyErrors.length > 0) {
      throw new Error(
        `GATE_3_STARTUP_FATAL_ERROR: startup fatal error detected during hydration: ${earlyErrors[0]}`,
      );
    }
  }

  // ── Gate 4: Model Readiness & WebGL2 Context + Non-Zero Drawing Buffer Attestation ──
  if (sessionScope !== null) {
    const scopedHeaders = {
      ...headers,
      "x-fullmag-session-scope": formatSessionScopeHeader(sessionScope),
    };
    while (Date.now() < deadline) {
      const modelRes = await fetch(`${base}/v2/sessions/current/model/readiness`, {
        method: "GET",
        headers: scopedHeaders,
      });
      if (modelRes.status === 404) {
        break;
      }
      if (!modelRes.ok) {
        throw new Error(
          `GATE_4_MODEL_READINESS_FAILED: /v2/sessions/current/model/readiness returned HTTP ${modelRes.status}.`,
        );
      }
      const text = await modelRes.text();
      const body = text ? (JSON.parse(text) as { status?: string }) : null;
      if (!body || body.status !== "loading") {
        break;
      }
      await new Promise((r) => setTimeout(r, 100));
    }
  }

  let webglHealth: WebGlContextHealthSnapshot | null = null;
  const checkViewportWebGl =
    options.requireViewport3d !== undefined
      ? options.requireViewport3d
      : options.expectNoSession !== true;

  if (probe && checkViewportWebGl) {
    webglHealth = await probe.readWebGlHealth();
    while (
      (!webglHealth ||
        !webglHealth.hasContext ||
        webglHealth.drawingBuffer[0] <= 0 ||
        webglHealth.drawingBuffer[1] <= 0) &&
      Date.now() < deadline
    ) {
      if (webglHealth?.isContextLost) {
        break;
      }
      await new Promise((r) => setTimeout(r, 100));
      webglHealth = await probe.readWebGlHealth();
    }
    if (!webglHealth || !webglHealth.hasContext || webglHealth.isContextLost) {
      throw new Error(
        `GATE_4_WEBGL_CONTEXT_UNHEALTHY: WebGL context missing or lost (hasContext=${String(webglHealth?.hasContext ?? false)}, isContextLost=${String(webglHealth?.isContextLost ?? false)}).`,
      );
    }
    attestWebGlRenderer(
      options.webglProfile,
      webglHealth.renderer,
      options.allocatedGpuModel,
    );
    if (webglHealth.drawingBuffer[0] <= 0 || webglHealth.drawingBuffer[1] <= 0) {
      throw new Error(
        `GATE_4_WEBGL_ZERO_DRAWING_BUFFER: drawingBuffer is [${webglHealth.drawingBuffer[0]}, ${webglHealth.drawingBuffer[1]}].`,
      );
    }
  }

  // ── Gate 5: 2 Settled requestAnimationFrame Ticks & Zero Startup Fatal Errors ──
  if (probe) {
    await probe.waitTwoAnimationFrames();
    const fatalErrors = probe.getStartupFatalErrors();
    if (fatalErrors.length > 0) {
      throw new Error(
        `GATE_5_STARTUP_FATAL_ERRORS: ${fatalErrors.length} fatal startup error(s): ${fatalErrors.join("; ").slice(0, 300)}`,
      );
    }
  }

  return {
    gitCommit,
    buildIdentity,
    sessionScope,
    webglHealth,
  };
}
