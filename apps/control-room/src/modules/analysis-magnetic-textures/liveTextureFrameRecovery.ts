/** Recover retained frames with bounded concurrency while applying them in sequence order. */
export async function recoverLiveTextureFrames<T>(input: {
  readonly first: number;
  readonly last: number;
  readonly signal: AbortSignal;
  readonly fetchFrame: (sequence: number) => Promise<T>;
  readonly applyFrame: (frame: T) => void;
}): Promise<void> {
  let nextToFetch = input.first;
  let nextToApply = input.first;
  let failed = false;
  const pending = new Map<number, T>();
  const worker = async (): Promise<void> => {
    if (failed || input.signal.aborted || nextToFetch > input.last) return;
    const sequence = nextToFetch++;
    let frame: T;
    try {
      frame = await input.fetchFrame(sequence);
    } catch (error) {
      failed = true;
      throw error;
    }
    if (failed || input.signal.aborted) return;
    pending.set(sequence, frame);
    while (pending.has(nextToApply)) {
      const current = pending.get(nextToApply) as T;
      pending.delete(nextToApply++);
      input.applyFrame(current);
    }
    return worker();
  };
  const count = Math.min(8, Math.max(0, input.last - input.first + 1));
  await Promise.all(Array.from({length:count}, worker));
}
