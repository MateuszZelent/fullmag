import type { ServerFsEntryKind } from "../api/apiTypes";

export type ServerFileBrowserMode =
  | "open-file"
  | "save-file"
  | "select-dir"
  | "browse-session"
  | "browse";

export interface ServerFileBrowserRequest {
  readonly mode: ServerFileBrowserMode;
  readonly title?: string;
  readonly confirmLabel?: string;
  readonly initialPath?: string | null;
  readonly initialFileName?: string | null;
  readonly defaultExtension?: string | null;
  readonly extensions?: readonly string[];
  readonly allowUpload?: boolean;
  readonly allowCreateFolder?: boolean;
  readonly showHidden?: boolean;
  readonly sessionId?: string | null;
}

export interface ServerFileBrowserSelection {
  readonly path: string;
  readonly name: string;
  readonly kind: ServerFsEntryKind | "new_file";
  readonly overwrite?: boolean;
  readonly workspaceItemId?: string | null;
}

export type ServerFileBrowserHost = (
  request: ServerFileBrowserRequest,
) => Promise<ServerFileBrowserSelection | null>;

export interface ServerFileBrowserBridge {
  hasHost(): boolean;
  registerHost(host: ServerFileBrowserHost): () => void;
  request(
    request: ServerFileBrowserRequest,
  ): Promise<ServerFileBrowserSelection | null>;
}

export function createServerFileBrowserBridge(): ServerFileBrowserBridge {
  let activeHost: ServerFileBrowserHost | null = null;
  return {
    hasHost: () => activeHost !== null,
    registerHost: (host) => {
      activeHost = host;
      return () => {
        if (activeHost === host) {
          activeHost = null;
        }
      };
    },
    request: (request) => {
      if (!activeHost) {
        return Promise.reject(
          new Error("Server file browser dialog is not mounted in this workspace."),
        );
      }
      return activeHost(request);
    },
  };
}
