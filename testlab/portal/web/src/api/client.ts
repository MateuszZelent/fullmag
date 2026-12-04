import type {
  AttemptArtifactRecord,
  AttemptEventRecord,
  CertifiedAttemptResult,
  EnvironmentRecord,
  LabRunRecord,
  PortalStatusSnapshot,
  ReferenceArtifactInput,
  ReferenceArtifactRecord,
  ScenarioDetailRecord,
  ScenarioDraftInput,
  ScenarioMode,
  ScenarioRecord,
  ScenarioVersionDiffRecord,
  ScenarioVersionRecord,
  ValidationIssue,
  VersionActivationRecord,
  VersionQualificationRecord,
  WorkerRegistrationRecord,
} from "@testlab/contracts";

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
    ...init,
    headers: {
      Accept: "application/json",
      ...(init?.body ? { "Content-Type": "application/json" } : {}),
      ...(init?.headers ?? {}),
    },
  });

  const text = await response.text();
  const parsed = text ? (JSON.parse(text) as Record<string, unknown>) : {};

  if (!response.ok) {
    throw new ApiClientError(
      response.status,
      typeof parsed.code === "string" ? parsed.code : "API_ERROR",
      typeof parsed.error === "string" ? parsed.error : `HTTP ${response.status}`,
      Array.isArray(parsed.issues) ? (parsed.issues as ValidationIssue[]) : [],
    );
  }

  return parsed as T;
}

export const testlabApi = {
  getStatus(): Promise<PortalStatusSnapshot> {
    return apiRequest<PortalStatusSnapshot>("/api/status");
  },

  async listEnvironments(): Promise<EnvironmentRecord[]> {
    const res = await apiRequest<{ environments: EnvironmentRecord[] }>("/api/environments");
    return res.environments;
  },

  async listScenarios(params?: { mode?: ScenarioMode; q?: string }): Promise<ScenarioRecord[]> {
    const search = new URLSearchParams();
    if (params?.mode) search.set("mode", params.mode);
    if (params?.q) search.set("q", params.q);
    const qs = search.toString();
    const res = await apiRequest<{ scenarios: ScenarioRecord[] }>(
      `/api/scenarios${qs ? `?${qs}` : ""}`,
    );
    return res.scenarios;
  },

  async getScenario(scenarioId: string): Promise<ScenarioDetailRecord> {
    const res = await apiRequest<{ scenario: ScenarioDetailRecord }>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}`,
    );
    return res.scenario;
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
  ): Promise<ScenarioDetailRecord> {
    const res = await apiRequest<{ scenario: ScenarioDetailRecord }>("/api/scenarios", {
      method: "POST",
      headers: idempotencyKey ? { "Idempotency-Key": idempotencyKey } : undefined,
      body: JSON.stringify(input),
    });
    return res.scenario;
  },

  async createScenarioVersion(
    scenarioId: string,
    input: Omit<ScenarioDraftInput, "scenario_id">,
    idempotencyKey?: string,
  ): Promise<ScenarioDetailRecord> {
    const res = await apiRequest<{ scenario: ScenarioDetailRecord }>(
      `/api/scenarios/${encodeURIComponent(scenarioId)}/versions`,
      {
        method: "POST",
        headers: idempotencyKey ? { "Idempotency-Key": idempotencyKey } : undefined,
        body: JSON.stringify(input),
      },
    );
    return res.scenario;
  },

  async listRuns(params?: { mode?: ScenarioMode }): Promise<LabRunRecord[]> {
    const search = new URLSearchParams();
    if (params?.mode) search.set("mode", params.mode);
    const qs = search.toString();
    const res = await apiRequest<{ runs: LabRunRecord[] }>(`/api/runs${qs ? `?${qs}` : ""}`);
    return res.runs;
  },

  async enqueueRun(input: {
    scenario_id: string;
    version_id?: string;
    environment_id?: string;
    requested_profile?: string;
    requested_by?: string;
    idempotency_key?: string;
  }): Promise<{ lab_run_id: string; attempt_id: string | null; reused: boolean; run: LabRunRecord }> {
    return apiRequest("/api/runs", {
      method: "POST",
      headers: input.idempotency_key ? { "Idempotency-Key": input.idempotency_key } : undefined,
      body: JSON.stringify(input),
    });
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
};
