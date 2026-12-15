"use client";

import { cva } from "class-variance-authority";
import type { Ref } from "react";

import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { DisabledReason } from "@/shared/ui/DisabledReason";

import { SectionHeader } from "../ui/SectionHeader";
import { LAUNCH_TILES } from "./LaunchTiles.model";

const tileVariants = cva("fm-start-tile", {
  variants: {
    tone: {
      fdm: "fm-start-tile--fdm",
      fem: "fm-start-tile--fem",
      import: "fm-start-tile--import",
      template: "fm-start-tile--template",
      analyze: "fm-start-tile--analyze",
      script: "fm-start-tile--script",
      remote: "fm-start-tile--remote",
    },
  },
});

export interface LaunchTilesProps {
  /** Keyed by command id; a missing entry means the tile is enabled. */
  readonly disabledReasons: Readonly<Record<string, string | null>>;
  /** Attached to the first enabled tile, which takes focus on mount. */
  readonly initialFocusRef?: Ref<HTMLButtonElement>;
  readonly onRunCommand: (commandId: string) => void;
}

/**
 * The ways to start work. They render in every index state, including
 * the error state, because nothing on this screen may block creating or
 * opening a project.
 */
export function LaunchTiles({ disabledReasons, initialFocusRef, onRunCommand }: LaunchTilesProps) {
  const microLab = useMicroLabEnabled();
  const focusIndex = LAUNCH_TILES.findIndex(
    (tile) => (disabledReasons[tile.commandId] ?? null) === null,
  );
  return (
    <section aria-labelledby="fm-start-launch-title" className="fm-start-section">
      <SectionHeader id="fm-start-launch-title" title="Start something new" />
      <div className="fm-start-tiles">
        {LAUNCH_TILES.map((tile, index) => {
          const Icon = tile.icon;
          const remote = microLab && tile.id === "remote";
          const reason = disabledReasons[tile.commandId] ?? null;
          const nameId = `fm-start-tile-${tile.id}-name`;
          const descriptionId = `fm-start-tile-${tile.id}-desc`;
          const footId = `fm-start-tile-${tile.id}-foot`;
          const button = (
            <button
              aria-describedby={`${descriptionId} ${footId}`}
              aria-keyshortcuts={tile.keys}
              aria-labelledby={nameId}
              className={tileVariants({ tone: tile.tone })}
              data-command-id={tile.commandId}
              data-disabled={reason !== null ? "true" : undefined}
              disabled={reason !== null}
              key={reason === null ? tile.id : undefined}
              onClick={() => onRunCommand(tile.commandId)}
              ref={index === focusIndex ? initialFocusRef : undefined}
              type="button"
            >
              <span className="fm-start-tile__top">
                <span aria-hidden="true" className="fm-start-tile__glyph">
                  <Icon size={18} />
                </span>
                <span className="fm-start-tile__name" id={nameId}>
                  {remote ? "Remote" : tile.name}
                </span>
              </span>
              <span className="fm-start-tile__desc" id={descriptionId}>
                {remote ? "Queue a PCSS session or connect to a Fullmag server." : tile.description}
              </span>
              <span className="fm-start-tile__foot">
                <span
                  className="fm-start-tile__foot-text"
                  data-reason={reason !== null ? "true" : undefined}
                  id={footId}
                >
                  {reason ?? (remote ? "MicroLab · CPU · GPU" : tile.foot)}
                </span>
                {tile.shortcut && reason === null ? (
                  <kbd aria-hidden="true" className="fm-start-kbd">
                    {tile.shortcut}
                  </kbd>
                ) : null}
              </span>
            </button>
          );
          return reason !== null ? (
            <DisabledReason
              className="fm-start-tile-reason-wrap"
              key={tile.id}
              reason={reason}
            >
              {button}
            </DisabledReason>
          ) : (
            button
          );
        })}
      </div>
    </section>
  );
}
