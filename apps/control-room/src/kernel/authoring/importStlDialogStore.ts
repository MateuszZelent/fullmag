import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { StlFileInput, StlLengthUnit } from "./importedStlImport";

export type ImportStlDialogSubmission =
  | {
      readonly kind: "session-path";
      readonly relativePath: string;
      readonly units: StlLengthUnit;
      readonly scale: number;
    }
  | {
      readonly kind: "server-path";
      readonly serverPath: string;
      readonly units: StlLengthUnit;
      readonly scale: number;
    }
  | {
      readonly kind: "file";
      readonly file: StlFileInput;
      readonly units: StlLengthUnit;
      readonly scale: number;
    };

type Listener = () => void;

export interface ImportStlDialogPromptRequest {
  readonly scopeKey: string;
  readonly initialPath: string | null;
  readonly resolve: (submission: ImportStlDialogSubmission | null) => void;
}

function createImportStlDialogStore() {
  const listeners = new Set<Listener>();
  let current: ImportStlDialogPromptRequest | null = null;
  let hosts = 0;

  const emit = () => {
    for (const listener of listeners) listener();
  };

  function settle(
    prompt: ImportStlDialogPromptRequest,
    submission: ImportStlDialogSubmission | null,
  ) {
    if (prompt !== current) return;
    current = null;
    emit();
    prompt.resolve(submission);
  }

  return {
    getSnapshot: () => current,
    getServerSnapshot: () => null,
    hasHost: () => hosts > 0,
    subscribe(listener: Listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    mount() {
      hosts += 1;
      return () => {
        hosts = Math.max(0, hosts - 1);
        if (hosts === 0 && current) settle(current, null);
      };
    },
    request(
      scopeKey: string,
      initialPath: string | null = null,
    ): Promise<ImportStlDialogSubmission | null> {
      if (hosts === 0 || current) return Promise.resolve(null);
      return new Promise((resolve) => {
        current = { scopeKey, initialPath, resolve };
        emit();
      });
    },
    settle,
  };
}

const stores = new WeakMap<
  ControlRoomApi,
  ReturnType<typeof createImportStlDialogStore>
>();

export function importStlDialogPrompt(api: ControlRoomApi) {
  const existing = stores.get(api);
  if (existing) return existing;
  const store = createImportStlDialogStore();
  stores.set(api, store);
  return store;
}
