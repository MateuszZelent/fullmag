"use client";

import { useSyncExternalStore } from "react";

import type { RequestDiagnosticEntry } from "@/kernel/api/RequestDiagnosticsController";
import type { CommandDiagnosticEntry } from "@/kernel/commands/CommandDiagnosticsController";

import type {
  FooterChannelFilter,
  FooterDirectionFilter,
} from "./footerModel";

export interface FooterPausedLogsSnapshot {
  commands: CommandDiagnosticEntry[];
  transport: RequestDiagnosticEntry[];
}

export interface FooterUiState {
  channel: FooterChannelFilter;
  direction: FooterDirectionFilter;
  errorsOnly: boolean;
  paused: boolean;
  pausedSnapshot: FooterPausedLogsSnapshot | null;
  searchQuery: string;
}

type Listener = () => void;

const INITIAL_STATE: FooterUiState = {
  channel: "transport",
  direction: "all",
  errorsOnly: false,
  paused: false,
  pausedSnapshot: null,
  searchQuery: "",
};

class FooterUiStore {
  private readonly listeners = new Set<Listener>();
  private state = INITIAL_STATE;

  getSnapshot = (): FooterUiState => this.state;

  subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  setChannel(channel: FooterChannelFilter): void {
    if (this.state.channel === channel) return;
    this.state = { ...this.state, channel };
    this.notify();
  }

  setDirection(direction: FooterDirectionFilter): void {
    if (this.state.direction === direction) return;
    this.state = { ...this.state, direction };
    this.notify();
  }

  setErrorsOnly(errorsOnly: boolean): void {
    if (this.state.errorsOnly === errorsOnly) return;
    this.state = { ...this.state, errorsOnly };
    this.notify();
  }

  setPaused(
    paused: boolean,
    snapshot: FooterPausedLogsSnapshot | null = null,
  ): void {
    const nextSnapshot = paused ? snapshot : null;
    if (
      this.state.paused === paused &&
      this.state.pausedSnapshot === nextSnapshot
    ) {
      return;
    }
    this.state = { ...this.state, paused, pausedSnapshot: nextSnapshot };
    this.notify();
  }

  setPausedSnapshot(snapshot: FooterPausedLogsSnapshot | null): void {
    if (this.state.pausedSnapshot === snapshot) return;
    this.state = { ...this.state, pausedSnapshot: snapshot };
    this.notify();
  }

  setSearchQuery(searchQuery: string): void {
    if (this.state.searchQuery === searchQuery) return;
    this.state = { ...this.state, searchQuery };
    this.notify();
  }

  resetLogFilters(): void {
    if (
      this.state.channel === INITIAL_STATE.channel &&
      this.state.direction === INITIAL_STATE.direction &&
      this.state.errorsOnly === INITIAL_STATE.errorsOnly &&
      this.state.searchQuery === INITIAL_STATE.searchQuery
    ) {
      return;
    }
    this.state = {
      ...this.state,
      channel: INITIAL_STATE.channel,
      direction: INITIAL_STATE.direction,
      errorsOnly: INITIAL_STATE.errorsOnly,
      searchQuery: INITIAL_STATE.searchQuery,
    };
    this.notify();
  }

  private notify(): void {
    for (const listener of this.listeners) listener();
  }
}

const footerUiStore = new FooterUiStore();

export function useFooterUiState(): FooterUiState {
  return useSyncExternalStore(
    footerUiStore.subscribe,
    footerUiStore.getSnapshot,
    () => INITIAL_STATE,
  );
}

export function setFooterChannelFilter(channel: FooterChannelFilter): void {
  footerUiStore.setChannel(channel);
}

export function setFooterDirectionFilter(direction: FooterDirectionFilter): void {
  footerUiStore.setDirection(direction);
}

export function setFooterErrorsOnly(errorsOnly: boolean): void {
  footerUiStore.setErrorsOnly(errorsOnly);
}

export function setFooterLogsPaused(
  paused: boolean,
  snapshot: FooterPausedLogsSnapshot | null = null,
): void {
  footerUiStore.setPaused(paused, snapshot);
}

export function setFooterPausedSnapshot(
  snapshot: FooterPausedLogsSnapshot | null,
): void {
  footerUiStore.setPausedSnapshot(snapshot);
}

export function setFooterSearchQuery(searchQuery: string): void {
  footerUiStore.setSearchQuery(searchQuery);
}

export function resetFooterLogFilters(): void {
  footerUiStore.resetLogFilters();
}
