import { createReadStream } from "node:fs";
import { request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";

interface UploadResponse {
  readonly status: number;
  readonly text: string;
}

// Node 24 fetch can retain the uploaded file until the response arrives.
// Pipe into the socket directly so slow receivers apply backpressure to disk reads.
export async function putArtifactFile(
  url: URL,
  headers: Record<string, string>,
  filePath: string,
  size: number,
  highWaterMark: number,
): Promise<UploadResponse> {
  if ((url.protocol !== "http:" && url.protocol !== "https:") || url.username || url.password) {
    throw new Error("Expected an HTTP(S) Hub URL without embedded credentials.");
  }
  const request = url.protocol === "https:" ? httpsRequest : httpRequest;
  const expectContinue = size > 1024 * 1024;
  const upload = request(url, {
    method: "PUT",
    // Never reuse a pooled keep-alive socket that may still be bound to a detached slot bridge.
    agent: false,
    headers: {
      ...headers,
      "Accept-Encoding": "identity",
      ...(expectContinue ? { Expect: "100-continue" } : {}),
    },
  });
  let continueTimer: NodeJS.Timeout | undefined;
  const file = size ? createReadStream(filePath, { highWaterMark, end: size - 1 }) : null;
  const closed = file && new Promise<void>((resolve) => file.once("close", resolve));
  try {
    return await new Promise<UploadResponse>((resolve, reject) => {
      let responding = false;
      upload.on("error", (error) => {
        if (!responding) reject(error);
      });
      upload.once("close", () => {
        if (!responding) reject(new Error("Artifact upload closed without a response."));
      });
      upload.setTimeout(300_000, () => reject(new Error("Artifact upload timed out.")));
      upload.once("response", (response) => {
        // An early 4xx can arrive while the socket still has writes in flight.
        // Keep the structured error for the worker's legacy endpoint check.
        responding = true;
        file?.unpipe(upload);
        file?.destroy();
        const chunks: Buffer[] = [];
        let length = 0;
        response.on("data", (chunk: Buffer) => {
          length += chunk.length;
          if (length > 1024 * 1024) {
            response.destroy(new Error("Oversized artifact upload response."));
            return;
          }
          chunks.push(chunk);
        });
        response.once("error", reject);
        response.once("close", () => {
          if (!response.complete) reject(new Error("Incomplete artifact upload response."));
        });
        response.once("end", () => {
          resolve({ status: response.statusCode ?? 0, text: Buffer.concat(chunks).toString("utf8") });
        });
      });
      if (!file) {
        upload.end();
        return;
      }
      file.once("error", reject);
      file.once("end", () => {
        if (file.bytesRead !== size) reject(new Error("Artifact size changed during upload."));
      });
      if (!expectContinue) {
        file.pipe(upload);
        return;
      }
      // An intermediary may omit the interim response. Start at most once.
      let started = false;
      const send = () => {
        if (started || responding || upload.destroyed) return;
        started = true;
        clearTimeout(continueTimer);
        file.pipe(upload);
      };
      upload.once("continue", send);
      continueTimer = setTimeout(send, 1000).unref();
      upload.flushHeaders();
    });
  } catch (error) {
    upload.destroy();
    throw error;
  } finally {
    clearTimeout(continueTimer);
    file?.destroy();
    if (!upload.writableFinished) upload.destroy();
    await closed;
  }
}
