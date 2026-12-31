import type { TextureOverlayModel } from "@/shared/domain/analysis/textureOverlay";

export interface TextureInteraction {
  readonly ownerKey: string;
  readonly trackId: string;
  readonly timeS: number;
  readonly additive: boolean;
}

// Keys include the source incarnation. A reused monitor or track ID cannot select
// data from an earlier session, subscription or result.
export function liveTextureInteractionKey(scope: string, monitor: string, subscription: string | null): string {
  return JSON.stringify(["live", scope, monitor, subscription]);
}

export function analysisTextureInteractionKey(source: string, result: string, revision: string): string {
  return JSON.stringify(["analysis", source, result, revision]);
}

type Listener = (interaction: TextureInteraction) => void;
export class TextureInteractionStore {
  private readonly listeners = new Set<Listener>();
  subscribe(listener: Listener): () => void {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }
  publish(interaction: TextureInteraction): void {
    if (!interaction.ownerKey || !interaction.trackId || !Number.isFinite(interaction.timeS)) return;
    for (const listener of this.listeners) listener(interaction);
  }
}

export const textureInteractions = new TextureInteractionStore();

export function publishTextureOverlaySelection(model: TextureOverlayModel | null, trackId: string, additive = false): void {
  if (!model?.interactionKey) return;
  const marker = model.markers.find(m => m.trackId === trackId);
  if (!marker) return;
  textureInteractions.publish({ownerKey:model.interactionKey, trackId, timeS:marker.timeS, additive});
}
