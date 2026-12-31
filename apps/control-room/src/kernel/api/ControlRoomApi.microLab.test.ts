import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { microLabModule } from "../remote/microLabModule";

import { ControlRoomApi } from "./ControlRoomApi";
import { RequestDiagnosticsController } from "./RequestDiagnosticsController";

const cliToken = "test-only-cli-credential";
const handle = "deadbeef-0000-4000-8000-0123456789ab";
const identity = { user_id: 17, username: "test-user", expires_at_ms: 2_000_000_000_000 };

describe("MicroLab through the Fullmag API", () => {
  beforeEach(() => {
    microLabModule.applyDeviceStatus({ available: false, host_token_saved: false, can_resume: false });
    microLabModule.setEnabled(true);
  });
  afterEach(() => {
    microLabModule.applyDeviceStatus({ available: false, host_token_saved: false, can_resume: false });
    microLabModule.setEnabled(false);
  });

  it("plans a single multi-node computation without reserving or enqueuing a worker", async () => {
    const plan = {
      operation: "plan_cpu_mpi", mode: "pcss_runner", project_id: null,
      partition: "standard", num_gpus: 0, max_workers: 1,
      allocation: {
        schema: "fullmag.microlab.cpu_mpi.v1", nodes: 2, ranks_per_node: 2,
        threads_per_rank: 8, memory_mib_per_node: 65536, fabric: "infiniband_required",
      },
    } as const;
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      Response.json({
        operation: plan.operation, mode: plan.mode, project_id: null,
        partition: plan.partition, allocation: plan.allocation, max_workers: 1,
        allocation_sha256: "d153f4f41de9c0ab29397f7660fd39254d72869ee0c9bccef89ac2df5c6257c7",
        budget: { ranks: 4, solver_cpus: 32, allocated_cpus: 40, allocated_cpus_per_node: 20,
          slurm_cpus_per_task: 10, memory_mib: 131072, concurrent_nodes: 2 },
        can_submit: false, reasons: ["MPI_RUNTIME_UNQUALIFIED"],
      }, { headers: { "x-api-contract-version": "1.0.0" } }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    const reply = await api.microLab.queue(handle, plan);
    if (reply.operation !== "plan_cpu_mpi") throw new Error("Unexpected queue operation");
    expect(reply.can_submit).toBe(false);
    expect(reply.budget.ranks).toBe(4);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
    const [url, init] = fetchImpl.mock.calls[0]!;
    expect(String(url)).toBe("http://localhost:3217/v2/platform/microlab/queue");
    expect(init?.method).toBe("POST");
    expect(new Headers(init?.headers).get("x-fullmag-microlab-session")).toBe(handle);
    expect(init?.cache).toBe("no-store");
    expect(await new Response(init?.body).json()).toEqual(plan);
  });

  it("uses only the local runner resources and preserves the reservation identity on retry", async () => {
    const headers = { "x-api-contract-version": "1.0.0" };
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      Response.json({ protocol: 2, items: [], before: null }, { headers }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    const runner = api.microLab.runners;
    const id = "39b30bd5-d2c4-4628-921c-2e452572f1d8";
    const body = {
      request_id: "ed10d774-ad1d-4497-9c29-e4d3c81e7cd1", name: "CPU runner",
      project_id: 42, partition: "standard" as const, num_cpus: 10, memory_gb: 24,
      time_limit: "00:30:00", idle_seconds: 900,
      expected_release: "5024469635cc-23e0d22e34717700d49f",
      expected_sif_sha256: "cd8cda6cdcec029d071a920cfb0a3dc2dc2f82b436e251a7308f20ce9208c168",
    };
    await runner.list(handle);
    await runner.readiness(handle, 42, "standard");
    await runner.reserve(handle, body);
    await runner.reserve(handle, body);
    await runner.detail(handle, id);
    await runner.log(handle, id, "9001");
    await runner.control(handle, id, { action: "release", request_id: crypto.randomUUID() });
    const calls = fetchImpl.mock.calls;
    expect(calls.map(([url, opts]) => [opts?.method, new URL(String(url)).pathname])).toEqual([
      ["GET", "/v2/platform/microlab/runners"],
      ["GET", "/v2/platform/microlab/runners/readiness"],
      ["POST", "/v2/platform/microlab/runners"],
      ["POST", "/v2/platform/microlab/runners"],
      ["GET", `/v2/platform/microlab/runners/${id}`],
      ["GET", `/v2/platform/microlab/runners/${id}/log`],
      ["POST", `/v2/platform/microlab/runners/${id}/control`],
    ]);
    for (const [url, opts] of calls) {
      expect(new URL(String(url)).origin).toBe("http://localhost:3217");
      expect(String(url)).not.toContain(handle);
      expect(new Headers(opts?.headers).get("x-fullmag-microlab-session")).toBe(handle);
    }
    for (const index of [2, 3]) expect(await new Response(calls[index][1]?.body).json()).toEqual(body);
    expect(await new Response(calls[2][1]?.body).json()).toMatchObject({
      expected_release: body.expected_release,
      expected_sif_sha256: body.expected_sif_sha256,
    });
    microLabModule.setEnabled(false);
    await expect(runner.reserve(handle, body)).rejects.toMatchObject({ status: 403 });
    expect(fetchImpl).toHaveBeenCalledTimes(7);
  });

  it("omits a personal project from readiness and sends null when reserving", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      Response.json({}, { headers: { "x-api-contract-version": "1.0.0" } }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    await api.microLab.runners.readiness(handle, null, "standard");
    const body = { request_id: crypto.randomUUID(), project_id: null, partition: "standard" as const,
      name: "Personal", num_cpus: 10, memory_gb: 24, time_limit: "00:30:00", idle_seconds: 300 };
    await api.microLab.runners.reserve(handle, body);
    const [[url], [, request]] = fetchImpl.mock.calls;
    expect(new URL(String(url)).searchParams.has("project_id")).toBe(false);
    expect(new URL(String(url)).searchParams.get("partition")).toBe("standard");
    expect(await new Response(request?.body).json()).toEqual(body);
  });

  it("blocks MicroLab operations when disabled while allowing local session cleanup", async () => {
    microLabModule.setEnabled(false);
    const fetchImpl = vi.fn(async () =>
      Response.json({ signed_out: true }, { headers: { "x-api-contract-version": "1.0.0" } }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    await expect(api.microLab.signIn(cliToken)).rejects.toMatchObject({ status: 403 });
    await expect(api.microLab.check(handle)).rejects.toMatchObject({ status: 403 });
    expect(fetchImpl).not.toHaveBeenCalled();
    await api.microLab.signOut(handle);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it("probes only an enabled same-origin loopback client for a device grant", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      new Response(null, { status: 204, headers: { "x-api-contract-version": "1.0.0" } }));
    const baseUrl = "http://127.0.0.1:3281";
    vi.stubGlobal("window", { location: new URL(baseUrl) });
    try {
      const current = new ControlRoomApi({ baseUrl, fetchImpl });
      const foreign = new ControlRoomApi({ baseUrl: "http://127.0.0.1:3282", fetchImpl, allowLocalAuthoringPin: true });
      await expect(foreign.microLab.deviceLogin()).resolves.toBeNull();
      microLabModule.setEnabled(false);
      await expect(current.microLab.deviceLogin()).rejects.toMatchObject({ status: 403 });
      expect(fetchImpl).not.toHaveBeenCalled();
      microLabModule.setEnabled(true);
      await expect(current.microLab.deviceLogin()).resolves.toBeNull();
      expect(fetchImpl).toHaveBeenCalledTimes(1);
      const [, init] = fetchImpl.mock.calls[0]!;
      expect(init?.method).toBe("POST");
      expect(await new Response(init?.body).json()).toEqual({ device_login: true });
    } finally {
      vi.unstubAllGlobals();
    }
  });


  it("reads and updates shared profile preferences while disabled only from its same-origin loopback", async () => {
    const baseUrl = "http://127.0.0.1:3281";
    const preferences = {
      module_enabled: false,
      remember_on_host: true,
      auto_sign_in: false,
      profile_revision: "a".repeat(32),
    };
    const status = { available: true, host_token_saved: true, can_resume: true, preferences };
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      Response.json(status, { headers: { "x-api-contract-version": "1.0.0" } }));
    vi.stubGlobal("window", { location: new URL(baseUrl) });
    try {
      microLabModule.setEnabled(false);
      const current = new ControlRoomApi({ baseUrl, fetchImpl });
      const foreign = new ControlRoomApi({ baseUrl: "http://127.0.0.1:3282", fetchImpl, allowLocalAuthoringPin: true });
      await expect(current.microLab.device()).resolves.toEqual(status);
      await expect(foreign.microLab.device()).resolves.toMatchObject({ available: false });
      await expect(current.microLab.configureDevice({ ...preferences, module_enabled: true })).resolves.toEqual(status);
      expect(fetchImpl.mock.calls.map(([, init]) => init?.method)).toEqual(["GET", "PUT"]);
      expect(await new Response(fetchImpl.mock.calls[1]?.[1]?.body).json()).toEqual({
        ...preferences,
        module_enabled: true,
      });
      expect(microLabModule.getSnapshot()).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps Fullmag auth separate and sends only the handle after login", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      const result = init?.method === "POST"
        ? { ...identity, session_handle: handle }
        : init?.method === "GET" ? identity : { signed_out: true };
      return Response.json(result, { headers: { "x-api-contract-version": "1.0.0" } });
    });
    const diagnostics = new RequestDiagnosticsController();
    const api = new ControlRoomApi({
      baseUrl: "http://localhost:3217",
      authToken: "fullmag-test",
      diagnostics,
      fetchImpl,
    });
    const login = await api.microLab.signIn(cliToken);
    expect(login).toEqual({ ...identity, session_handle: handle });
    expect(await api.microLab.check(login.session_handle)).toEqual(identity);
    await api.microLab.signOut(login.session_handle);
    expect(fetchImpl.mock.calls.map(([, init]) => init?.method)).toEqual(["POST", "GET", "DELETE"]);
    expect(diagnostics.list().length).toBeGreaterThan(0);
    for (const secret of [cliToken, handle, "fullmag-test"]) {
      expect(JSON.stringify(diagnostics.list())).not.toContain(secret);
    }
    for (const [url, init] of fetchImpl.mock.calls) {
      expect(String(url)).toBe("http://localhost:3217/v2/platform/microlab/session");
      const headers = new Headers(init?.headers);
      expect(headers.get("authorization")).toBe("Bearer fullmag-test");
      expect(headers.get("x-fullmag-session-scope")).toBeNull();
      expect(init?.redirect).toBe("error");
      expect(init?.cache).toBe("no-store");
      if (init?.method === "POST") {
        expect(headers.has("x-fullmag-microlab-session")).toBe(false);
        expect(await new Response(init.body).json()).toEqual({ cli_token: cliToken });
      } else {
        expect(init?.body).toBeUndefined();
        expect(headers.get("x-fullmag-microlab-session")).toBe(handle);
      }
    }
  });

  it("reads Fullmag activity through a single authenticated, uncached GET", async () => {
    const data = { sessions: [], tasks: [], tasks_available: false };
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      Response.json(data, { headers: { "x-api-contract-version": "1.0.0" } }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    expect(await api.microLab.workspace(handle)).toEqual(data);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
    const [url, init] = fetchImpl.mock.calls[0]!;
    expect(String(url)).toBe("http://localhost:3217/v2/platform/microlab/workspace");
    expect(init).toMatchObject({ method: "GET", cache: "no-store", redirect: "error" });
    expect(new Headers(init?.headers).get("x-fullmag-microlab-session")).toBe(handle);
    microLabModule.setEnabled(false);
    await expect(api.microLab.workspace(handle)).rejects.toMatchObject({ status: 403 });
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it.each(["https://other.invalid", "http://localhost:3434"])(
    "does not forward credentials to an explicitly remote Fullmag connection (%s)",
    async (baseUrl) => {
      const fetchImpl = vi.fn();
      const api = new ControlRoomApi({ baseUrl, fetchImpl, allowLocalAuthoringPin: false, allowLocalBridgeCapability: false });
      expect(api.microLab.available()).toBe(false);
      await expect(api.microLab.signIn(cliToken)).rejects.toMatchObject({ status: 403 });
      await expect(api.microLab.check(handle)).rejects.toMatchObject({ status: 403 });
      await expect(api.microLab.workspace(handle)).rejects.toMatchObject({ status: 403 });
      await expect(api.microLab.signOut(handle)).rejects.toMatchObject({ status: 403 });
      expect(fetchImpl).not.toHaveBeenCalled();
    },
  );
});

it("sends a queue command and a binary read through the local handle without exposing the worker grant", async () => {
  microLabModule.setEnabled(true);
  try {
    const headers = {"x-api-contract-version":"1.0.0"};
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      expect(new Headers(init?.headers).get("x-fullmag-microlab-session")).toBe(handle);
      expect(init?.redirect).toBe("error");
      expect(init?.cache).toBe("no-store");
      return String(_url).endsWith("/chunk")
        ? new Response(new Uint8Array([0,255]), {headers:{...headers,"content-type":"application/octet-stream"}})
        : Response.json({operation:"catalog",enabled:true,projects:[],workers:[]},{headers});
    });
    const api = new ControlRoomApi({baseUrl:"http://localhost:3217",fetchImpl});
    expect(await api.microLab.queue(handle, {operation:"catalog"})).toMatchObject({enabled:true});
    const bytes=await api.microLab.chunk(handle,{task_id:1,version:"a".repeat(64),path:"results/c",offset:0});
    expect(new Uint8Array(bytes)).toEqual(new Uint8Array([0,255]));
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    microLabModule.setEnabled(false);
    await expect(api.microLab.queue(handle,{operation:"catalog"})).rejects.toMatchObject({status:403});
  } finally { microLabModule.setEnabled(false); }
});

it("supports device status, remember_on_host sign-in, explicit device resume, and signed-out forget_host cleanup", async () => {
  microLabModule.setEnabled(true);
  const baseUrl = "http://127.0.0.1:3241";
  vi.stubGlobal("window", { location: new URL(baseUrl) });
  try {
    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      const target = String(url);
      const headers = { "x-api-contract-version": "1.0.0" };
      if (target.endsWith("/v2/platform/microlab/device")) {
        return Response.json(
          { available: true, host_token_saved: true, can_resume: true },
          { headers },
        );
      }
      if (init?.method === "DELETE") {
        return new Response(null, { status: 204, headers });
      }
      return Response.json(
        { ...identity, session_handle: handle, host_token_saved: true },
        { headers },
      );
    });
    const api = new ControlRoomApi({ baseUrl, fetchImpl });

    expect(await api.microLab.device()).toEqual({
      available: true,
      host_token_saved: true,
      can_resume: true,
    });

    const signedIn = await api.microLab.signIn(cliToken, { rememberOnHost: true });
    expect(signedIn.host_token_saved).toBe(true);
    expect(await new Response(fetchImpl.mock.calls[1]![1]?.body).json()).toEqual({
      cli_token: cliToken,
      remember_on_host: true,
    });

    await api.microLab.deviceLogin({ explicit: true });
    expect(await new Response(fetchImpl.mock.calls[2]![1]?.body).json()).toEqual({
      device_login: true,
      explicit: true,
    });

    await api.microLab.signOut(null, { forgetHost: true });
    const [deleteUrl, deleteInit] = fetchImpl.mock.calls[3]!;
    expect(String(deleteUrl)).toBe(`${baseUrl}/v2/platform/microlab/session?forget_host=true`);
    expect(new Headers(deleteInit?.headers).has("x-fullmag-microlab-session")).toBe(false);
  } finally {
    vi.unstubAllGlobals();
    microLabModule.setEnabled(false);
  }
});

it("manages parallel headless sweep pools with strict opt-in and GPU partition fail-closed enforcement", async () => {
  microLabModule.setEnabled(true);
  try {
    const headers = { "x-api-contract-version": "1.0.0" };
    const poolDetail = {
      pool_id: "pool-01",
      name: "B_ext Eigenmodes",
      status: "running" as const,
      project_id: 4,
      partition: "proxima" as const,
      requested_device: "gpu" as const,
      max_workers: 4,
      num_cpus: 8,
      memory_gb: 32,
      time_limit: "02:00:00",
      total_tasks: 2,
      completed_tasks: 1,
      running_tasks: 1,
      failed_tasks: 0,
      queued_tasks: 0,
      output_directory: "/user-data/pools/pool-01",
      workers: [{ slot: 0, task_id: 501, status: "running", current_shard_id: "b_01" }],
      shards: [
        { shard_id: "b_00", label: "B=0.10 T", status: "completed" as const, attempts: 1, output_files: [] },
        { shard_id: "b_01", label: "B=0.20 T", status: "running" as const, attempts: 1, output_files: [] },
      ],
      created_at_ms: 1_700_000_000_000,
      updated_at_ms: 1_700_000_005_000,
    };

    const fetchImpl = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      const target = String(url);
      expect(new Headers(init?.headers).get("x-fullmag-microlab-session")).toBe(handle);
      if (target.endsWith("/v2/platform/microlab/pools") && init?.method === "GET") {
        return Response.json({ pools: [poolDetail] }, { headers });
      }
      return Response.json(poolDetail, { status: init?.method === "POST" && target.endsWith("/pools") ? 201 : 200, headers });
    });
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });

    // Fail-closed before network if requested_device === "gpu" on CPU-only partition
    await expect(
      api.microLab.createPool(handle, {
        name: "Invalid GPU on CPU",
        project_id: 4,
        partition: "proxima-cpu",
        max_workers: 2,
        num_cpus: 4,
        memory_gb: 16,
        time_limit: "01:00:00",
        requested_device: "gpu",
        tasks: [{ shard_id: "s0", label: "s0", script_source: "print(1)" }],
      }),
    ).rejects.toMatchObject({ status: 400, code: "microlab_gpu_partition_required" });
    expect(fetchImpl).not.toHaveBeenCalled();

    const created = await api.microLab.createPool(handle, {
      name: "B_ext Eigenmodes",
      project_id: 4,
      partition: "proxima",
      max_workers: 4,
      num_cpus: 8,
      memory_gb: 32,
      time_limit: "02:00:00",
      requested_device: "gpu",
      tasks: [{ shard_id: "b_00", label: "B=0.10 T", script_source: "print(1)" }],
    });
    expect(created.pool_id).toBe("pool-01");

    const listed = await api.microLab.listPools(handle);
    expect(listed.pools).toHaveLength(1);

    const detail = await api.microLab.getPool(handle, "pool-01");
    expect(detail.shards).toHaveLength(2);

    const controlled = await api.microLab.controlPool(handle, "pool-01", "pause");
    expect(controlled.pool_id).toBe("pool-01");
    expect(String(fetchImpl.mock.calls[3]?.[0])).toBe(
      "http://localhost:3217/v2/platform/microlab/pools/pool-01/control",
    );

    microLabModule.setEnabled(false);
    await expect(api.microLab.listPools(handle)).rejects.toMatchObject({ status: 403 });
  } finally {
    microLabModule.setEnabled(false);
  }
});

it("gates Remote Engine PCSS reservations and enforces GPU fail-closed before network", async () => {
  microLabModule.setEnabled(true);
  try {
    const headers = { "x-api-contract-version": "1.0.0" };
    const fetchImpl = vi.fn(async (url: RequestInfo | URL) => {
      const target = String(url);
      if (target.endsWith("/remote-engine/catalog")) {
        return Response.json(
          {
            schema_version: "fullmag.compute_stage_routing_catalog.v1",
            groups: [],
            compute_stages: [],
            pipeline_input_nodes: [],
            reserved_duration_presets_minutes: [30, 10080],
            min_reserved_minutes: 30,
            max_reserved_minutes: 10080,
          },
          { headers },
        );
      }
      return Response.json(
        {
          reservation_id: "res-01",
          name: "Warm GPU",
          project_id: 9,
          partition: "proxima",
          requested_device: "gpu",
          num_cpus: 8,
          memory_gb: 32,
          duration_minutes: 240,
          time_limit: "04:00:00",
          idle_auto_release_minutes: 60,
          status: "provisioning",
          cached_assets_count: 0,
          cached_bytes: 0,
          jwt_auto_refresh_ready: true,
          warnings: [],
          created_at_ms: 1,
          updated_at_ms: 1,
        },
        { status: 201, headers },
      );
    });
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });

    // GPU on CPU partition fails closed before sending HTTP
    await expect(
      api.microLab.remoteEngine.createReservation(handle, {
        name: "Invalid",
        project_id: 9,
        partition: "standard",
        requested_device: "gpu",
        num_cpus: 4,
        memory_gb: 16,
        duration_minutes: 240,
      }),
    ).rejects.toMatchObject({ status: 400, code: "microlab_gpu_partition_required" });
    expect(fetchImpl).not.toHaveBeenCalled();

    const lease = await api.microLab.remoteEngine.createReservation(handle, {
      name: "Warm GPU",
      project_id: 9,
      partition: "proxima",
      requested_device: "gpu",
      num_cpus: 8,
      memory_gb: 32,
      duration_minutes: 240,
    });
    expect(lease.reservation_id).toBe("res-01");

    // Disabled MicroLab blocks remote reservation creation while still allowing static local catalog read
    microLabModule.setEnabled(false);
    await expect(
      api.microLab.remoteEngine.createReservation(handle, {
        name: "Blocked",
        project_id: 9,
        partition: "proxima",
        requested_device: "gpu",
        num_cpus: 8,
        memory_gb: 32,
        duration_minutes: 60,
      }),
    ).rejects.toMatchObject({ status: 403 });
    const catalog = await api.microLab.remoteEngine.catalog();
    expect(catalog.min_reserved_minutes).toBe(30);
    expect(catalog.max_reserved_minutes).toBe(10080);
  } finally {
    microLabModule.setEnabled(false);
  }
});
