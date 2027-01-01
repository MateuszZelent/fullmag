"use client";

import { Check, ChevronsUpDown, Folder } from "lucide-react";
import { useRef, useState } from "react";

import { Button } from "@/shared/ui/Button";
import { Command, CommandEmpty, CommandInput, CommandItem, CommandList } from "@/shared/ui/Command";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";

import type { MicroLabQueueReply } from "@/kernel/api/apiTypes";

import { matches } from "./microLabSearch";

type Catalog = Extract<MicroLabQueueReply, { operation: "catalog" }>;

export function MicroLabProjectPicker({ projects, value, select, id, onClear }: {
  projects: Catalog["projects"];
  value: number | null;
  select: (project: number) => void;
  onClear?: () => void;
  id: string;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const current = projects.find(project => project.id === value);
  return (
    <div className="fm-ml-field">
      <label htmlFor={id}>Project</label>
      <Popover open={open} onOpenChange={next => { setOpen(next); setQuery(""); }}>
        <PopoverTrigger asChild>
          <Button type="button" className="fm-ml-project" id={id} disabled={!projects.length && !onClear}
            onKeyDown={event => {
              if (event.key.length === 1 && event.key !== " " && !event.ctrlKey && !event.altKey && !event.metaKey) {
                event.preventDefault();
                setQuery(event.key);
                setOpen(true);
              }
            }}>
            <Folder size={15} aria-hidden="true" />
            <span title={current?.name}>{current?.name ?? (onClear ? "No MicroLab project" : "Search projects…")}</span>
            <ChevronsUpDown size={14} aria-hidden="true" />
          </Button>
        </PopoverTrigger>
        <PopoverContent onOpenAutoFocus={event => {
          event.preventDefault();
          input.current?.focus();
          input.current?.setSelectionRange(query.length, query.length);
        }} align="start" className="fm-ml-menu" aria-label="Select project">
          <Command label="Search projects" shouldFilter={false}>
            <CommandInput ref={input} value={query} onValueChange={setQuery} placeholder="Project name or ID…" />
            <CommandList>
              <CommandEmpty>No projects match this search.</CommandEmpty>
              {onClear && matches("No MicroLab project sync to this computer", query) && (
                <CommandItem value="no-pcss-project" onSelect={() => { onClear(); setOpen(false); setQuery(""); }}>
                  <span>No MicroLab project · sync to this computer</span>
                  {value === null && <Check size={14} aria-hidden="true" />}
                </CommandItem>
              )}
              {projects.filter(p => matches(`${p.name} #${p.id}`, query)).map(project => (
                <CommandItem key={project.id} value={String(project.id)}
                  onSelect={() => { select(project.id); setOpen(false); setQuery(""); }}>
                  <Folder aria-hidden="true" size={14} />
                  <span>{project.name}</span>
                  <small>#{project.id}</small>
                  {value === project.id && <Check size={14} aria-hidden="true" />}
                </CommandItem>
              ))}
            </CommandList>
          </Command>
        </PopoverContent>
      </Popover>
    </div>
  );
}
