import type { MicroLabChunkRequest, MicroLabQueueReply } from "../api/apiTypes";

type RemoteFile = Extract<MicroLabQueueReply, { operation: "results" }>["files"][number];
type ReadBlock = (request: MicroLabChunkRequest) => Promise<ArrayBuffer>;
type Picker = {
  showDirectoryPicker?: (options: { mode: "readwrite" }) => Promise<FileSystemDirectoryHandle>;
};
const BLOCK = 4 * 1024 * 1024;

export function localCopyAvailable() {
  return typeof window !== "undefined" && typeof (window as Picker).showDirectoryPicker === "function";
}

export function selectCopyFolder() {
  const local = window as Picker;
  if (!local.showDirectoryPicker) throw new Error("Local folder selection is unavailable.");
  return local.showDirectoryPicker({ mode: "readwrite" });
}

async function sha256(data: ArrayBuffer) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function fileParts(path: string) {
  const parts = path.split("/");
  if (
    !parts.length ||
    parts.length > 65 ||
    !parts.every((part) => part.length > 0 && part !== "." && part !== ".." && !/[\\:\x00-\x1f]/.test(part))
  )
    throw new Error("Invalid MicroLab result path");
  return parts;
}

async function findFile(parent: FileSystemDirectoryHandle, name: string) {
  try {
    return await parent.getFileHandle(name);
  } catch (error) {
    if ((error as Error).name === "NotFoundError") return null;
    throw error;
  }
}

async function writeRecord(record: FileSystemFileHandle, file: RemoteFile, hashes: string[]) {
  const writer = await record.createWritable();
  try {
    await writer.write(JSON.stringify({ ...file, hashes }));
    await writer.close();
  } catch (error) {
    await writer.abort().catch(() => undefined);
    throw error;
  }
}

function expectedBlockSize(file: RemoteFile, offset: number) {
  return Math.min(BLOCK, file.size - offset);
}

// Resolve once per batch. A previous download keeps its original resume journal.
export async function resolveCopyFolder(folder: FileSystemDirectoryHandle, taskId: number) {
  const name = "Fullmag-MicroLab-" + taskId;
  for (const candidate of [name, "Fullmag-PCSS-" + taskId]) {
    try {
      return await folder.getDirectoryHandle(candidate);
    } catch (error) {
      if ((error as Error).name !== "NotFoundError") throw error;
    }
  }
  return folder.getDirectoryHandle(name, { create: true });
}

// An opaque remote version plus a digest of every committed block lets a later
// login resume without trusting a file merely because its length is right.
export async function copyFile(
  job: FileSystemDirectoryHandle,
  taskId: number,
  file: RemoteFile,
  read: ReadBlock,
  signal: AbortSignal,
) {
  signal.throwIfAborted();
  const parts = fileParts(file.path);
  if (!Number.isSafeInteger(file.size) || file.size < 0 || !/^[a-f0-9]{64}$/.test(file.version))
    throw new Error("Invalid MicroLab result metadata");
  const basename = parts.pop()!;
  const [records, results, key] = await Promise.all([
    job.getDirectoryHandle(".fullmag-resume", { create: true }),
    job.getDirectoryHandle("results", { create: true }),
    sha256(new TextEncoder().encode(file.path).buffer),
  ]);
  let parent = results;
  for (const part of parts) parent = await parent.getDirectoryHandle(part, { create: true });
  const [existing, record] = await Promise.all([
    findFile(parent, basename),
    records.getFileHandle(key + ".json", { create: true }),
  ]);
  const hashes: string[] = [];
  let offset = 0;
  if (existing) {
    const [journal, local] = await Promise.all([record.getFile(), existing.getFile()]);
    const saved = JSON.parse(await journal.text());
    if (
      saved.path !== file.path ||
      saved.version !== file.version ||
      saved.size !== file.size ||
      !Array.isArray(saved.hashes) ||
      local.size > file.size
    )
      throw new Error("Local file conflict");
    while (offset < local.size) {
      signal.throwIfAborted();
      const size = expectedBlockSize(file, offset);
      const actual = await sha256(await local.slice(offset, offset + size).arrayBuffer());
      if (offset + size > local.size || saved.hashes[hashes.length] !== actual)
        throw new Error("Local file changed. Choose an empty folder.");
      hashes.push(actual);
      offset += size;
    }
    if (offset === file.size) return;
  } else {
    await writeRecord(record, file, hashes);
  }
  const target = existing ?? (await parent.getFileHandle(basename, { create: true }));
  // Closing a writable publishes its staged contents. On a network failure
  // commit the verified prefix before reporting that copying is paused.
  const writer = await target.createWritable({ keepExistingData: offset > 0 });
  try {
    while (offset < file.size) {
      signal.throwIfAborted();
      const bytes = await read({ task_id: taskId, path: file.path, version: file.version, offset });
      signal.throwIfAborted();
      if (bytes.byteLength !== expectedBlockSize(file, offset)) throw new Error("Incomplete MicroLab block");
      const digest = await sha256(bytes);
      await writer.write({ type: "write", position: offset, data: bytes });
      hashes.push(digest);
      offset += bytes.byteLength;
    }
  } finally {
    try {
      await writeRecord(record, file, hashes);
      await writer.close();
    } catch (error) {
      await writer.abort().catch(() => undefined);
      throw error;
    }
  }
  const copied = await target.getFile();
  if (copied.size !== file.size) throw new Error("Local result length mismatch");
  // Bound memory to two read-back blocks even for multi-gigabyte output.
  for (let i = 0; i < hashes.length; i += 2) {
    signal.throwIfAborted();
    await Promise.all(
      hashes.slice(i, i + 2).map(async (hash, index) => {
        const start = (i + index) * BLOCK;
        const bytes = await copied.slice(start, start + BLOCK).arrayBuffer();
        if ((await sha256(bytes)) !== hash) throw new Error("Local result checksum mismatch");
      }),
    );
  }
}
