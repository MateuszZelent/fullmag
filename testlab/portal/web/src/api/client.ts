import type {
  ApiTokenRecord,
  ApiTokenScope,
  AttemptArtifactRecord,
  AttemptEventRecord,
  AttemptLogEntry,
  AttemptStageRecord,
  AuthUserRecord,
  BatchRunRequest,
  BatchRunResponse,
  CertifiedAttemptResult,
  ComparisonCampaignRecord,
  CreateCampaignInput,
  DraftCriteriaEvalRequest,
  DraftCriteriaEvalResponse,
  EnvironmentRecord,
  ExecutionLane,
  GitHubIssueLinkRecord,
  HubUpdateSettings,
  HubUpdateStatusSnapshot,
  LabRunRecord,
  Mx3TranslateResponse,
  OracleReferenceResponse,
  PaginatedRunsResponse,
  PipelineRunRecord,
  PlannerCapabilityCell,
  PortalStatusSnapshot,
  ProductArea,
  ProvisionerBuildsResponse,
  ProvisionerCheckoutInfo,
  ProvisionJobRecord,
  ReconcileAttemptInput,
  RbacRole,
  ReferenceArtifactInput,
  ReferenceArtifactRecord,
  RegressionMatrixResponse,
  RemoteRefRecord,
  RenderVariantsRequest,
  RenderVariantsResponse,
  RunDedupStatus,
  RunnerNodeRecord,
  ScenarioDetailRecord,
  ScenarioDraftInput,
  ScenarioFreshnessRecord,
  ScenarioHistoryResponse,
  ScenarioMode,
  ScenarioRecord,
  ScenarioRegressionSummary,
  ScenarioVersionDiffRecord,
  ScenarioVersionRecord,
  ScheduleInput,
  ScheduleOccurrenceRecord,
  ScheduleRecord,
  SolverExecutionSpec,
  StudyCheckoutTrendsResponse,
  StudyConvergenceResponse,
  StudyResultsComparisonResponse,
  SuiteRunRecord,
  TargetRefKind,
  TestLevel,
  TestPipelineInput,
  TestPipelineRecord,
  TestSuiteInput,
  TestSuiteRecord,
  UiGuardianPolicy,
  UiRecorderBackgroundTracking,
  UiRecorderSealModifier,
  UiRecorderSessionMode,
  UiRecorderSessionRecord,
  UiSeedSpec,
  UiStageSpec,
  ValidationCacheLookupResult,
  ValidationIssue,
  VersionActivationRecord,
  VersionQualificationRecord,
  WebGlProfile,
  WorkerRegistrationRecord,
  WorkerType,
} from "@testlab/contracts";
import type { HistorySortKey, SortDirection } from "../model/v2Helpers";

/** The version created by this request can precede the latest version on an idempotent retry. */
export interface SavedScenario {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
}

export interface RemoteSyncSummaryDto {
  readonly synced_at: string;
  readonly repo: string;
  readonly github_configured: boolean;
  readonly refs_synced: number;
  readonly prs_synced: number;
  readonly diffs_synced: number;
  readonly ci_reports_ingested: number;
  readonly errors: readonly string[];
}

export interface RemoteStatusResponse {
  readonly repo: string;
  readonly github_configured: boolean;
  readonly master: RemoteRefRecord | null;
  readonly branches: readonly RemoteRefRecord[];
  readonly prs: readonly RemoteRefRecord[];
  readonly last_sync: RemoteSyncSummaryDto | null;
}

export interface ResolvedTargetRevisionResponse {
  readonly target_ref_kind: TargetRefKind;
  readonly requested_ref: string | null;
  readonly target_checkout: string | null;
  readonly target_commit: string | null;
  readonly target_dirty: boolean;
  readonly requested_node_id: string | null;
  readonly source: "github_api" | "cached_remote" | "direct_sha" | "runner_node";
}

export interface RerunImpactedResponse {
  readonly ref_name: string;
  readonly target_commit: string | null;
  readonly enqueued: readonly {
    readonly scenario_id: string;
    readonly lab_run_id: string;
    readonly dedup_status: string;
  }[];
  readonly skipped: readonly {
    readonly scenario_id: string;
    readonly reason: string;
  }[];
}

export interface AuthStatusResponse {
  readonly auth_mode: "disabled" | "github_oauth";
  readonly authenticated: boolean;
  readonly user: AuthUserRecord | null;
  readonly actor: string | null;
  readonly rbac_role?: RbacRole | null;
  readonly is_admin: boolean;
  readonly github_repo: string | null;
  readonly public_origin: string | null;
}

let unauthorizedHandler: (() => void) | null = null;

export function setApiUnauthorizedHandler(handler: (() => void) | null): void {
  unauthorizedHandler = handler;
}

export class ApiClientError extends Error {
  readonly status: number;
  readonly code: string;
  readonly issues: readonly ValidationIssue[];

  constructor(
    status: number,
    code: string,
    message: string,
    issues: readonly ValidationIssue[] = [],
  ) {
    super(message);
    this.name = "ApiClientError";
    this.status = status;
    this.code = code;
    this.issues = issues;
  }
}

async function apiRequest<T>(path: string, init?: RequestInit): Promise<T> {
  const response = await fetch(path, {
    credentials: "include",
    ...init,
    headers: {
      Accept: "application/json",
      ...(init?.body ? { "Content-Type": "application/json" } : {}),
      ...(init?.headers ?? {}),
    },
  });

  const text = await response.text();
  let parsed: Record<string, unknown> = {};
  if (text) {
    try {
      const candidate = JSON.parse(text) as unknown;
      if (candidate && typeof candidate === "object" && !Array.isArray(candidate)) {
        parsed = candidate as Record<string, unknown>;
      }
    } catch {
      if (/^\s*<(?:!doctype|html|head|body)\b/i.test(text)) {
        const titleMatch = text.match(/<title[^>]*>([\s\S]*?)<\/title>/i);
        const cleanTitle = titleMatch?.[1]?.replace(/\s+/g, " ").trim() ?? "";
        parsed = {
          error: cleanTitle
            ? cleanTitle.includes(String(response.status))
              ? `HTTP ${cleanTitle}`
              : `HTTP ${response.status} (${cleanTitle})`
            : `HTTP ${response.status}`,
        };
      } else {
        parsed = { error: text.slice(0, 300) };
      }
    }
  }

  if (!response.ok) {
    const code = typeof parsed.code === "string" ? parsed.code : "API_ERROR";
    if (response.status === 401 && code === "AUTH_REQUIRED" && unauthorizedHandler) {
      unauthorizedHandler();
    }
    const rawMessage = typeof parsed.error === "string" ? parsed.error.trim() : "";
    const formattedMessage = rawMessage || `HTTP ${response.status}`;
    throw new ApiClientError(
      response.status,
      code,
      formattedMessage,
      Array.isArray(parsed.issues) ? (parsed.issues as ValidationIssue[]) : [],
    );
  }

  return parsed as T;
}

export const testlabApi = {
  getAuthStatus(): Promise<AuthStatusResponse> {
    return apiRequest<AuthStatusResponse>("/api/auth/status");
  },

  logout(): Promise<{ ok: boolean }> {
    return apiRequest<{ ok: boolean }>("/api/auth/logout", {
      method: "POST",
      body: JSON.stringify({}),
    });
  },

  async listApiTokens(): Promise<ApiTokenRecord[]> {
    const res = await apiRequest<{ tokens: ApiTokenRecord[] }>("/api/auth/tokens");
    return res.tokens;
  },

  createApiToken(input: {
    label: string;
    scopes: ApiTokenScope[];
    worker_id?: string | null;
    worker_type?: WorkerType | null;
    allowed_environment_ids?: string[];
  }): Promise<{ token_plaintext: string; token: ApiTokenRecord }> {
    return apiRequest("/api/auth/tokens", {
      method: "POST",
      body: JSON.stringify(input),
    });
  },

  revokeApiToken(tokenId: string): Promise<{ revoked: boolean; token_id: string }> {
    return apiRequest(`/api/auth/tokens/${encodeURIComponent(tokenId)}`, {
      method: "DELETE",
    });
  },

  getStatus(): Promise<PortalStatusSnapshot> {
    return apiRequest<PortalStatusSnapshot>("/api/status");
  },

  getRemoteStatus(): Promise<RemoteStatusResponse> {
    return apiRequest<RemoteStatusResponse>("/api/remote/status");
  },

  syncRemote(): Promise<{
    summary: RemoteSyncSummaryDto;
    master: RemoteRefRecord | null;
    branches: readonly RemoteRefRecord[];
    prs: readonly RemoteRefRecord[];
  }> {
    return apiRequest("/api/remote/sync", {
      method: "POST",
      body: JSON.stringify({}),
    });
  },

  async resolveTargetRevision(input: {
    target_ref_kind?: TargetRefKind | null;
    target_ref?: string | null;
    target_commit?: string | null;
    target_checkout?: string | null;
    target_node_id?: string | null;
    target_dirty?: boolean;
  }): Promise<ResolvedTargetRevisionResponse> {
    const res = await apiRequest<{ resolved: ResolvedTargetRevisionResponse }>(
      "/api/remote/resolve",
      {
        method: "POST",
        body: JSON.stringify(input),
      },
    );
    return res.resolved;
  },

  async listRunnerNodes(): Promise<RunnerNodeRecord[]> {
    const res = await apiRequest<{ nodes: RunnerNodeRecord[] }>("/api/nodes");
    return res.nodes;
  },

  getRegressionMatrix(params?: {
    branch?: string;
    test_level?: TestLevel | "";
    product_area?: ProductArea | "";
    purpose?: string;
    lane?: ExecutionLane | "";
    limit_commits?: number;
  }): Promise<RegressionMatrixResponse> {
    const search = new URLSearchParams();
    if (params?.branch) search.set("branch", params.branch);
    if (params?.test_level) search.set("test_level", params.test_level);
    if (params?.product_area) search.set("product_area", params.product_area);
    if (params?.purpose) search.set("purpose", params.purpose);
    if (params?.lane) search.set("lane", params.lane);
    if (params?.limit_commits) search.set("limit_commits", String(params.limit_commits));
    const qs = search.toString();
    return apiRequest<RegressionMatrixResponse>(`/api/matrix${qs ? `?${qs}` : ""}`);
  },

  rerunImpactedScenarios(input: {
    scenario_ids?: readonly string[];
    expected_head_sha?: string | null;
    ref_name?: string;
    include_never_run?: boolean;
    force_rerun?: boolean;
  } = {}): Promise<RerunImpactedResponse> {
    return apiRequest<RerunImpactedResponse>("/api/freshness/rerun-impacted", {
      method: "POST",
      body: JSON.stringify(input),
    });
  },

  async listEnvironments(): Promise<EnvironmentRecord[]> {
    const res = await apiRequest<{ environments: EnvironmentRecord[] }>("/api/environments");
    return res.environments;
  },

  async listScenarios(params?: {
    mode?: ScenarioMode;
    q?: string;
    test_level?: TestLevel;
    purpose?: string;
    product_area?: ProductArea;
    include_freshness?: boolean;
    ref_name?: string;
  }): Promise<ScenarioRecord[]> {
    const search = new URLSearchParams();
    if (params?.mode) search.set("mode", params.mode);
    if (params?.q) search.set("q", params.q);
    if (params?.test_level) search.set("test_level", params.test_level);
    if (params?.purpose) search.set("purpose", params.purpose);
    if (params?.product_area) search.set("product_area", params.product_area);
    if (params?.include_freshness) search.set("include_freshness", "1");
    if (params?.ref_name) search.set("ref_name", params.ref_name);
    const qs = search.toString();
    const res = await apiRequest<{ scenarios: ScenarioRecord[] }>(
      `/api/scenarios${qs ? `?${qs}` : ""}`,
    );
    return res.scenarios;
  },

  async getScenario(scenarioId: string, refName?: string): Promise<ScenarioDetailRecord> {
    const qs = refName ? `?ref_name=${encodeURIComponent(refName)}` : "";
    const res = await apiRequest<{ scenario: ScenarioDetailRecord }>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}${qs}`,
    );
    return res.scenario;
  },

  async getScenarioFreshness(
    scenarioId: string,
    refName = "master",
  ): Promise<ScenarioFreshnessRecord> {
    const res = await apiRequest<{ freshness: ScenarioFreshnessRecord }>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}/freshness?ref_name=${encodeURIComponent(refName)}`,
    );
    return res.freshness;
  },

  getScenarioHistory(
    scenarioId: string,
    params?: {
      sort?: HistorySortKey;
      direction?: SortDirection;
      branch?: string;
      commit?: string;
      verdict?: string;
      lane?: string;
      environment_id?: string;
      include_dirty?: boolean;
      limit?: number;
      offset?: number;
    },
  ): Promise<ScenarioHistoryResponse> {
    const search = new URLSearchParams();
    if (params?.sort) search.set("sort", params.sort);
    if (params?.direction) search.set("direction", params.direction);
    if (params?.branch) search.set("branch", params.branch);
    if (params?.commit) search.set("commit", params.commit);
    if (params?.verdict) search.set("verdict", params.verdict);
    if (params?.lane) search.set("lane", params.lane);
    if (params?.environment_id) search.set("environment_id", params.environment_id);
    if (params?.include_dirty === false) search.set("include_dirty", "0");
    if (params?.limit) search.set("limit", String(params.limit));
    if (params?.offset) search.set("offset", String(params.offset));
    const qs = search.toString();
    return apiRequest<ScenarioHistoryResponse>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}/history${qs ? `?${qs}` : ""}`,
    );
  },

  async getScenarioRegressionSummary(
    scenarioId: string,
    params?: {
      branch?: string;
      environment_id?: string;
      lane?: string;
    },
  ): Promise<ScenarioRegressionSummary> {
    const search = new URLSearchParams();
    if (params?.branch) search.set("branch", params.branch);
    if (params?.environment_id) search.set("environment_id", params.environment_id);
    if (params?.lane) search.set("lane", params.lane);
    const qs = search.toString();
    const res = await apiRequest<{ summary: ScenarioRegressionSummary }>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}/regression-summary${qs ? `?${qs}` : ""}`,
    );
    return res.summary;
  },

  async deleteScenario(
    scenarioId: string,
  ): Promise<{ deleted: boolean; scenario_id: string; removed_runs: number }> {
    return apiRequest<{ deleted: boolean; scenario_id: string; removed_runs: number }>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}`,
      { method: "DELETE" },
    );
  },

  async getVersion(versionId: string): Promise<ScenarioVersionRecord> {
    const res = await apiRequest<{ version: ScenarioVersionRecord }>(
      `/api/versions/${encodeURIComponent(versionId)}`,
    );
    return res.version;
  },

  async createScenarioDraft(
    input: ScenarioDraftInput,
    idempotencyKey?: string,
  ): Promise<SavedScenario> {
    return apiRequest<SavedScenario>("/api/scenarios", {
      method: "POST",
      headers: idempotencyKey ? { "Idempotency-Key": idempotencyKey } : undefined,
      body: JSON.stringify(input),
    });
  },

  async createScenarioVersion(
    scenarioId: string,
    input: Omit<ScenarioDraftInput, "scenario_id">,
    idempotencyKey?: string,
  ): Promise<SavedScenario> {
    return apiRequest<SavedScenario>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}/versions`,
      {
        method: "POST",
        headers: idempotencyKey ? { "Idempotency-Key": idempotencyKey } : undefined,
        body: JSON.stringify(input),
      },
    );
  },

  listRunPage(params: {
    limit: number;
    scenarioId?: string;
    versionId?: string;
    mode?: ScenarioMode;
    query?: string;
    cursor?: string | null;
    signal?: AbortSignal;
  }): Promise<PaginatedRunsResponse> {
    const search = new URLSearchParams({ limit: String(params.limit), view: "summary" });
    if (params?.mode) search.set("mode", params.mode);
    if (params.query) search.set("q", params.query);
    if (params.scenarioId) search.set("scenario_id", params.scenarioId);
    if (params.versionId) search.set("version_id", params.versionId);
    if (params.cursor) search.set("cursor", params.cursor);
    return apiRequest(`/api/runs?${search}`, { signal: params.signal });
  },

  async enqueueRun(input: {
    scenario_id: string;
    version_id?: string;
    environment_id?: string;
    requested_profile?: string;
    requested_lane?: ExecutionLane | null;
    requested_solver_spec?: SolverExecutionSpec | null;
    sweep_param_name?: string | null;
    sweep_param_value?: string | null;
    target_ref_kind?: TargetRefKind | null;
    target_ref?: string | null;
    target_node_id?: string | null;
    target_checkout?: string | null;
    target_commit?: string | null;
    target_dirty?: boolean;
    machine_id?: string | null;
    force_rerun?: boolean;
    provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
    requested_by?: string;
    idempotency_key?: string;
  }): Promise<{
    lab_run_id: string;
    attempt_id: string | null;
    reused: boolean;
    dedup_status: RunDedupStatus;
    run: LabRunRecord;
  }> {
    return apiRequest("/api/runs", {
      method: "POST",
      headers: input.idempotency_key ? { "Idempotency-Key": input.idempotency_key } : undefined,
      body: JSON.stringify(input),
    });
  },

  async checkRunsCache(
    items: readonly {
      scenario_id: string;
      version_id?: string | null;
      target_commit: string | null;
      target_dirty?: boolean;
      requested_profile?: string | null;
    }[],
  ): Promise<Array<{ scenario_id: string } & ValidationCacheLookupResult>> {
    const res = await apiRequest<{
      results: Array<{ scenario_id: string } & ValidationCacheLookupResult>;
    }>("/api/runs/check-cache", {
      method: "POST",
      body: JSON.stringify({ items }),
    });
    return res.results;
  },

  reportRunGitHubIssue(
    labRunId: string,
  ): Promise<{ link: GitHubIssueLinkRecord; run: LabRunRecord | null }> {
    return apiRequest(`/api/runs/${encodeURIComponent(labRunId)}/github-issue`, {
      method: "POST",
      body: JSON.stringify({}),
    });
  },

  async getRun(labRunId: string, signal?: AbortSignal): Promise<LabRunRecord> {
    const res = await apiRequest<{ run: LabRunRecord }>(`/api/runs/${encodeURIComponent(labRunId)}`, { signal });
    return res.run;
  },

  async listAttemptStages(attemptId: string): Promise<AttemptStageRecord[]> {
    const res = await apiRequest<{ stages: AttemptStageRecord[] }>(
      `/api/attempts/${encodeURIComponent(attemptId)}/stages`,
    );
    return res.stages;
  },

  async listAttemptLogs(
    attemptId: string,
    options: { stage?: string; afterId?: number; limit?: number; tailStderr?: boolean } = {},
  ): Promise<AttemptLogEntry[]> {
    const search = new URLSearchParams();
    if (options.stage) search.set("stage", options.stage);
    if (options.tailStderr) search.set("tail_stderr", "1");
    if (options.afterId) search.set("after_id", String(options.afterId));
    if (options.limit) search.set("limit", String(options.limit));
    const qs = search.toString();
    const res = await apiRequest<{ logs: AttemptLogEntry[] }>(
      `/api/attempts/${encodeURIComponent(attemptId)}/logs${qs ? `?${qs}` : ""}`,
    );
    return res.logs;
  },

  liveFrameUrl(attemptId: string, seq?: number): string {
    return `/api/attempts/${encodeURIComponent(attemptId)}/live-frame${seq ? `?seq=${seq}` : ""}`;
  },

  async reconcileAttempt(attemptId: string, input: ReconcileAttemptInput): Promise<LabRunRecord> {
    const res = await apiRequest<{ run: LabRunRecord }>(
      `/api/attempts/${encodeURIComponent(attemptId)}/reconcile`,
      {
        method: "POST",
        body: JSON.stringify(input),
      },
    );
    return res.run;
  },

  async readArtifactText(attemptId: string, relativePath: string): Promise<string> {
    const res = await fetch(this.artifactDownloadUrl(attemptId, relativePath), {
      credentials: "include",
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.text();
  },

  async listProvisionerCheckouts(): Promise<{
    available: boolean;
    reason?: string;
    checkouts: ProvisionerCheckoutInfo[];
    nodes?: RunnerNodeRecord[];
  }> {
    return apiRequest("/api/provisioner/checkouts");
  },

  async listProvisionerBuilds(nodeId?: string): Promise<ProvisionerBuildsResponse> {
    const q = nodeId ? `?node_id=${encodeURIComponent(nodeId)}` : "";
    return apiRequest<ProvisionerBuildsResponse>(`/api/provisioner/builds${q}`);
  },

  async evictProvisionerSlot(
    slotId: string,
    nodeId?: string,
    reason?: string,
  ): Promise<{ ok: boolean; job: ProvisionJobRecord }> {
    return apiRequest(`/api/provisioner/slots/${encodeURIComponent(slotId)}/evict`, {
      method: "POST",
      body: JSON.stringify({
        ...(nodeId ? { node_id: nodeId } : {}),
        ...(reason ? { reason } : {}),
      }),
    });
  },

  async triggerBuildCacheCleanup(
    nodeId?: string,
    maxBuiltVersions?: number,
  ): Promise<{ ok: boolean; job: ProvisionJobRecord }> {
    return apiRequest("/api/provisioner/builds/cleanup", {
      method: "POST",
      body: JSON.stringify({
        ...(nodeId ? { node_id: nodeId } : {}),
        ...(typeof maxBuiltVersions === "number" ? { max_built_versions: maxBuiltVersions } : {}),
      }),
    });
  },

  async runBatch(input: BatchRunRequest, idempotencyKey?: string): Promise<BatchRunResponse> {
    return apiRequest<BatchRunResponse>("/api/runs/batch", {
      method: "POST",
      headers: idempotencyKey ? { "Idempotency-Key": idempotencyKey } : undefined,
      body: JSON.stringify(input),
    });
  },

  async listSuites(): Promise<TestSuiteRecord[]> {
    const res = await apiRequest<{ suites: TestSuiteRecord[] }>("/api/suites");
    return res.suites;
  },

  async createSuite(input: TestSuiteInput): Promise<TestSuiteRecord> {
    const res = await apiRequest<{ suite: TestSuiteRecord }>("/api/suites", {
      method: "POST",
      body: JSON.stringify(input),
    });
    return res.suite;
  },

  async runSuite(
    suiteId: string,
    input: {
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_ref_kind?: TargetRefKind | null;
      target_ref?: string | null;
      target_node_id?: string | null;
      requested_lane?: ExecutionLane | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
    } = {},
  ): Promise<{ suite: TestSuiteRecord; suite_run?: SuiteRunRecord; runs: LabRunRecord[] }> {
    return apiRequest(`/api/suites/${encodeURIComponent(suiteId)}/run`, {
      method: "POST",
      body: JSON.stringify(input),
    });
  },

  async listSuiteRuns(): Promise<SuiteRunRecord[]> {
    const res = await apiRequest<{ suite_runs: SuiteRunRecord[] }>("/api/suite-runs");
    return res.suite_runs;
  },

  async getSuiteRun(suiteRunId: string): Promise<SuiteRunRecord> {
    const res = await apiRequest<{ suite_run: SuiteRunRecord }>(
      `/api/suite-runs/${encodeURIComponent(suiteRunId)}`,
    );
    return res.suite_run;
  },

  async listPipelines(): Promise<TestPipelineRecord[]> {
    const res = await apiRequest<{ pipelines: TestPipelineRecord[] }>("/api/pipelines");
    return res.pipelines;
  },

  async createPipeline(input: TestPipelineInput): Promise<TestPipelineRecord> {
    const res = await apiRequest<{ pipeline: TestPipelineRecord }>("/api/pipelines", {
      method: "POST",
      body: JSON.stringify(input),
    });
    return res.pipeline;
  },

  async startPipelineRun(
    pipelineId: string,
    input: {
      environment_id?: string | null;
      target_checkout?: string | null;
      target_commit?: string | null;
      target_ref_kind?: TargetRefKind | null;
      target_ref?: string | null;
      target_node_id?: string | null;
      target_dirty?: boolean;
      force_rerun?: boolean;
      provision_mode?: "reuse_or_build" | "rebuild" | "none" | null;
    } = {},
  ): Promise<{ pipeline_run: PipelineRunRecord; reused: boolean }> {
    return apiRequest(`/api/pipelines/${encodeURIComponent(pipelineId)}/run`, {
      method: "POST",
      body: JSON.stringify(input),
    });
  },

  async listPipelineRuns(): Promise<PipelineRunRecord[]> {
    const res = await apiRequest<{ pipeline_runs: PipelineRunRecord[] }>("/api/pipeline-runs");
    return res.pipeline_runs;
  },

  async listSchedules(): Promise<ScheduleRecord[]> {
    const res = await apiRequest<{ schedules: ScheduleRecord[] }>("/api/schedules");
    return res.schedules;
  },

  async createSchedule(input: ScheduleInput): Promise<ScheduleRecord> {
    const res = await apiRequest<{ schedule: ScheduleRecord }>("/api/schedules", {
      method: "POST",
      body: JSON.stringify(input),
    });
    return res.schedule;
  },

  async updateSchedule(
    scheduleId: string,
    patch: Partial<ScheduleInput>,
  ): Promise<ScheduleRecord> {
    const res = await apiRequest<{ schedule: ScheduleRecord }>(
      `/api/schedules/${encodeURIComponent(scheduleId)}`,
      {
        method: "PATCH",
        body: JSON.stringify(patch),
      },
    );
    return res.schedule;
  },

  async listScheduleOccurrences(scheduleId: string): Promise<ScheduleOccurrenceRecord[]> {
    const res = await apiRequest<{ occurrences: ScheduleOccurrenceRecord[] }>(
      `/api/schedules/${encodeURIComponent(scheduleId)}/occurrences`,
    );
    return res.occurrences;
  },

  async tickSchedules(): Promise<ScheduleOccurrenceRecord[]> {
    const res = await apiRequest<{ occurrences: ScheduleOccurrenceRecord[] }>(
      "/api/schedules/tick",
      {
        method: "POST",
        body: JSON.stringify({}),
      },
    );
    return res.occurrences;
  },

  async cancelRun(labRunId: string): Promise<LabRunRecord> {
    const res = await apiRequest<{ run: LabRunRecord }>(
      `/api/runs/${encodeURIComponent(labRunId)}/cancel`,
      {
        method: "POST",
        body: JSON.stringify({ requested_by: "operator" }),
      },
    );
    return res.run;
  },

  async listEvents(limit = 60): Promise<AttemptEventRecord[]> {
    const res = await apiRequest<{ events: AttemptEventRecord[] }>(
      `/api/events?limit=${limit}`,
    );
    return res.events;
  },

  async listWorkers(): Promise<WorkerRegistrationRecord[]> {
    const res = await apiRequest<{ workers: WorkerRegistrationRecord[] }>("/api/workers");
    return res.workers;
  },

  async listReferences(): Promise<ReferenceArtifactRecord[]> {
    const res = await apiRequest<{ references: ReferenceArtifactRecord[] }>("/api/references");
    return res.references;
  },

  async registerReference(input: ReferenceArtifactInput): Promise<ReferenceArtifactRecord> {
    const res = await apiRequest<{ reference: ReferenceArtifactRecord }>("/api/references", {
      method: "POST",
      body: JSON.stringify(input),
    });
    return res.reference;
  },

  async getAttemptResult(attemptId: string): Promise<CertifiedAttemptResult> {
    const res = await apiRequest<{ result: CertifiedAttemptResult }>(
      `/api/attempts/${encodeURIComponent(attemptId)}/result`,
    );
    return res.result;
  },

  async listAttemptArtifacts(attemptId: string): Promise<AttemptArtifactRecord[]> {
    const res = await apiRequest<{ artifacts: AttemptArtifactRecord[] }>(
      `/api/attempts/${encodeURIComponent(attemptId)}/artifacts`,
    );
    return res.artifacts;
  },

  artifactDownloadUrl(attemptId: string, relativePath: string): string {
    const encodedPath = relativePath
      .split("/")
      .map((seg) => encodeURIComponent(seg))
      .join("/");
    return `/api/attempts/${encodeURIComponent(attemptId)}/artifacts/${encodedPath}`;
  },

  async getVersionDiff(
    versionId: string,
    againstVersionId?: string | null,
  ): Promise<ScenarioVersionDiffRecord> {
    const qs = againstVersionId ? `?against=${encodeURIComponent(againstVersionId)}` : "";
    const res = await apiRequest<{ diff: ScenarioVersionDiffRecord }>(
      `/api/versions/${encodeURIComponent(versionId)}/diff${qs}`,
    );
    return res.diff;
  },

  async startVersionQualification(
    versionId: string,
    input: { required_passes?: number; requested_by?: string } = {},
  ): Promise<VersionQualificationRecord> {
    const res = await apiRequest<{ qualification: VersionQualificationRecord }>(
      `/api/versions/${encodeURIComponent(versionId)}/verify`,
      {
        method: "POST",
        body: JSON.stringify(input),
      },
    );
    return res.qualification;
  },

  async listVersionQualifications(versionId: string): Promise<VersionQualificationRecord[]> {
    const res = await apiRequest<{ qualifications: VersionQualificationRecord[] }>(
      `/api/versions/${encodeURIComponent(versionId)}/qualifications`,
    );
    return res.qualifications;
  },

  async activateScenarioVersion(
    versionId: string,
    input: {
      expected_previous_version_id?: string | null;
      criteria_review_approved?: boolean;
      actor?: string;
      reason?: string;
    },
  ): Promise<{ scenario: ScenarioDetailRecord; activation: VersionActivationRecord }> {
    return apiRequest(`/api/versions/${encodeURIComponent(versionId)}/activate`, {
      method: "POST",
      body: JSON.stringify({ actor_role: "activator", ...input }),
    });
  },

  async rollbackScenarioVersion(
    scenarioId: string,
    input: {
      target_version_id?: string | null;
      expected_previous_version_id?: string | null;
      actor?: string;
      reason?: string;
    },
  ): Promise<{ scenario: ScenarioDetailRecord; activation: VersionActivationRecord }> {
    return apiRequest(`/api/scenarios/${encodeURIComponent(scenarioId)}/rollback`, {
      method: "POST",
      body: JSON.stringify({ actor_role: "activator", ...input }),
    });
  },

  async getHubUpdateStatus(): Promise<HubUpdateStatusSnapshot> {
    const res = await apiRequest<{ update: HubUpdateStatusSnapshot }>("/api/admin/hub-update/status");
    return res.update;
  },

  async updateHubUpdateSettings(patch: Partial<HubUpdateSettings>): Promise<HubUpdateStatusSnapshot> {
    const res = await apiRequest<{ update: HubUpdateStatusSnapshot }>("/api/admin/hub-update/settings", {
      method: "PATCH",
      body: JSON.stringify(patch),
    });
    return res.update;
  },

  async triggerHubUpdate(): Promise<HubUpdateStatusSnapshot> {
    const res = await apiRequest<{ update: HubUpdateStatusSnapshot }>("/api/admin/hub-update", {
      method: "POST",
      body: JSON.stringify({}),
    });
    return res.update;
  },

  // ── FullMagValid v3: Physical Study Workbench, Planner Matrix, .mx3 Translation, Campaigns & Convergence ──

  async getPlannerCapabilities(): Promise<PlannerCapabilityCell[]> {
    const res = await apiRequest<{ capabilities: PlannerCapabilityCell[] }>(
      "/api/planner/capabilities",
    );
    return res.capabilities;
  },

  async listVersionFiles(versionId: string): Promise<string[]> {
    const res = await apiRequest<{ files: string[] }>(
      `/api/versions/${encodeURIComponent(versionId)}/files`,
    );
    return res.files;
  },

  async readVersionFile(
    versionId: string,
    relPath: string,
  ): Promise<{ readonly relative_path: string; readonly content: string; readonly sha256: string }> {
    const encodedPath = relPath
      .split("/")
      .map((seg) => encodeURIComponent(seg))
      .join("/");
    const res = await apiRequest<{
      file: { readonly relative_path: string; readonly content: string; readonly sha256: string };
    }>(`/api/versions/${encodeURIComponent(versionId)}/files/${encodedPath}`);
    return res.file;
  },

  async translateMx3(mx3Source: string): Promise<Mx3TranslateResponse> {
    const res = await apiRequest<{ translation: Mx3TranslateResponse }>(
      "/api/studies/translate-mx3",
      {
        method: "POST",
        body: JSON.stringify({ mx3_source: mx3Source }),
      },
    );
    return res.translation;
  },

  async renderStudyVariants(
    req: RenderVariantsRequest,
    scenarioId?: string | null,
  ): Promise<RenderVariantsResponse> {
    const url = scenarioId
      ? `/api/studies/${encodeURIComponent(scenarioId)}/render-variants`
      : "/api/studies/render-variants";
    const res = await apiRequest<{ plan: RenderVariantsResponse }>(url, {
      method: "POST",
      body: JSON.stringify(req),
    });
    return res.plan;
  },

  async getStudyOracleReference(
    scenarioId: string,
    versionId?: string | null,
  ): Promise<OracleReferenceResponse> {
    const qs = versionId ? `?version_id=${encodeURIComponent(versionId)}` : "";
    return apiRequest<OracleReferenceResponse>(
      `/api/studies/${encodeURIComponent(scenarioId)}/oracle-reference${qs}`,
    );
  },

  async createStudyCampaign(
    scenarioId: string,
    input: CreateCampaignInput,
  ): Promise<ComparisonCampaignRecord> {
    const res = await apiRequest<{ campaign: ComparisonCampaignRecord }>(
      `/api/studies/${encodeURIComponent(scenarioId)}/campaigns`,
      {
        method: "POST",
        body: JSON.stringify(input),
      },
    );
    return res.campaign;
  },

  async listStudyCampaigns(scenarioId: string, limit = 20, versionId?: string): Promise<ComparisonCampaignRecord[]> {
    const search = new URLSearchParams({ limit: String(limit) });
    if (versionId) search.set("version_id", versionId);
    const res = await apiRequest<{ campaigns: ComparisonCampaignRecord[] }>(
      `/api/studies/${encodeURIComponent(scenarioId)}/campaigns?${search}`,
    );
    return res.campaigns;
  },

  async getCampaignDetail(campaignId: string): Promise<ComparisonCampaignRecord> {
    const res = await apiRequest<{ campaign: ComparisonCampaignRecord }>(
      `/api/campaigns/${encodeURIComponent(campaignId)}`,
    );
    return res.campaign;
  },

  async compareStudyResults(
    scenarioId: string,
    params?: {
      campaignId?: string | null;
      runIds?: readonly string[];
      metric?: string | null;
      baselineRunId?: string | null;
    },
  ): Promise<StudyResultsComparisonResponse> {
    const search = new URLSearchParams();
    if (params?.campaignId) search.set("campaign_id", params.campaignId);
    if (params?.runIds && params.runIds.length > 0) search.set("run_ids", params.runIds.join(","));
    if (params?.metric) search.set("metric", params.metric);
    if (params?.baselineRunId) search.set("baseline_run_id", params.baselineRunId);
    const qs = search.toString();
    const res = await apiRequest<{ comparison: StudyResultsComparisonResponse }>(
      `/api/studies/${encodeURIComponent(scenarioId)}/results/compare${qs ? `?${qs}` : ""}`,
    );
    return res.comparison;
  },

  async getStudyConvergence(
    scenarioId: string,
    params?: { campaignId?: string | null; metric?: string | null },
  ): Promise<StudyConvergenceResponse> {
    const search = new URLSearchParams();
    if (params?.campaignId) search.set("campaign_id", params.campaignId);
    if (params?.metric) search.set("metric", params.metric);
    const qs = search.toString();
    const res = await apiRequest<{ convergence: StudyConvergenceResponse }>(
      `/api/studies/${encodeURIComponent(scenarioId)}/results/convergence${qs ? `?${qs}` : ""}`,
    );
    return res.convergence;
  },

  async getStudyCheckoutTrends(
    scenarioId: string,
    params?: { metric?: string | null; limitCommits?: number; gpuUuid?: string | null },
  ): Promise<StudyCheckoutTrendsResponse> {
    const search = new URLSearchParams();
    if (params?.metric) search.set("metric", params.metric);
    if (params?.limitCommits) search.set("limit_commits", String(params.limitCommits));
    if (params?.gpuUuid) search.set("gpu_uuid", params.gpuUuid);
    const qs = search.toString();
    const res = await apiRequest<{ trends: StudyCheckoutTrendsResponse }>(
      `/api/studies/${encodeURIComponent(scenarioId)}/checkout-trends${qs ? `?${qs}` : ""}`,
    );
    return res.trends;
  },

  async evaluateDraftCriteria(
    scenarioId: string,
    req: DraftCriteriaEvalRequest,
  ): Promise<DraftCriteriaEvalResponse> {
    const res = await apiRequest<{ evaluation: DraftCriteriaEvalResponse }>(
      `/api/studies/${encodeURIComponent(scenarioId)}/evaluate-draft-criteria`,
      {
        method: "POST",
        body: JSON.stringify(req),
      },
    );
    return res.evaluation;
  },

  // ── FullMagValid v4: Mode A / Mode B Interactive UI Stage Recorder ──

  async createUiRecorderSession(input: {
    scenario_id: string;
    base_version_id?: string | null;
    mode?: UiRecorderSessionMode;
    node_id?: string | null;
    environment_id?: string | null;
    target_commit_sha?: string;
    webgl_profile?: WebGlProfile;
    viewport_spec?: string;
    seal_modifier?: UiRecorderSealModifier;
    background_tracking?: UiRecorderBackgroundTracking;
  }): Promise<{ session: UiRecorderSessionRecord; ws_client_path: string }> {
    return apiRequest("/api/ui-recorder/sessions", {
      method: "POST",
      body: JSON.stringify(input),
    });
  },

  async getUiRecorderSession(recorderSessionId: string): Promise<UiRecorderSessionRecord> {
    const res = await apiRequest<{ session: UiRecorderSessionRecord }>(
      `/api/ui-recorder/sessions/${encodeURIComponent(recorderSessionId)}`,
    );
    return res.session;
  },

  async closeUiRecorderSession(recorderSessionId: string): Promise<UiRecorderSessionRecord> {
    const res = await apiRequest<{ session: UiRecorderSessionRecord }>(
      `/api/ui-recorder/sessions/${encodeURIComponent(recorderSessionId)}`,
      { method: "DELETE" },
    );
    return res.session;
  },

  async saveUiRecorderSessionVersion(
    recorderSessionId: string,
    input: {
      title?: string;
      goal?: string;
      ui_seed?: UiSeedSpec | null;
      ui_stages?: readonly UiStageSpec[];
      ui_guardian_policy?: UiGuardianPolicy | null;
      webgl_profile?: WebGlProfile;
      package_files?: Readonly<Record<string, string>>;
      existing_spec_source?: string;
      allow_drop_custom_blocks?: boolean;
      publish_candidate?: boolean;
      close_session?: boolean;
    } = {},
  ): Promise<{
    scenario: ScenarioDetailRecord;
    version: ScenarioVersionRecord;
    compiled_spec: string;
    preserved_block_ids: readonly string[];
    session: UiRecorderSessionRecord;
  }> {
    return apiRequest(
      `/api/ui-recorder/sessions/${encodeURIComponent(recorderSessionId)}/save-version`,
      {
        method: "POST",
        body: JSON.stringify(input),
      },
    );
  },

  async resetExecutionHistory(): Promise<{
    ok: boolean;
    report: {
      deleted_counts: Record<string, number>;
      removed_artifact_entries: number;
      db_size_before_bytes: number | null;
      db_size_after_bytes: number | null;
    };
  }> {
    return apiRequest("/api/admin/maintenance/reset-history", {
      method: "POST",
      body: JSON.stringify({ confirm: "RESET_EXECUTION_HISTORY" }),
    });
  },
};
