import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import http from "node:http";

const host = process.env.TARGET_HOST ?? "0.0.0.0";
const port = Number(process.env.TARGET_PORT ?? "8080");
const softwareVersion = process.env.TARGET_SOFTWARE_VERSION ?? "neutral-target-app/0.2.0";

const executionsBySession = new Map();
const executionsById = new Map();

const INDEX_HTML = `<!doctype html>
<html lang="pl">
  <head>
    <meta charset="utf-8" />
    <title>Neutralna aplikacja testowa TestLab</title>
    <style>
      body { font-family: system-ui, sans-serif; background: #1e1e2e; color: #cdd6f4; margin: 32px; }
      .panel { max-width: 680px; background: #181825; border: 1px solid #313244; border-radius: 12px; padding: 20px; }
      .row { display: flex; gap: 10px; flex-wrap: wrap; margin: 16px 0; }
      button { background: #89b4fa; color: #11111b; border: 0; border-radius: 8px; padding: 10px 14px; font-weight: 600; cursor: pointer; }
      button.secondary { background: #45475a; color: #cdd6f4; }
      .result { margin-top: 16px; padding: 12px; border-radius: 8px; background: #11111b; border: 1px solid #45475a; }
      .hidden { display: none; }
    </style>
  </head>
  <body>
    <div class="panel">
      <h1>Neutralna aplikacja testowa (Etap 2)</h1>
      <p>Izolowany cel wewnętrzny dla testów <code>interface_only</code> oraz <code>interface_and_solver</code>.</p>
      <div class="row">
        <button type="button" data-testid="action-under-test" id="btn-ui">Akcja UI (bez solvera)</button>
        <button type="button" data-testid="run-solver-action" id="btn-solver">Uruchom obliczenie solvera</button>
        <button type="button" class="secondary" data-testid="fake-solver-action" id="btn-fake">Pozorna akcja (bez wywołania solvera)</button>
      </div>
      <div id="result-box" class="result hidden" data-testid="observed-result"></div>
      <div id="exec-meta" style="margin-top:8px;font-family:monospace;font-size:12px;" data-testid="execution-id"></div>
    </div>
    <script>
      const box = document.getElementById("result-box");
      const meta = document.getElementById("exec-meta");

      document.getElementById("btn-ui").addEventListener("click", () => {
        box.textContent = "Operacja UI zakończona";
        box.classList.remove("hidden");
        meta.textContent = "ui-only";
      });

      document.getElementById("btn-fake").addEventListener("click", () => {
        box.textContent = "Zakończono lokalnie bez uruchomienia solvera";
        box.classList.remove("hidden");
        meta.textContent = "no-solver-execution";
      });

      document.getElementById("btn-solver").addEventListener("click", async () => {
        box.textContent = "Obliczenie w toku...";
        box.classList.remove("hidden");
        const res = await fetch("/api/compute", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ profile: "solver-cpu-default", scalar_input: 1.0 })
        });
        const data = await res.json();
        box.textContent = "Obliczenie zakończone: " + data.result_summary.scalar_value;
        meta.textContent = data.target_execution_id;
      });
    </script>
  </body>
</html>`;

async function runNeutralCompute(profile, scalarInput) {
  const targetExecutionId = `exec_ui_${randomUUID().replace(/-/g, "").slice(0, 12)}`;
  const startNs = process.hrtime.bigint();

  const pyCode = `
import json, math, resource, sys
val = float(sys.argv[1])
_ = sum(math.sin(i * 0.001) ** 2 + math.cos(i * 0.001) ** 2 for i in range(25000))
u = resource.getrusage(resource.RUSAGE_SELF)
print(json.dumps({
  "scalar_value": round(val, 6),
  "unit": "1",
  "cpu_time_s": round(u.ru_utime + u.ru_stime, 6),
  "ram_peak_bytes": int(u.ru_maxrss * 1024)
}))
`.trim();

  const output = await new Promise((resolve, reject) => {
    const child = spawn("python3", ["-c", pyCode, String(scalarInput)], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    const out = [];
    const err = [];
    child.stdout.on("data", (c) => out.push(c));
    child.stderr.on("data", (c) => err.push(c));
    child.on("error", reject);
    child.on("close", (code) => {
      if (code !== 0) {
        reject(new Error(Buffer.concat(err).toString("utf8") || `exit ${code}`));
      } else {
        resolve(JSON.parse(Buffer.concat(out).toString("utf8").trim()));
      }
    });
  });

  const solverDurationMs = Math.max(
    1,
    Math.round(Number((process.hrtime.bigint() - startNs) / 1_000_000n)),
  );
  const cpuPct = Number(
    (((output.cpu_time_s ?? 0.01) / Math.max(0.001, solverDurationMs / 1000)) * 100).toFixed(2),
  );

  const telemetryRows = [
    {
      t_ms: solverDurationMs,
      metric: "solver_duration_ms",
      scope: "process",
      value: solverDurationMs,
      unit: "ms",
    },
    {
      t_ms: solverDurationMs,
      metric: "cpu_time_s",
      scope: "process",
      value: output.cpu_time_s,
      unit: "s",
    },
    {
      t_ms: solverDurationMs,
      metric: "ram_peak_bytes",
      scope: "process",
      value: output.ram_peak_bytes,
      unit: "bytes",
    },
  ];

  return {
    target_execution_id: targetExecutionId,
    status: "completed",
    resolved_profile: profile,
    solver_duration_ms: solverDurationMs,
    result_summary: {
      schema: "testlab.neutral-result.v1",
      scalar_value: output.scalar_value,
      unit: output.unit,
    },
    telemetry_rows: telemetryRows,
    telemetry_summary: {
      target_execution_id: targetExecutionId,
      requested_profile: profile,
      resolved_profile: profile,
      telemetry_profile_version: "telemetry/v1-cpu",
      telemetry_complete: true,
      missing_required_metrics: [],
      cpu_time_s: output.cpu_time_s,
      cpu_avg_pct: cpuPct,
      cpu_peak_pct: cpuPct,
      ram_peak_bytes: output.ram_peak_bytes,
      gpu_device_id: null,
      gpu_driver_version: null,
      gpu_avg_util_pct: null,
      gpu_peak_util_pct: null,
      vram_peak_bytes: null,
      telemetry_jsonl_path: "telemetry.jsonl",
      telemetry_jsonl_sha256: null,
    },
    finished_at: new Date().toISOString(),
  };
}

function sendJson(res, status, data) {
  const payload = JSON.stringify(data);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(payload),
    "Cache-Control": "no-store",
  });
  res.end(payload);
}

const server = http.createServer((req, res) => {
  void (async () => {
    try {
      const url = new URL(req.url ?? "/", "http://localhost");
      const method = (req.method ?? "GET").toUpperCase();

      if (method === "GET" && url.pathname === "/") {
        res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
        res.end(INDEX_HTML);
        return;
      }

      if (method === "GET" && url.pathname === "/api/health") {
        sendJson(res, 200, {
          status: "ok",
          service: "neutral-target-app",
          version: softwareVersion,
        });
        return;
      }

      if (method === "POST" && url.pathname === "/api/compute") {
        const chunks = [];
        for await (const c of req) chunks.push(c);
        const raw = Buffer.concat(chunks).toString("utf8").trim();
        const body = raw ? JSON.parse(raw) : {};
        const sessionId = String(req.headers["x-testlab-session"] ?? "").trim();
        const profile = typeof body.profile === "string" ? body.profile : "solver-cpu-default";
        const scalarInput = typeof body.scalar_input === "number" ? body.scalar_input : 1.0;

        const execution = await runNeutralCompute(profile, scalarInput);
        executionsById.set(execution.target_execution_id, execution);
        if (sessionId) {
          executionsBySession.set(sessionId, execution);
        }
        sendJson(res, 200, execution);
        return;
      }

      if (method === "GET" && url.pathname === "/api/testlab/executions/latest") {
        const session = url.searchParams.get("session") ?? "";
        const execution = session ? (executionsBySession.get(session) ?? null) : null;
        sendJson(res, 200, { execution });
        return;
      }

      const byIdMatch = url.pathname.match(/^\/api\/testlab\/executions\/([^/]+)$/);
      if (method === "GET" && byIdMatch) {
        const execution = executionsById.get(byIdMatch[1]) ?? null;
        if (!execution) {
          sendJson(res, 404, { error: "Execution not found" });
          return;
        }
        sendJson(res, 200, { execution });
        return;
      }

      sendJson(res, 404, { error: "Not found" });
    } catch (error) {
      sendJson(res, 500, {
        error: error instanceof Error ? error.message : String(error),
      });
    }
  })();
});

server.listen(port, host, () => {
  console.log(JSON.stringify({ event: "neutral_target.listening", host, port, softwareVersion }));
});
