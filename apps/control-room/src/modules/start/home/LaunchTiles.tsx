"use client";

import { ChevronRight, GraduationCap } from "lucide-react";
import { cva } from "class-variance-authority";

import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { GridSample } from "@/shared/domain/mesh/GridSample";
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
  readonly onRunCommand: (commandId: string) => void;
}

/**
 * The ways to start work. They render in every index state, including
 * the error state, because nothing on this screen may block creating or
 * opening a project.
 */
export function LaunchTiles({ disabledReasons, onRunCommand }: LaunchTilesProps) {
  const microLab = useMicroLabEnabled();
  return (
    <section aria-labelledby="fm-start-launch-title" className="fm-start-section fm-overview-quick">
      <SectionHeader id="fm-start-launch-title" title="Quick start" />
      <div className="fm-start-tiles">
        {LAUNCH_TILES.map((tile) => {
          const Icon = tile.icon;
          const solver = tile.id === "fem" || tile.id === "fdm";
          const remote = microLab && tile.id === "remote";
          const reason = disabledReasons[tile.commandId] ?? null;
          const nameId = `fm-start-tile-${tile.id}-name`;
          const descriptionId = `fm-start-tile-${tile.id}-desc`;
          const footId = `fm-start-tile-${tile.id}-foot`;
          const labelIncludesFoot = solver && reason === null;
          const button = (
            <button
              aria-describedby={labelIncludesFoot ? descriptionId : `${descriptionId} ${footId}`}
              aria-keyshortcuts={tile.keys}
              aria-labelledby={labelIncludesFoot ? `${nameId} ${footId}` : nameId}
              className={tileVariants({ tone: tile.tone })}
              data-command-id={tile.commandId}
              data-disabled={reason !== null ? "true" : undefined}
              disabled={reason !== null}
              key={reason === null ? tile.id : undefined}
              onClick={() => onRunCommand(tile.commandId)}
              type="button"
            >
              <span className="fm-start-tile__top">
                <span aria-hidden="true" className="fm-start-tile__glyph">
                  {solver ? <GridSample fem={tile.id === "fem"} /> : <Icon size={17} />}
                </span>
                <span className="fm-start-tile__name" id={nameId}>
                  {remote ? "Remote" : tile.name}
                </span>
              </span>
              {!solver && <ChevronRight className="fm-quick-arrow" size={14} aria-hidden="true" />}
              <span className="fm-start-tile__desc" id={descriptionId}>
                {remote ? "Queue a MicroLab session or connect to a Fullmag server." : tile.description}
              </span>
              <span className="fm-start-tile__foot">
                <span
                  className="fm-start-tile__foot-text"
                  data-reason={reason !== null ? "true" : undefined}
                  id={footId}
                >
                  {labelIncludesFoot && " "}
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
            <DisabledReason className="fm-start-tile-reason-wrap" key={tile.id} reason={reason}>
              {button}
            </DisabledReason>
          ) : (
            button
          );
        })}
      </div>
      <button
        className="fm-quick-learn"
        type="button"
        onClick={() => onRunCommand("start.section.learn")}
      >
        <GraduationCap size={19} aria-hidden="true" /> Learn Fullmag{" "}
        <ChevronRight size={14} aria-hidden="true" />
      </button>
    </section>
  );
}
