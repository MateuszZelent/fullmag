import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { ProjectFromScriptLimitGateResource } from "@/kernel/api/apiTypes";

type Decision = "continue_once" | "raise_and_continue" | "cancel";
type Listener = () => void;

interface Prompt {
  readonly challenge: ProjectFromScriptLimitGateResource;
  readonly scopeKey: string;
  readonly resolve: (decision: Decision) => void;
}

function createPromptStore() {
  const listeners = new Set<Listener>();
  let current: Prompt | null = null;
  let hosts = 0;

  const emit = () => {
    for (const listener of listeners) listener();
  };

  function settle(prompt: Prompt, decision: Decision) {
    if (prompt !== current) return;
    current = null;
    emit();
    prompt.resolve(decision);
  }

  return {
    getSnapshot: () => current,
    getServerSnapshot: () => null,
    subscribe(listener: Listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    mount() {
      hosts += 1;
      return () => {
        hosts -= 1;
        if (hosts === 0 && current) settle(current, "cancel");
      };
    },
    request(challenge: ProjectFromScriptLimitGateResource, scopeKey: string): Promise<Decision> {
      if (hosts === 0 || current) return Promise.resolve("cancel");
      return new Promise((resolve) => {
        current = { challenge, scopeKey, resolve };
        emit();
      });
    },
    settle,
  };
}

const prompts = new WeakMap<ControlRoomApi, ReturnType<typeof createPromptStore>>();

export function stlImportLimitPrompt(api: ControlRoomApi) {
  const existing = prompts.get(api);
  if (existing) return existing;
  const store = createPromptStore();
  prompts.set(api, store);
  return store;
}
