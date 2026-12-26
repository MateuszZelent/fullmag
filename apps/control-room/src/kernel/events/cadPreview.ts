import type { EventBus } from "./EventBus";
import type { CadPreview, KernelEventMap } from "./eventTypes";

type Bus = EventBus<KernelEventMap>;

/** Only the mounted Inspector can answer. The bus never caches a CAD catalog. */
export function publishCadPreview(bus: Bus, session: string, preview: CadPreview) {
  const publish = () => bus.emit("mesh:cad-preview", { session, preview });
  const off = bus.on("mesh:cad-preview-requested", request => {
    if (request.session === session) publish();
  });
  publish();
  return () => {
    off();
    bus.emit("mesh:cad-preview", { session, preview: null });
  };
}

/** A center tab may mount after the initial publication, or return to an
 * earlier session after its Inspector closed. Request the current value only. */
export function observeCadPreview(
  bus: Bus, session: string, receive: (event: KernelEventMap["mesh:cad-preview"]) => void,
) {
  let answered = false;
  const off = bus.on("mesh:cad-preview", event => {
    if (event.session !== session) return;
    answered = true;
    receive(event);
  });
  bus.emit("mesh:cad-preview-requested", { session });
  if (!answered) receive({ session, preview: null });
  return off;
}
