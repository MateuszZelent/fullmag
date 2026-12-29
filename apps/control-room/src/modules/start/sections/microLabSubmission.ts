"use client";

import { useSyncExternalStore } from "react";

import type { Enqueue, MicroLabQueue } from "@/kernel/resources/microLabQueue";

type Request = {
  readonly command: Enqueue;
  readonly folder: FileSystemDirectoryHandle | null;
};

export interface UnconfirmedLaunch extends Request {
  readonly message: string;
}

type Mode = Enqueue["mode"];

// Both launchers use the same authenticated queue. Retain the exact command and folder
// for an explicit retry, without writing script paths or filesystem handles to storage.
class QueueSubmission {
  private snapshot: UnconfirmedLaunch | null = null;
  private readonly listeners = new Set<() => void>();

  get = () => this.snapshot;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  private publish(value: UnconfirmedLaunch | null) {
    this.snapshot = value;
    for (const listener of this.listeners) listener();
  }

  forget = (request: UnconfirmedLaunch) => {
    if (this.snapshot === request) this.publish(null);
  };

  async submit(queue: MicroLabQueue, request: Request): Promise<boolean> {
    if (queue.snapshot().pending || (this.snapshot && this.snapshot !== request)) return false;
    const accepted = await queue.enqueue(request.command, request.folder);
    if (accepted) {
      this.publish(null);
    } else {
      this.publish({
        ...request,
        message: queue.snapshot().status ?? "Submission not confirmed. Check the queue before retrying.",
      });
    }
    return accepted;
  }
}

const queues = new WeakMap<MicroLabQueue, Map<Mode, QueueSubmission>>();

function submissionFor(queue: MicroLabQueue, mode: Mode) {
  let modes = queues.get(queue);
  if (!modes) {
    modes = new Map();
    queues.set(queue, modes);
  }
  let submission = modes.get(mode);
  if (!submission) {
    submission = new QueueSubmission();
    modes.set(mode, submission);
  }
  return submission;
}

export function useMicroLabSubmission(queue: MicroLabQueue, mode: Mode) {
  const submission = submissionFor(queue, mode);
  const unconfirmed = useSyncExternalStore(submission.subscribe, submission.get, () => null);
  return {
    unconfirmed,
    forget: submission.forget,
    submit: (request: Request) => submission.submit(queue, request),
  };
}
