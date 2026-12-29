import type { Page } from "@playwright/test";
import type {
  GuardianBoundingBox,
  GuardianExpectedHttpError,
  GuardianFinding,
  GuardianTheme,
  UiSeedSpec,
} from "@testlab/contracts";

export interface ObservedHttpErrorEvent {
  readonly method: string;
  readonly path: string;
  readonly status: number;
  readonly url?: string;
}

export interface FilterUnexpectedHttpErrorsOptions {
  readonly seedKind?: UiSeedSpec["kind"];
  readonly expectedHttpErrors?: readonly (string | GuardianExpectedHttpError)[];
}

export interface RuntimeHygieneAttachOptions {
  readonly expectedErrors?: readonly string[];
  readonly expectedConsoleErrors?: readonly string[];
  readonly expectedHttpErrors?: readonly (string | GuardianExpectedHttpError)[];
  readonly seedKind?: UiSeedSpec["kind"];
}

export interface RuntimeHygieneEngineContext {
  readonly stageId: string;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reducedTransparency?: boolean;
  readonly seedKind?: UiSeedSpec["kind"];
  readonly expectedConsoleErrors?: readonly string[];
  readonly expectedHttpErrors?: readonly (string | GuardianExpectedHttpError)[];
  readonly stuckLoadingSelectors?: readonly string[];
  readonly iframeOffsetRect?: GuardianBoundingBox | null;
}

function normalizeHttpPath(rawPath: string): string {
  const trimmed = rawPath.trim();
  if (!trimmed) return "/";
  try {
    if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
      const parsed = new URL(trimmed);
      const pathname = parsed.pathname.replace(/\/+$/, "");
      return pathname || "/";
    }
  } catch {
    // Fall through to string normalization.
  }
  const withoutQuery = trimmed.split("?")[0]?.split("#")[0] ?? "/";
  const normalized = withoutQuery.replace(/\/+$/, "");
  return normalized.startsWith("/") ? normalized || "/" : `/${normalized}`;
}

function matchesCustomHttpRule(
  ev: { readonly method: string; readonly path: string; readonly status: number },
  rule: string | GuardianExpectedHttpError,
): boolean {
  if (typeof rule === "string") {
    const candidate = `${ev.method} ${ev.path} ${ev.status}`;
    return candidate.includes(rule) || ev.path.includes(rule);
  }
  if (rule.status !== ev.status) {
    return false;
  }
  if (rule.method && rule.method.toUpperCase() !== ev.method) {
    return false;
  }
  const pattern = rule.path_pattern.trim();
  if (!pattern) return false;
  if (pattern.endsWith("*")) {
    return ev.path.startsWith(pattern.slice(0, -1));
  }
  return ev.path === normalizeHttpPath(pattern) || ev.path.includes(pattern);
}

/**
 * Filters HTTP `>= 400` responses against Fullmag Control Room's exact idle `404` / optional probe
 * `503` allowlist (`RF-4`) and optional scenario-level `expectedHttpErrors`:
 * - `GET /v2/sessions/current/simulation/preparation` `404`: allowed up to `2` times
 * - `GET /v2/sessions/current/simulation/runs/current` `404`: allowed up to `1` time
 * - `GET /v2/sessions/current` (and `/v2/sessions/current/status`) `404`: allowed when `seedKind === "empty_workspace"`
 * - `GET /v2/platform/microlab/device` `503` (`microlab_profile_unavailable` when launcher socket is absent): allowed up to `48` times
 */
export function filterUnexpectedHttpErrors(
  events: readonly ObservedHttpErrorEvent[],
  options: FilterUnexpectedHttpErrorsOptions = {},
): ObservedHttpErrorEvent[] {
  let prep404Count = 0;
  let currentRun404Count = 0;
  let microlab503Count = 0;
  const customRules = options.expectedHttpErrors ?? [];
  const customCounts = new Array<number>(customRules.length).fill(0);

  const unexpected: ObservedHttpErrorEvent[] = [];

  for (const raw of events) {
    if (raw.status < 400) continue;
    const method = raw.method.toUpperCase();
    const path = normalizeHttpPath(raw.path);

    if (method === "GET" && raw.status === 503 && path === "/v2/platform/microlab/device") {
      // Optional MicroLab profile probe returns 503 (`microlab_profile_unavailable`) when the
      // host launcher Unix socket is absent in Docker DEV / headless runners. Cap at 48 per run
      // (~4 minutes of 5s polling across 13-cell full_matrix while still failing tight-loop storms).
      microlab503Count += 1;
      if (microlab503Count <= 48) {
        continue;
      }
    }

    if (method === "GET" && raw.status === 404) {
      if (path === "/v2/sessions/current/simulation/preparation") {
        prep404Count += 1;
        if (prep404Count <= 2) {
          continue;
        }
      } else if (path === "/v2/sessions/current/simulation/runs/current") {
        currentRun404Count += 1;
        if (currentRun404Count <= 1) {
          continue;
        }
      } else if (
        options.seedKind === "empty_workspace" &&
        (path === "/v2/sessions/current" || path === "/v2/sessions/current/status")
      ) {
        continue;
      }
    }

    let matchedCustom = false;
    for (let i = 0; i < customRules.length; i += 1) {
      const rule = customRules[i]!;
      const maxCount =
        typeof rule === "object" && typeof rule.max_count === "number"
          ? rule.max_count
          : Number.POSITIVE_INFINITY;
      if (customCounts[i]! < maxCount && matchesCustomHttpRule({ method, path, status: raw.status }, rule)) {
        customCounts[i]! += 1;
        matchedCustom = true;
        break;
      }
    }
    if (matchedCustom) {
      continue;
    }

    unexpected.push(raw);
  }

  return unexpected;
}

function isExpectedErrorMessage(message: string, allowPatterns: readonly string[]): boolean {
  for (const pattern of allowPatterns) {
    if (pattern && message.includes(pattern)) {
      return true;
    }
  }
  return false;
}

function isGenericBrowser404ResourceConsoleNoise(message: string): boolean {
  return (
    message.includes("Failed to load resource") &&
    /\b404\b/.test(message)
  );
}

function isGenericBrowser503ResourceConsoleNoise(message: string): boolean {
  return (
    message.includes("Failed to load resource") &&
    /\b503\b/.test(message)
  );
}

/**
 * Attaches to a Playwright `Page` to record console errors, uncaught `pageerror` exceptions,
 * HTTP `4xx/5xx` responses, and `.fm-inspector` DOM root remount violations (`Engine 5`).
 */
export class RuntimeHygieneCollector {
  private readonly page: Page;
  private readonly attachOptions: RuntimeHygieneAttachOptions;
  private readonly consoleErrors: string[] = [];
  private readonly pageErrors: string[] = [];
  private readonly httpErrors: ObservedHttpErrorEvent[] = [];
  private readonly inspectorRemountSelectors: string[] = [];

  private emittedConsoleCursor = 0;
  private emittedPageErrorCursor = 0;
  private emittedUnexpectedHttpCount = 0;
  private emittedInspectorRemountCursor = 0;

  private readonly onConsole: (msg: { type: () => string; text: () => string }) => void;
  private readonly onPageError: (err: unknown) => void;
  private readonly onResponse: (res: {
    status: () => number;
    url: () => string;
    request: () => { method: () => string };
  }) => void;

  private constructor(page: Page, options: RuntimeHygieneAttachOptions = {}) {
    this.page = page;
    this.attachOptions = options;

    this.onConsole = (msg) => {
      if (msg.type() === "error") {
        this.consoleErrors.push(msg.text());
      }
    };

    this.onPageError = (err) => {
      const text =
        err instanceof Error ? err.stack ?? err.message : String(err);
      this.pageErrors.push(text);
    };

    this.onResponse = (res) => {
      const status = res.status();
      if (status >= 400) {
        const rawUrl = res.url();
        const method = res.request().method();
        this.httpErrors.push({
          method,
          path: normalizeHttpPath(rawUrl),
          status,
          url: rawUrl,
        });
      }
    };

    const emitter = this.page as unknown as {
      on?: (event: string, listener: (...args: any[]) => void) => void;
    };
    emitter.on?.("console", this.onConsole);
    emitter.on?.("pageerror", this.onPageError);
    emitter.on?.("response", this.onResponse);
  }

  static attach(page: Page, options: RuntimeHygieneAttachOptions = {}): RuntimeHygieneCollector {
    return new RuntimeHygieneCollector(page, options);
  }

  detach(): void {
    const emitter = this.page as unknown as {
      off?: (event: string, listener: (...args: any[]) => void) => void;
      removeListener?: (event: string, listener: (...args: any[]) => void) => void;
    };
    const remove = emitter.off?.bind(emitter) ?? emitter.removeListener?.bind(emitter);
    remove?.("console", this.onConsole);
    remove?.("pageerror", this.onPageError);
    remove?.("response", this.onResponse);
  }

  recordInspectorRootRemount(selector = ".fm-inspector"): void {
    this.inspectorRemountSelectors.push(selector);
  }

  getHttpErrors(): readonly ObservedHttpErrorEvent[] {
    return this.httpErrors;
  }

  getConsoleErrors(): readonly string[] {
    return this.consoleErrors;
  }

  getPageErrors(): readonly string[] {
    return this.pageErrors;
  }

  consumeNewFindings(ctx: RuntimeHygieneEngineContext): GuardianFinding[] {
    const findings: GuardianFinding[] = [];
    const allowConsole = [
      ...(this.attachOptions.expectedErrors ?? []),
      ...(this.attachOptions.expectedConsoleErrors ?? []),
      ...(ctx.expectedConsoleErrors ?? []),
    ];
    const allowHttp = [
      ...(this.attachOptions.expectedHttpErrors ?? []),
      ...(ctx.expectedHttpErrors ?? []),
    ];
    const seedKind = ctx.seedKind ?? this.attachOptions.seedKind;

    const allUnexpectedHttp = filterUnexpectedHttpErrors(this.httpErrors, {
      seedKind,
      expectedHttpErrors: allowHttp,
    });
    const hasUnexpected404 = allUnexpectedHttp.some((ev) => ev.status === 404);
    const hasUnexpected503 = allUnexpectedHttp.some((ev) => ev.status === 503);
    const hasAllowed503 =
      !hasUnexpected503 && this.httpErrors.some((ev) => ev.status === 503);

    while (this.emittedUnexpectedHttpCount < allUnexpectedHttp.length) {
      const ev = allUnexpectedHttp[this.emittedUnexpectedHttpCount]!;
      this.emittedUnexpectedHttpCount += 1;
      const is5xx = ev.status >= 500;
      findings.push({
        engine: "runtime_hygiene",
        code: is5xx ? "HTTP_5XX_ERROR" : "UNEXPECTED_HTTP_4XX",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: `${ev.method.toUpperCase()} ${normalizeHttpPath(ev.path)}`,
        bounding_box: null,
        measured_value: ev.status,
        threshold_value: "<400",
        message: `Unexpected HTTP ${ev.status} on ${ev.method.toUpperCase()} ${normalizeHttpPath(ev.path)}`,
      });
    }

    while (this.emittedPageErrorCursor < this.pageErrors.length) {
      const errText = this.pageErrors[this.emittedPageErrorCursor]!;
      this.emittedPageErrorCursor += 1;
      if (isExpectedErrorMessage(errText, allowConsole)) continue;
      findings.push({
        engine: "runtime_hygiene",
        code: "RUNTIME_JS_ERROR",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: "window.onerror",
        bounding_box: null,
        measured_value: errText.slice(0, 160),
        threshold_value: "0 uncaught exceptions",
        message: `Uncaught pageerror: ${errText.slice(0, 240)}`,
      });
    }

    while (this.emittedConsoleCursor < this.consoleErrors.length) {
      const msg = this.consoleErrors[this.emittedConsoleCursor]!;
      this.emittedConsoleCursor += 1;
      if (isExpectedErrorMessage(msg, allowConsole)) continue;
      if (!hasUnexpected404 && isGenericBrowser404ResourceConsoleNoise(msg)) continue;
      if (hasAllowed503 && !hasUnexpected503 && isGenericBrowser503ResourceConsoleNoise(msg)) continue;
      findings.push({
        engine: "runtime_hygiene",
        code: "RUNTIME_JS_ERROR",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: "console.error",
        bounding_box: null,
        measured_value: msg.slice(0, 160),
        threshold_value: "0 console errors",
        message: `Unexpected console.error: ${msg.slice(0, 240)}`,
      });
    }

    while (this.emittedInspectorRemountCursor < this.inspectorRemountSelectors.length) {
      const selector = this.inspectorRemountSelectors[this.emittedInspectorRemountCursor]!;
      this.emittedInspectorRemountCursor += 1;
      findings.push({
        engine: "runtime_hygiene",
        code: "INSPECTOR_ROOT_REMOUNTED",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector,
        bounding_box: null,
        measured_value: "remounted",
        threshold_value: "stable DOM root identity",
        message: `Inspector container ${selector} remounted during staged mutation commit`,
      });
    }

    for (const stuckSelector of ctx.stuckLoadingSelectors ?? []) {
      findings.push({
        engine: "runtime_hygiene",
        code: "STUCK_LOADING_INDICATOR",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: stuckSelector,
        bounding_box: null,
        measured_value: ">5000ms",
        threshold_value: "<=5000ms",
        message: `Loading indicator ${stuckSelector} remained visible after stage barriers settled`,
      });
    }

    return findings;
  }
}
