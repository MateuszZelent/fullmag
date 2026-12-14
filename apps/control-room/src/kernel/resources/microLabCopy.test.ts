import { expect, it, vi } from "vitest";
import { copyFile, fileParts } from "./microLabCopy";

function directory() {
  const entries = new Map<string, Uint8Array>();
  function build(key: string): FileSystemDirectoryHandle {
    return {
      getDirectoryHandle: async (name: string) => build(key + name + "/"),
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
  return { folder: build(""), entries };
}

it("resumes at the verified block after a disconnect, leaves the PCSS source and protects local edits", async () => {
  const { folder, entries } = directory();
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
  const local = entries.get("Fullmag-PCSS-7/results/" + file.path)!;
  expect([...local.slice(-2)]).toEqual([5, 6]);
  local[0] = 255;
  await expect(copyFile(folder, 7, file, read, signal)).rejects.toThrow("changed");
  expect(local[0]).toBe(255);
});

it("refuses traversal in a remote result", () => {
  for (const name of ["../a", "/a", "d//c", "d/./c", "C:/Users", "d\\c"])
    expect(() => fileParts(name)).toThrow();
});
