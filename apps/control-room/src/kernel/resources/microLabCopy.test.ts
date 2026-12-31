import { expect, it, vi } from "vitest";
import { copyFile, fileParts, resolveCopyFolder } from "./microLabCopy";

function directory() {
  const folders = new Set<string>();
  const entries = new Map<string, Uint8Array>();
  function build(key: string): FileSystemDirectoryHandle {
    return {
      getDirectoryHandle: async (name: string, options?: { create?: boolean }) => {
        const path = key + name + "/";
        if (!folders.has(path) && !options?.create) throw new DOMException("missing", "NotFoundError");
        folders.add(path);
        return build(path);
      },
      getFileHandle: async (name: string, options?: { create?: boolean }) => {
        const path = key + name;
        if (!entries.has(path) && !options?.create) throw new DOMException("missing", "NotFoundError");
        if (!entries.has(path)) entries.set(path, new Uint8Array());
        return {
          getFile: async () => new Blob([entries.get(path)!.slice()]),
          createWritable: async ({ keepExistingData = false } = {}) => {
            let value = keepExistingData ? entries.get(path)! : new Uint8Array();
            return {
              write: async (data: string | { position: number; data: ArrayBuffer }) => {
                if (typeof data === "string") {
                  value = new TextEncoder().encode(data);
                  return;
                }
                const next = new Uint8Array(data.position + data.data.byteLength);
                next.set(value);
                next.set(new Uint8Array(data.data), data.position);
                value = next;
              },
              close: async () => {
                entries.set(path, value);
              },
            };
          },
        };
      },
    } as unknown as FileSystemDirectoryHandle;
  }
  return { folder: build(""), entries, folders };
}

it("resumes at the verified block after a disconnect, leaves the MicroLab source and protects local edits", async () => {
  const { folder: root, entries } = directory();
  const folder = await resolveCopyFolder(root, 7);
  const block = 4 * 1024 * 1024;
  const file = { path: "123/test.zarr/c/0", version: "a".repeat(64), size: block + 2 };
  const signal = new AbortController().signal;
  const read = vi
    .fn()
    .mockResolvedValueOnce(new ArrayBuffer(block))
    .mockRejectedValueOnce(new Error("offline"));
  await expect(copyFile(folder, 7, file, read, signal)).rejects.toThrow("offline");
  read.mockResolvedValueOnce(new Uint8Array([5, 6]).buffer);
  await copyFile(folder, 7, file, read, signal);
  expect(read.mock.calls.map(([r]) => r.offset)).toEqual([0, block, block]);
  await copyFile(folder, 7, file, read, signal);
  expect(read).toHaveBeenCalledTimes(3);
  const local = entries.get("Fullmag-MicroLab-7/results/" + file.path)!;
  expect([...local.slice(-2)]).toEqual([5, 6]);
  local[0] = 255;
  await expect(copyFile(folder, 7, file, read, signal)).rejects.toThrow("changed");
  expect(local[0]).toBe(255);
});

it("reuses an existing download without creating a second task folder", async () => {
  const { folder, entries, folders } = directory();
  await folder.getDirectoryHandle("Fullmag-PCSS-8", { create: true });
  const job = await resolveCopyFolder(folder, 8);
  const file = { path: "trial/results", version: "b".repeat(64), size: 2 };
  const read = vi.fn().mockResolvedValue(new Uint8Array([5, 6]).buffer);
  const signal = new AbortController().signal;
  await copyFile(job, 8, file, read, signal);
  const resumed = await resolveCopyFolder(folder, 8);
  await copyFile(resumed, 8, file, read, signal);
  expect(read).toHaveBeenCalledTimes(1);
  expect(entries.has("Fullmag-PCSS-8/results/trial/results")).toBe(true);
  expect(folders.has("Fullmag-MicroLab-8/")).toBe(false);
  await expect(copyFile(resumed, 8, { ...file, version: "c".repeat(64) }, read, signal)).rejects.toThrow("conflict");
});

it("does not create another copy after a folder permission error", async () => {
  const { folder, folders } = directory();
  const error = new DOMException("denied", "NotAllowedError");
  const lookup = vi.spyOn(folder, "getDirectoryHandle").mockRejectedValueOnce(error);
  await expect(resolveCopyFolder(folder, 7)).rejects.toBe(error);
  expect(lookup).toHaveBeenCalledTimes(1);
  expect(folders.size).toBe(0);
});

it("refuses traversal in a remote result", () => {
  for (const name of ["../a", "/a", "d//c", "d/./c", "C:/Users", "d\\c"])
    expect(() => fileParts(name)).toThrow();
});
