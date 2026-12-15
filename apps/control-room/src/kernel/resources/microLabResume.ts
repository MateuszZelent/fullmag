// The local API still owns the login. Keep only its expiring reference and
// the tabs the user wants back. MicroLab tokens and worker grants never enter
// this store. Like the rest of the app, this requires a trusted local origin.
export type RemoteTab =
  | { taskId: number; sessionId: string | null }
  | { jobId: number; slurmJobId: string; sessionId: string | null };
export type ResumeLogin = {
  handle: string;
  userId: number;
  expires: number;
  tabs: RemoteTab[];
};
type RecordData = {
  generation: string;
  key: CryptoKey;
  iv: Uint8Array<ArrayBuffer>;
  ciphertext: ArrayBuffer;
};
const database = "fullmag.microlab.remote.v1";

const encode = new TextEncoder();

function supported() {
  return typeof window !== "undefined" && window.isSecureContext &&
    ["localhost", "127.0.0.1", "[::1]", "tauri.localhost"].includes(window.location.hostname) &&
    !!globalThis.crypto?.subtle;
}

async function transaction(
  slot: string,
  update?: (prior: RecordData | undefined) => RecordData | undefined,
): Promise<RecordData | undefined> {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open(database, 1);
    open.onerror = () => reject(open.error);
    open.onupgradeneeded = () => open.result.createObjectStore("resume");
    open.onsuccess = () => resolve(open.result);
  });
  try {
    return await new Promise<RecordData | undefined>((resolve, reject) => {
      const tx = db.transaction("resume", update ? "readwrite" : "readonly");
      const store = tx.objectStore("resume");
      const read = store.get(slot);
      tx.onabort = () => reject(tx.error);
      tx.oncomplete = () => resolve(read.result);
      if (update) read.onsuccess = () => {
        const next = update(read.result);
        if (next === read.result) return;
        if (next) store.put(next, slot);
        else store.delete(slot);
      };
    });
  } finally {
    db.close();
  }
}

function valid(data: ResumeLogin) {
  return typeof data.handle === "string" && /^[a-zA-Z0-9_-]{16,256}$/.test(data.handle) &&
    Number.isSafeInteger(data.userId) && data.userId > 0 &&
    Number.isSafeInteger(data.expires) && data.expires > Date.now() &&
    Array.isArray(data.tabs) && data.tabs.length > 0 && data.tabs.length <= 250 &&
    data.tabs.every((tab) => ("jobId" in tab
      ? !("taskId" in tab) && Number.isSafeInteger(tab.jobId) && tab.jobId > 0 &&
        typeof tab.slurmJobId === "string" && /^[1-9][0-9]{0,18}$/.test(tab.slurmJobId)
      : Number.isSafeInteger(tab.taskId) && tab.taskId > 0) &&
      (tab.sessionId === null || (typeof tab.sessionId === "string" && /^[a-zA-Z0-9_-]{1,256}$/.test(tab.sessionId))));
}

// Serialize writes, including logout, so slow encryption cannot undo removal.
// Compare generations in the transaction to avoid clobbering another login.
export class MicroLabResume {
  constructor(private readonly target?: string | null) {}
  #generation?: string;
  #writes = Promise.resolve();
  #revoked = false;

  async read(): Promise<ResumeLogin | null> {
    if (!this.target || !supported() || this.#revoked) return null;
    try {
      const item = await transaction(this.target);
      if (!item || this.#revoked) return null;
      this.#generation = item.generation;
      const decoded = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: item.iv }, item.key, item.ciphertext,
      );
      const data: ResumeLogin = JSON.parse(new TextDecoder().decode(decoded));
      if (valid(data) && !this.#revoked) return data;
    } catch {
      // Private browsing or a cleared profile can make a saved reference unavailable.
    }
    await this.forget();
    return null;
  }

  save(login: ResumeLogin, onFailure: () => void) {
    if (!this.target || this.#revoked) return;
    if (!supported()) {
      onFailure();
      return;
    }
    this.#writes = this.#writes.then(async () => {
      if (this.#revoked) return;
      const prior = this.#generation;
      if (!login.tabs.length) {
        if (prior) await transaction(this.target!, (old) => old?.generation === prior ? undefined : old);
        this.#generation = undefined;
        return;
      }
      if (!valid(login)) throw new Error("Invalid Remote reference");
      const key = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const ciphertext = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, encode.encode(JSON.stringify(login)));
      if (this.#revoked) return;
      const generation = prior ?? crypto.randomUUID();
      this.#generation = generation;
      await transaction(this.target!, (old) => prior && old?.generation !== prior ? old : { generation, key, iv, ciphertext });
    }).catch(onFailure);
    return this.#writes;
  }

  forget(all = false) {
    this.#revoked = true;
    if (!this.target || !supported()) return Promise.resolve();
    this.#writes = this.#writes.then(async () => {
      const id = this.#generation;
      if (id || all) await transaction(this.target!, (old) => all || old?.generation === id ? undefined : old);
    }).catch(() => undefined);
    return this.#writes;
  }
}
