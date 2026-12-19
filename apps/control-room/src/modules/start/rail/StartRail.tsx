"use client";

import { useEffect, useRef, type MouseEvent, type Ref } from "react";

import { useEmbeddedInstanceTab } from "@/kernel/layout/instanceTabs";
import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";

import type { StartSection } from "../model/startScreenState";

import { RAIL_SECTIONS, type RailEntry } from "./StartRail.model";

export interface StartRailProps {
  readonly onRunCommand: (commandId: string) => void;
  readonly ref?: Ref<HTMLDivElement>;
  readonly section: StartSection;
}

function isPlainLeftClick(event: MouseEvent<HTMLAnchorElement>): boolean {
  return (
    !event.defaultPrevented &&
    event.button === 0 &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.shiftKey &&
    !event.altKey
  );
}

function RailItemContent({ entry }: { readonly entry: RailEntry }) {
  const Icon = entry.icon;
  return (
    <>
      <Icon aria-hidden="true" size={16} />
      <span className="fm-start-rail__label">{entry.label}</span>
      {entry.count !== undefined ? (
        <span
          aria-hidden="true"
          className="fm-start-rail__count"
        >
          {entry.count}
        </span>
      ) : null}
      {entry.shortcut ? (
        <kbd aria-hidden="true" className="fm-start-kbd">
          {entry.shortcut}
        </kbd>
      ) : null}
    </>
  );
}

export function StartRail({
  onRunCommand,
  ref,
  section,
}: StartRailProps) {
  const nav = useRef<HTMLElement>(null);
  useEffect(() => {
    const link = nav.current?.querySelector?.<HTMLElement>('[aria-current="page"]');
    link?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [section]);
  const microLabEnabled = useMicroLabEnabled();
  const embedded = useEmbeddedInstanceTab();
  const sections = RAIL_SECTIONS.filter(
    (entry) => entry.id !== "microlab" || microLabEnabled,
  );

  return (
    <div className="fm-start__rail" ref={ref}>
      <nav ref={nav} aria-label="Start screen sections" className="fm-start-rail__landmark">
        <TooltipProvider delayDuration={250}>
          <ul className="fm-start-rail__nav">
            {sections.map((entry) => {
              const active = entry.id === section;
              return (
                <li className="fm-start-rail__entry" key={entry.id}>
                  <Tooltip>
                    <TooltipTrigger asChild>
                      {embedded ? (
                        <button
                          aria-current={active ? "page" : undefined}
                          aria-keyshortcuts={entry.keys}
                          className="fm-start-rail__item"
                          data-section={entry.id}
                          onClick={() => onRunCommand(entry.commandId)}
                          type="button"
                        >
                          <RailItemContent entry={entry} />
                        </button>
                      ) : (
                        <a
                          aria-current={active ? "page" : undefined}
                          aria-keyshortcuts={entry.keys}
                          className="fm-start-rail__item"
                          data-section={entry.id}
                          href={entry.href}
                          onClick={(event) => {
                            if (!isPlainLeftClick(event)) return;
                            event.preventDefault();
                            onRunCommand(entry.commandId);
                          }}
                        >
                          <RailItemContent entry={entry} />
                        </a>
                      )}
                    </TooltipTrigger>
                    <TooltipContent
                      className="fm-start-rail__tooltip"
                      side="right"
                    >
                      <span aria-hidden="true">{entry.label}</span>
                      {entry.shortcut ? (
                        <kbd className="fm-start-rail__tooltip-kbd">
                          {entry.shortcut}
                        </kbd>
                      ) : null}
                    </TooltipContent>
                  </Tooltip>
                </li>
              );
            })}
          </ul>
        </TooltipProvider>
      </nav>
    </div>
  );
}
