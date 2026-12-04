#!/usr/bin/env node
/**
 * dev-server.mjs for apps/control-room
 *
 * Used by the fullmag binary when browser_control_room_assets points to
 * apps/control-room (after the Rust source is updated and rebuilt).
 *
 * Invocation by binary:
 *   node dev-server.mjs --hostname 0.0.0.0 --port 3100 --api-target http://localhost:8081
 */

import { spawn } from "node:child_process";
import {
  createReadStream,
  existsSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  unlinkSync,
  watch,
  writeFileSync,
} from "node:fs";
import http, { createServer } from "node:http";
import https from "node:https";
import { resolve, dirname, extname, join, relative } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { resolveDevServerPublicOrigin } from "./scripts/dev-server-public-origin.mjs";

import {
  ensureControlRoomDependencies,
  resolvePnpmInvocation,
} from "./scripts/resolve-pnpm-invocation.mjs";
import { bundleDocumentation, DEFAULT_ONLINE_DOCS_URL } from "./scripts/bundle-docs.mjs";
import { createDevSourceMirror } from "./scripts/dev-source-mirror.mjs";

const currentFilePath = fileURLToPath(import.meta.url);
const appDir = dirname(currentFilePath);
const repoRoot = resolve(appDir, "../..");
const args = process.argv.slice(2);

const portIdx = args.indexOf("--port");
const port = portIdx >= 0 ? (args[portIdx + 1] ?? "3100") : "3100";
const hostnameIdx = args.indexOf("--hostname");
const hostname =
  hostnameIdx >= 0 ? (args[hostnameIdx + 1] ?? "0.0.0.0") : "0.0.0.0";
const apiTargetIdx = args.indexOf("--api-target");
const apiTarget =
  apiTargetIdx >= 0
    ? (args[apiTargetIdx + 1] ?? "http://localhost:8081")
    : "http://localhost:8081";
const browserHost = process.env.FULLMAG_WEB_PUBLIC_HOST ?? "localhost";
const browserOrigin = resolveDevServerPublicOrigin(
  browserHost, port, process.env.FULLMAG_WEB_PUBLIC_PORT,
);
const staticRootIdx = args.indexOf("--static-root");
const staticRoot =
  staticRootIdx >= 0
    ? (args[staticRootIdx + 1] ?? process.env.FULLMAG_STATIC_WEB_ROOT)
    : process.env.FULLMAG_STATIC_WEB_ROOT;
const devDistDir = `.next-control-room-${port}`;

function isCliEntrypoint() {
  const invoked = process.argv[1];
  if (!invoked) return false;
  try {
    return realpathSync(resolve(invoked)) === realpathSync(currentFilePath);
  } catch {
    return pathToFileURL(resolve(invoked)).href === import.meta.url;
  }
}

if (isCliEntrypoint()) {
  if (staticRoot) {
    startStaticServer(staticRoot);
  } else {
    void startDevServer();
  }
}

async function startDevServer() {
  process.stderr.write(`[control-room dev-server] starting on :${port}\n`);
  pruneIsolatedNextCaches();
  removeStaleNextDevLock(devDistDir);

  let sourceMirror = null;
  let sourceMirrorError = null;
  let terminateChild = null;
  const configuredSourceRoot = process.env.FULLMAG_DEV_SOURCE_ROOT?.trim();
  if (configuredSourceRoot) {
    try {
      sourceMirror = createDevSourceMirror({
        sourceRoot: configuredSourceRoot,
        targetRoot: appDir,
        onError: (error) => {
          sourceMirrorError = error;
          process.stderr.write(
            `[control-room dev-server] source mirror failed: ${error.message}\n`,
          );
          terminateChild?.();
        },
      });
      // The watcher is installed before this initial reconciliation.  Next
      // is spawned only after the source and staged regular-file trees have
      // converged, closing the initial-copy/event race.
      await sourceMirror.start();
    } catch (error) {
      await sourceMirror?.close();
      process.stderr.write(
        `[control-room dev-server] source mirror setup failed: ${error instanceof Error ? error.message : String(error)}\n`,
      );
      process.exit(1);
      return;
    }
  }

  let pnpm;
  try {
    pnpm = resolvePnpmInvocation();
  } catch (error) {
    await sourceMirror?.close();
    process.stderr.write(
      `[control-room dev-server] ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exit(1);
    return;
  }

  try {
    if (ensureControlRoomDependencies({ appDir, cwd: repoRoot, pnpm })) {
      process.stderr.write(
        "[control-room dev-server] installed missing frontend dependencies\n",
      );
    }
  } catch (error) {
    await sourceMirror?.close();
    process.stderr.write(
      `[control-room dev-server] frontend dependency setup failed: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exit(1);
    return;
  }

  if (sourceMirrorError) {
    await sourceMirror?.close();
    process.stderr.write(
      `[control-room dev-server] source mirror failed before Next startup: ${sourceMirrorError.message}\n`,
    );
    process.exit(1);
    return;
  }

  try {
    await bundleDocumentation({ ifPresent: true });
  } catch (error) {
    process.stderr.write(
      `[control-room dev-server] documentation bundle skipped: ${error instanceof Error ? error.message : String(error)}\n`,
    );
  }

  // Next.js writes port-specific type includes to tracked tsconfig files on
  // startup. Keep those generated edits scoped to this process so a dev run
  // cannot dirty the checkout or change the source identity used by the
  // runtime manifest.
  const restoreGeneratedTypeConfig = snapshotGeneratedTypeConfig();
  process.once("exit", restoreGeneratedTypeConfig);

  const child = spawn(
    pnpm.command,
    [
      ...pnpm.argsPrefix,
      "--dir",
      appDir,
      "dev",
      "--hostname",
      hostname,
      "--port",
      port,
    ],
    {
      cwd: repoRoot,
      detached: process.platform !== "win32",
      shell: pnpm.shell,
      env: {
        ...process.env,
        FULLMAG_API_PROXY_TARGET: apiTarget,
        FULLMAG_API_URL: apiTarget,
        FULLMAG_NEXT_DIST_DIR: devDistDir,
        FULLMAG_WEB_PUBLIC_HOST: browserHost,
        NEXT_PUBLIC_API_URL: browserOrigin,
        NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL: browserOrigin,
        NEXT_PUBLIC_FULLMAG_API_URL: browserOrigin,
        NEXT_PUBLIC_RUNTIME_HTTP_BASE: browserOrigin,
      },
      stdio: "inherit",
    },
  );

  const signalExitCodes = {
    SIGINT: 130,
    SIGTERM: 143,
  };

  let shuttingDown = false;
  let childExited = false;
  const shutdown = (signal) => {
    if (shuttingDown) {
      return;
    }
    shuttingDown = true;
    if (process.platform === "win32") {
      child.kill(signal);
    } else {
      try {
        process.kill(-child.pid, signal);
      } catch {
        child.kill(signal);
      }
    }
    setTimeout(() => {
      if (!childExited) {
        if (process.platform === "win32") {
          child.kill("SIGKILL");
        } else {
          try {
            process.kill(-child.pid, "SIGKILL");
          } catch {
            child.kill("SIGKILL");
          }
        }
      }
    }, 2000).unref();
  };
  terminateChild = () => shutdown("SIGTERM");

  if (sourceMirrorError) {
    terminateChild();
  }

  process.on("SIGINT", () => shutdown("SIGINT"));
  process.on("SIGTERM", () => shutdown("SIGTERM"));

  child.on("exit", (code, signal) => {
    childExited = true;
    void (async () => {
      await sourceMirror?.close();
      restoreGeneratedTypeConfig();
      if (signal) {
        process.exit(signalExitCodes[signal] ?? 1);
        return;
      }
      process.exit(code ?? 0);
    })();
  });
  child.on("error", (err) => {
    void (async () => {
      await sourceMirror?.close();
      restoreGeneratedTypeConfig();
      process.stderr.write(
        `[control-room dev-server] failed to spawn pnpm via ${pnpm.source}: ${err.message}\n`,
      );
      process.exit(1);
    })();
  });
}

function snapshotGeneratedTypeConfig() {
  const snapshots = ["next-env.d.ts", "tsconfig.json"].flatMap((name) => {
    const path = join(appDir, name);
    try {
      return [{ path, contents: readFileSync(path) }];
    } catch {
      return [];
    }
  });
  let finalized = false;
  let restoring = false;
  const restore = () => {
    if (finalized || restoring) {
      return;
    }
    restoring = true;
    try {
      for (const snapshot of snapshots) {
        try {
          const current = readFileSync(snapshot.path);
          if (!current.equals(snapshot.contents)) {
            writeFileSync(snapshot.path, snapshot.contents);
          }
        } catch {
          // A concurrent cleanup or read-only packaged tree is harmless here.
        }
      }
    } finally {
      restoring = false;
    }
  };
  const watchers = snapshots.flatMap((snapshot) => {
    try {
      return [watch(snapshot.path, restore)];
    } catch {
      return [];
    }
  });
  return () => {
    if (finalized) {
      return;
    }
    for (const watcher of watchers) {
      watcher.close();
    }
    restore();
    finalized = true;
  };
}

function removeStaleNextDevLock(distDir) {
  const lockPath = join(appDir, distDir, "dev", "lock");
  if (!existsSync(lockPath)) {
    return;
  }

  let lock;
  try {
    lock = JSON.parse(readFileSync(lockPath, "utf8"));
  } catch {
    return;
  }

  const pid = Number(lock.pid);
  if (!Number.isInteger(pid) || pid <= 0 || processIsRunning(pid)) {
    return;
  }

  try {
    unlinkSync(lockPath);
    const lockPort = Number.isInteger(Number(lock.port))
      ? ` on :${Number(lock.port)}`
      : "";
    process.stderr.write(
      `[control-room dev-server] removed stale Next dev lock for pid ${pid}${lockPort}\n`,
    );
  } catch {
    // If the lock disappears concurrently, let Next handle the remaining state.
  }
}

function pruneIsolatedNextCaches() {
  // Managed Next directories are junctions/symlinks into FULLMAG_FRONTEND_ROOT.
  // Removing one recursively can delete the external cache target, so stale
  // managed generations are retired by the storage inventory instead.
  if (process.env.FULLMAG_FRONTEND_ROOT?.trim()) {
    return;
  }
  const retentionDays = Math.min(
    365,
    Math.max(
      1,
      Number.parseInt(process.env.FULLMAG_NEXT_CACHE_RETENTION_DAYS ?? "7", 10) || 7,
    ),
  );
  const cutoff = Date.now() - retentionDays * 24 * 60 * 60 * 1000;
  let entries;
  try {
    entries = readdirSync(appDir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    if (!entry.isDirectory() || !/^\.next-control-room-\d{1,5}$/.test(entry.name)) {
      continue;
    }
    if (entry.name === devDistDir) {
      continue;
    }
    const path = join(appDir, entry.name);
    try {
      if (statSync(path).mtimeMs < cutoff) {
        rmSync(path, { recursive: true, force: true });
        process.stderr.write(`[control-room dev-server] pruned stale Next cache ${entry.name}\n`);
      }
    } catch {
      // Another process may be compiling or removing this cache concurrently.
    }
  }
}

function processIsRunning(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function startStaticServer(root) {
  const resolvedRoot = resolve(repoRoot, root);
  process.stderr.write(
    `[control-room static-server] serving ${resolvedRoot} on :${port}\n`,
  );
  const server = createServer((req, res) => {
    let requestUrl;
    try {
      requestUrl = new URL(
        req.url ?? "/",
        `http://${req.headers.host ?? "localhost"}`,
      );
    } catch {
      res.writeHead(400, { "content-type": "text/plain; charset=utf-8" });
      res.end("Bad request");
      return;
    }
    if ((req.url ?? "").startsWith("/v2/") || requestUrl.pathname.startsWith("/v2/")) {
      proxyApiRequest(req, res, requestUrl);
      return;
    }
    if (requestUrl.pathname === "/docs" || requestUrl.pathname.startsWith("/docs/")) {
      serveDocsFileOrProxy(resolvedRoot, req, res, requestUrl);
      return;
    }
    serveStaticFile(resolvedRoot, requestUrl.pathname, res);
  });
  server.on("upgrade", (req, clientSocket, head) => {
    proxyWebSocketUpgrade(req, clientSocket, head);
  });
  server.listen(Number(port), hostname);
  process.on("SIGINT", () => server.close(() => process.exit(130)));
  process.on("SIGTERM", () => server.close(() => process.exit(143)));
}

function writeUpgradeErrorResponse(socket, statusCode, statusMessage, body) {
  if (!socket || socket.destroyed || !socket.writable) {
    socket?.destroy();
    return;
  }
  const payload = Buffer.from(body, "utf8");
  try {
    socket.end(
      `HTTP/1.1 ${statusCode} ${statusMessage}\r\n` +
        "Content-Type: text/plain; charset=utf-8\r\n" +
        `Content-Length: ${payload.length}\r\n` +
        "Connection: close\r\n" +
        "\r\n" +
        body,
    );
  } catch {
    socket.destroy();
  }
}

function hasControlCharacters(value) {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}

export function resolveProxyTargetUrl(rawPath, targetBase = apiTarget) {
  const baseUrl = new URL(targetBase);
  if (baseUrl.protocol !== "http:" && baseUrl.protocol !== "https:") {
    throw new Error(`Unsupported proxy target protocol: ${baseUrl.protocol}`);
  }
  const requestTarget = rawPath ?? "/";
  if (typeof requestTarget !== "string" || hasControlCharacters(requestTarget)) {
    throw new Error("Proxy request target contains invalid control characters.");
  }
  if (!requestTarget.startsWith("/") || requestTarget.startsWith("//")) {
    throw new Error("Proxy request target must be a relative path starting with '/'.");
  }
  const queryIndex = requestTarget.indexOf("?");
  const rawPathname = queryIndex >= 0 ? requestTarget.slice(0, queryIndex) : requestTarget;
  const rawSearch = queryIndex >= 0 ? requestTarget.slice(queryIndex) : "";
  if (rawPathname.includes("\\") || rawPathname.includes("#") || rawSearch.includes("#")) {
    throw new Error("Proxy request target contains disallowed characters.");
  }

  for (const segment of rawPathname.split("/")) {
    if (segment === "..") {
      throw new Error("Proxy request target must not contain path traversal segments.");
    }
    let decodedSegment;
    try {
      decodedSegment = decodeURIComponent(segment);
    } catch {
      throw new Error("Proxy request target contains malformed percent-encoding.");
    }
    if (
      decodedSegment === ".." ||
      decodedSegment.split("/").includes("..") ||
      decodedSegment.includes("\\") ||
      hasControlCharacters(decodedSegment)
    ) {
      throw new Error("Proxy request target must not contain encoded traversal segments.");
    }
  }

  const parsedRequest = new URL(requestTarget, "http://proxy.invalid");
  if (parsedRequest.origin !== "http://proxy.invalid") {
    throw new Error("Proxy request target must remain relative to the configured API origin.");
  }

  const normalizedBasePath = baseUrl.pathname.replace(/\/+$/, "");
  const targetUrl = new URL(baseUrl.origin);
  targetUrl.pathname = `${normalizedBasePath}${parsedRequest.pathname}`;
  targetUrl.search = parsedRequest.search;

  if (targetUrl.protocol !== "http:" && targetUrl.protocol !== "https:") {
    throw new Error(`Unsupported proxy target protocol: ${targetUrl.protocol}`);
  }
  if (targetUrl.origin !== baseUrl.origin) {
    throw new Error("Proxy request target must match configured API target origin.");
  }
  if (
    normalizedBasePath &&
    targetUrl.pathname !== normalizedBasePath &&
    !targetUrl.pathname.startsWith(`${normalizedBasePath}/`)
  ) {
    throw new Error("Proxy request target escaped configured API path prefix.");
  }
  return targetUrl;
}

export function proxyWebSocketUpgrade(
  req,
  clientSocket,
  head = Buffer.alloc(0),
  options = {},
) {
  const targetBase = options?.targetBase ?? apiTarget;
  let targetUrl;
  try {
    targetUrl = resolveProxyTargetUrl(req.url ?? "/", targetBase);
  } catch (error) {
    writeUpgradeErrorResponse(
      clientSocket,
      502,
      "Bad Gateway",
      `WebSocket proxy failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return;
  }

  const requestFn = targetUrl.protocol === "https:" ? https.request : http.request;
  const requestOptions = {
    headers: { ...req.headers, host: targetUrl.host },
    method: req.method ?? "GET",
    // Preserve Node's default TLS verification (`rejectUnauthorized: true`).
    // Callers (e.g. tests with ephemeral certs) may supply a trusted `ca`
    // without ever disabling certificate verification.
    ...(targetUrl.protocol === "https:" && options?.ca ? { ca: options.ca } : {}),
  };

  let headersSent = false;
  let upstreamReq;
  try {
    upstreamReq = requestFn(targetUrl, requestOptions);
  } catch (error) {
    writeUpgradeErrorResponse(
      clientSocket,
      502,
      "Bad Gateway",
      `WebSocket proxy failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return;
  }

  upstreamReq.on("error", (error) => {
    if (!headersSent) {
      headersSent = true;
      writeUpgradeErrorResponse(
        clientSocket,
        502,
        "Bad Gateway",
        `WebSocket proxy failed: ${error instanceof Error ? error.message : String(error)}`,
      );
      return;
    }
    clientSocket.destroy();
  });

  clientSocket.on("error", () => {
    upstreamReq.destroy();
  });
  clientSocket.on("close", () => {
    if (!headersSent) {
      upstreamReq.destroy();
    }
  });

  upstreamReq.on("upgrade", (response, proxySocket, proxyHead) => {
    headersSent = true;
    writeRawResponseHead(clientSocket, response);
    if (head.length > 0) proxySocket.write(head);
    if (proxyHead.length > 0) clientSocket.write(proxyHead);
    proxySocket.on("error", () => clientSocket.destroy());
    clientSocket.on("error", () => proxySocket.destroy());
    proxySocket.pipe(clientSocket);
    clientSocket.pipe(proxySocket);
  });
  upstreamReq.on("response", (response) => {
    headersSent = true;
    writeRawResponseHead(clientSocket, response);
    response.on("error", () => clientSocket.destroy());
    clientSocket.on("error", () => response.destroy());
    response.pipe(clientSocket);
  });

  try {
    upstreamReq.end();
  } catch (error) {
    if (!headersSent) {
      headersSent = true;
      writeUpgradeErrorResponse(
        clientSocket,
        502,
        "Bad Gateway",
        `WebSocket proxy failed: ${error instanceof Error ? error.message : String(error)}`,
      );
      return;
    }
    clientSocket.destroy();
  }
}

function writeRawResponseHead(socket, response) {
  const statusMessage = response.statusMessage
    ? ` ${response.statusMessage}`
    : "";
  socket.write(`HTTP/1.1 ${response.statusCode ?? 502}${statusMessage}\r\n`);
  for (let index = 0; index < response.rawHeaders.length; index += 2) {
    socket.write(
      `${response.rawHeaders[index]}: ${response.rawHeaders[index + 1]}\r\n`,
    );
  }
  socket.write("\r\n");
}

function filterProxyResponseHeaders(headers) {
  const forwarded = {};
  for (const [key, value] of Object.entries(headers)) {
    const lowerKey = key.toLowerCase();
    if (
      value === undefined ||
      lowerKey === "connection" ||
      lowerKey === "keep-alive" ||
      lowerKey === "transfer-encoding" ||
      lowerKey === "upgrade"
    ) {
      continue;
    }
    forwarded[key] = value;
  }
  return forwarded;
}

export function proxyApiRequest(req, res, requestUrl, options = {}) {
  const targetBase = options?.targetBase ?? apiTarget;
  const rawTarget =
    typeof req.url === "string" && req.url.length > 0
      ? req.url
      : requestUrl
        ? requestUrl.pathname + requestUrl.search
        : "/";
  let target;
  try {
    target = resolveProxyTargetUrl(rawTarget, targetBase);
  } catch (error) {
    res.writeHead(502, { "content-type": "text/plain; charset=utf-8" });
    res.end(
      `API proxy failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return;
  }

  const requestFn = target.protocol === "https:" ? https.request : http.request;
  const method = (req.method ?? "GET").toUpperCase();
  const requestOptions = {
    headers: { ...proxyHeaders(req.headers), host: target.host },
    method,
    // Preserve Node's default TLS verification (`rejectUnauthorized: true`).
    // Callers (e.g. tests with ephemeral certs) may supply a trusted `ca`
    // without ever disabling certificate verification.
    ...(target.protocol === "https:" && options?.ca ? { ca: options.ca } : {}),
  };

  let upstreamReq;
  try {
    upstreamReq = requestFn(target, requestOptions);
  } catch (error) {
    if (!res.headersSent) {
      res.writeHead(502, { "content-type": "text/plain; charset=utf-8" });
    }
    res.end(
      `API proxy failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return;
  }

  upstreamReq.on("error", (error) => {
    if (!res.headersSent) {
      res.writeHead(502, { "content-type": "text/plain; charset=utf-8" });
      res.end(
        `API proxy failed: ${error instanceof Error ? error.message : String(error)}`,
      );
      return;
    }
    res.destroy();
  });

  upstreamReq.on("response", (upstreamRes) => {
    const statusCode = upstreamRes.statusCode ?? 502;
    const responseHeaders = filterProxyResponseHeaders(upstreamRes.headers);
    if (statusCode === 204 || statusCode === 304 || (statusCode >= 100 && statusCode < 200)) {
      delete responseHeaders["content-length"];
      res.writeHead(statusCode, upstreamRes.statusMessage, responseHeaders);
      upstreamRes.resume();
      res.end();
      return;
    }
    res.writeHead(statusCode, upstreamRes.statusMessage, responseHeaders);
    upstreamRes.on("error", () => res.destroy());
    if (method === "HEAD") {
      upstreamRes.resume();
      res.end();
      return;
    }
    upstreamRes.pipe(res);
  });

  req.on("error", () => {
    upstreamReq.destroy();
  });
  res.on("close", () => {
    if (!res.writableEnded) {
      upstreamReq.destroy();
    }
  });

  if (method === "GET" || method === "HEAD") {
    upstreamReq.end();
  } else {
    req.pipe(upstreamReq);
  }
}

function serveStaticFile(root, pathname, res) {
  const candidate = staticCandidate(root, pathname);
  if (!candidate) {
    res.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
    res.end("Not found");
    return;
  }
  res.writeHead(200, { "content-type": contentType(candidate) });
  createReadStream(candidate).pipe(res);
}

function serveDocsFileOrProxy(staticRootDir, req, res, requestUrl) {
  const docsRelPath = requestUrl.pathname.replace(/^\/docs\/?/, "") || "index.html";
  const decodedRelPath = decodeURIComponent(docsRelPath);
  const docsRoots = [
    join(staticRootDir, "docs"),
    join(appDir, "public", "docs"),
    join(repoRoot, "public_docs", "site", "_build", "html"),
    join(repoRoot, "public_docs", "site"),
  ];

  for (const docsRoot of docsRoots) {
    const direct = resolve(docsRoot, `./${decodedRelPath}`);
    for (const candidate of [direct, join(direct, "index.html")]) {
      try {
        if (
          existsSync(candidate) &&
          statSync(candidate).isFile() &&
          pathIsInsideRoot(docsRoot, candidate)
        ) {
          res.writeHead(200, { "content-type": contentType(candidate) });
          if (req.method === "HEAD") {
            res.end();
          } else {
            createReadStream(candidate).pipe(res);
          }
          return;
        }
      } catch {
        // Ignore unreadable candidate and try next root.
      }
    }
  }

  const docsOnlineBase = (
    process.env.FULLMAG_DOCS_PROXY_TARGET ??
    process.env.FULLMAG_DOCS_URL ??
    DEFAULT_ONLINE_DOCS_URL
  ).replace(/\/+$/, "");
  const remoteTarget = new URL(
    `/${docsRelPath.replace(/^\/+/, "")}${requestUrl.search}`,
    `${docsOnlineBase}/`,
  );
  fetch(remoteTarget, {
    method: req.method === "HEAD" ? "HEAD" : "GET",
    headers: { "user-agent": "FullMag-ControlRoom-DocsProxy/1.0" },
  })
    .then(async (response) => {
      const contentTypeHeader = response.headers.get("content-type") ?? contentType(decodedRelPath);
      res.writeHead(response.status, { "content-type": contentTypeHeader });
      if (req.method === "HEAD" || !response.body) {
        res.end();
        return;
      }
      for await (const chunk of response.body) {
        res.write(chunk);
      }
      res.end();
    })
    .catch(() => {
      res.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
      res.end("Documentation not found");
    });
}

function staticCandidate(root, pathname) {
  const decodedPath = decodeURIComponent(pathname);
  const direct = resolve(
    root,
    `.${decodedPath.startsWith("/") ? decodedPath : `/${decodedPath}`}`,
  );
  const candidates = [
    direct,
    join(direct, "index.html"),
    join(root, "workspace", "index.html"),
    join(root, "index.html"),
  ];
  return candidates.find((path) => {
    try {
      return (
        existsSync(path) &&
        statSync(path).isFile() &&
        pathIsInsideRoot(root, path)
      );
    } catch {
      return false;
    }
  });
}

function pathIsInsideRoot(root, path) {
  const pathRelativeToRoot = relative(root, path);
  return (
    pathRelativeToRoot === "" ||
    (!pathRelativeToRoot.startsWith("..") &&
      !pathRelativeToRoot.startsWith("/") &&
      !pathRelativeToRoot.startsWith("\\"))
  );
}

function proxyHeaders(headers) {
  const forwarded = {};
  for (const [key, value] of Object.entries(headers)) {
    const lowerKey = key.toLowerCase();
    if (
      value === undefined ||
      lowerKey === "connection" ||
      lowerKey === "content-length" ||
      lowerKey === "host" ||
      lowerKey === "transfer-encoding"
    ) {
      continue;
    }
    forwarded[key] = Array.isArray(value) ? value.join(", ") : value;
  }
  return forwarded;
}

function contentType(path) {
  const ext = extname(path);
  if (ext === ".html") return "text/html; charset=utf-8";
  if (ext === ".js") return "text/javascript; charset=utf-8";
  if (ext === ".css") return "text/css; charset=utf-8";
  if (ext === ".json") return "application/json; charset=utf-8";
  if (ext === ".ico") return "image/x-icon";
  if (ext === ".svg") return "image/svg+xml";
  if (ext === ".png") return "image/png";
  if (ext === ".woff2") return "font/woff2";
  return "application/octet-stream";
}
