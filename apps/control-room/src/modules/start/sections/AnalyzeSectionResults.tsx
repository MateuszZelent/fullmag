"use client";

import {
  ArrowUpRight, ChartSpline, ChevronRight, CircleCheck, Copy, Database, FolderOpen,
  GitCompareArrows, Info, Search,
} from "lucide-react";
import { useState, type ReactNode } from "react";

import { useOptionalKernel } from "@/kernel/KernelContext";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/shared/ui/Tooltip";

import { FilenameLabel } from "../home/filenameParts";
import { framesSummaryLine } from "../model/framesModel";
import { formatBytes, formatOpened, shortenPath } from "../model/recentIndex";
import { resultChip, resultSourceName } from "../model/resultModel";
import { copyText, displayPath } from "../model/scriptRowModel";
import { useWorkspaceItemDetail, useWorkspaceItems } from "../model/useWorkspaceItems";
import { thumbnailSource } from "../model/workspaceApiAdapters";
import { metaString, type ApiWorkspaceItem, type ResultDetail } from "../model/workspaceApiTypes";
import { ProjectThumb } from "../ui/ProjectThumb";
import { StatusPill } from "../ui/StatusPill";

import { resultProjectId } from "./AnalyzeSection.model";
import { AnalyzeLivePreview } from "./AnalyzeSectionChart";

interface ResultsProps {
  readonly recentResults?: readonly ApiWorkspaceItem[];
  readonly onOpen: (item: ApiWorkspaceItem, compare?: ApiWorkspaceItem) => void;
  readonly onPickSource: () => void;
}

export function AnalyzeResults(props: ResultsProps) {
  const kernel = useOptionalKernel();
  return props.recentResults === undefined && kernel !== null ? (
    <LiveResults {...props} />
  ) : (
    <ResultsBench {...props} />
  );
}

// Filter by kind on the server before its limit. Include missing entries so
// the response length still tells us when the index window may be incomplete.
const RESULT_QUERY = { kind: "result", sort: "last_used", limit: 500, includeMissing: true } as const;

function availableResult(item: ApiWorkspaceItem): boolean {
  return item.kind === "result" && item.status !== "missing";
}

function LiveResults(props: ResultsProps) {
  const { state, refresh, thumbnailUrl } = useWorkspaceItems(RESULT_QUERY);
  if (state.kind === "loading") return <p className="fm-data-note" role="status">Reading indexed result datasets…</p>;
  if (state.kind !== "ready") {
    return (
      <div className="fm-data-row fm-data-note" role="status">
        <span>{state.kind === "error" ? state.message : state.reason}</span>
        <Button onClick={refresh} size="sm" type="button">Retry</Button>
      </div>
    );
  }
  return (
    <>
      {state.list.outcome.detail ? <p className="fm-data-note" role="status">{state.list.outcome.detail}</p> : null}
      <ResultsBench
        {...props}
        live
        partial={state.list.items.length + state.list.skipped >= RESULT_QUERY.limit}
        recentResults={state.list.items}
        thumbnailUrl={thumbnailUrl}
      />
    </>
  );
}

type ThumbnailUrl = (id: string) => string;

interface PickListProps {
  readonly items: readonly ApiWorkspaceItem[];
  readonly selectedId?: string;
  readonly thumbnailUrl?: ThumbnailUrl;
  readonly onSelect: (item: ApiWorkspaceItem) => void;
}

function ResultList({ items, selectedId, thumbnailUrl, onSelect }: PickListProps) {
  return (
    <div className="fm-data-list">
      {items.map((item) => {
        const selected = item.id === selectedId;
        const chip = resultChip(item);
        const source = resultSourceName(item);
        const src = thumbnailSource(item, thumbnailUrl);
        const details = [metaString(item, "solver"), item.sizeBytes != null ? formatBytes(item.sizeBytes) : null,
          source || shortenPath(displayPath(item.path), 2)].filter(Boolean).join(" · ");
        return (
          <button
            aria-pressed={selectedId ? selected : undefined}
            className="fm-data-pick"
            data-result-id={item.id}
            key={item.id}
            onClick={() => onSelect(item)}
            type="button"
          >
            {src ? <ProjectThumb size="row" src={src} status={item.status} /> :
              <span className="fm-data-glyph"><ChartSpline aria-hidden="true" data-icon="inline-start" size={20} /></span>}
            <span>
              <strong><FilenameLabel value={item.name} /></strong>
              <span>{details}</span>
              {chip ? <StatusPill label={chip.label || undefined} status={chip.status} /> : null}
            </span>
            {selected ? <CircleCheck aria-hidden="true" data-icon="inline-end" size={16} /> :
              <ChevronRight aria-hidden="true" data-icon="inline-end" size={16} />}
          </button>
        );
      })}
    </div>
  );
}

const RESULTS_PAGE_SIZE = 20;

function MatchList(props: PickListProps) {
  const [visibleCount, setVisibleCount] = useState(RESULTS_PAGE_SIZE);
  if (!props.items.length) return <p role="status">No results match this search.</p>;
  return (
    <>
      <ResultList {...props} items={props.items.slice(0, visibleCount)} />
      {props.items.length > visibleCount ? (
        <Button onClick={() => setVisibleCount(visibleCount + RESULTS_PAGE_SIZE)} type="button" variant="ghost">
          Show more ({visibleCount} of {props.items.length})
        </Button>
      ) : null}
    </>
  );
}

function canCompare(a: ApiWorkspaceItem, b: ApiWorkspaceItem): boolean {
  return a.id !== b.id && a.path !== b.path;
}

function IndexMatches({ term, exclude, ...props }: PickListProps & {
  readonly term: string;
  readonly exclude?: ApiWorkspaceItem;
}) {
  const { state, refresh } = useWorkspaceItems({ ...RESULT_QUERY, search: term });
  if (state.kind === "loading") return <p role="status">Searching the result index…</p>;
  if (state.kind !== "ready") {
    return (
      <div className="fm-data-row" role="status">
        <span>{state.kind === "error" ? state.message : state.reason}</span>
        <Button onClick={refresh} size="sm" type="button">Retry</Button>
      </div>
    );
  }
  const known = new Set(props.items.map((item) => item.id));
  const additional = state.list.items.filter((item) =>
    availableResult(item) && !known.has(item.id) && (!exclude || canCompare(item, exclude)));
  return (
    <>
      {state.list.items.length + state.list.skipped >= RESULT_QUERY.limit ? (
        <p role="status">The index returned its first {RESULT_QUERY.limit} matches. Refine the name or path to narrow the search.</p>
      ) : null}
      <MatchList {...props} items={[...props.items, ...additional]} />
    </>
  );
}

function ResultChooser({ exclude, partial, onSelect, ...props }: PickListProps & {
  readonly exclude?: ApiWorkspaceItem;
  readonly partial?: boolean;
}) {
  const compare = Boolean(exclude);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [indexTerm, setIndexTerm] = useState("");
  const term = query.trim().toLowerCase();
  const matches = open && term ? props.items.filter((item) =>
    [item.name, item.id, item.path, resultProjectId(item), metaString(item, "run_id"), resultSourceName(item)]
      .some((value) => value?.toLowerCase().includes(term))) : props.items;
  function search(value: string) {
    setQuery(value);
    setIndexTerm("");
  }
  function choose(item: ApiWorkspaceItem) {
    onSelect(item);
    search("");
    setOpen(false);
  }
  const label = compare ? "Compare results" : "Find result";
  return (
    <Dialog onOpenChange={(value) => { setOpen(value); search(""); }} open={open}>
      {compare ? (
        <DialogTrigger asChild>
          <Button size="sm" type="button">
            <GitCompareArrows aria-hidden="true" data-icon="inline-start" size={15} />{props.selectedId ? "Change run…" : "Compare…"}
          </Button>
        </DialogTrigger>
      ) : (
        <TooltipProvider><Tooltip>
          <TooltipTrigger asChild>
            <DialogTrigger asChild>
              <Button aria-label={label} size="icon" type="button" variant="ghost">
                <Search aria-hidden="true" data-icon="inline-start" size={17} />
              </Button>
            </DialogTrigger>
          </TooltipTrigger>
          <TooltipContent>{label}</TooltipContent>
        </Tooltip></TooltipProvider>
      )}
      <DialogContent className="fm-data-dialog fm-data-picker">
        <DialogHeader>
          <DialogTitle>{label}</DialogTitle>
          <DialogDescription>{compare ? "Choose another run. Only matching quantities and units share a plot." :
            "Search indexed results by name, path or identifier."}</DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          <search>
            {partial ? (
              <p>Filter the first {RESULT_QUERY.limit} entries by identifier, or search the full index by name or path.</p>
            ) : null}
            <form className="fm-data-row" onSubmit={(event) => {
              event.preventDefault();
              if (partial && term) setIndexTerm(query.trim());
            }}>
              <Input aria-label="Search indexed results" autoCapitalize="none" autoComplete="off" autoCorrect="off"
                name="result" onChange={(event) => search(event.target.value)} placeholder="Search results" spellCheck={false} type="search" value={query} />
              {partial ? <Button disabled={!term} size="sm" type="submit">Search full index</Button> : null}
            </form>
          </search>
          {indexTerm ? (
            <IndexMatches {...props} exclude={exclude} items={matches} onSelect={choose} term={indexTerm} />
          ) : (
            <MatchList {...props} items={matches} key={term} onSelect={choose} />
          )}
        </div>
        <DialogFooter><DialogClose asChild><Button type="button">Cancel</Button></DialogClose></DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function LiveDetails({ item }: { readonly item: ApiWorkspaceItem }) {
  const state = useWorkspaceItemDetail(item.id);
  const answer = state.kind === "ready" ? state.answer : undefined;
  const detail = answer?.detail?.kind === "result" ? answer.detail : undefined;
  return (
    <>
      {state.kind === "loading" ? <p role="status">Reading run details…</p> : null}
      {state.kind === "error" || state.kind === "unavailable" ? (
        <p role="status">{state.kind === "error" ? state.message : state.reason}</p>
      ) : null}
      <RunFacts detail={detail} item={answer?.item ?? item} linkedSource={answer?.linkedSource} />
    </>
  );
}

function RunFacts({ item, detail, linkedSource }: {
  readonly item: ApiWorkspaceItem;
  readonly detail?: ResultDetail;
  readonly linkedSource?: ApiWorkspaceItem;
}) {
  const [notice, setNotice] = useState("");
  const run = detail?.runId ?? metaString(item, "run_id");
  const project = resultProjectId(item, linkedSource);
  const facts = [
    ["Run ID", run], ["Project ID", project], ["Workspace item", item.id], ["Source", resultSourceName(item)],
    ["Status", detail?.status ?? resultChip(item)?.label], ["Method", metaString(item, "solver")],
    ["Grid", detail?.grid], ["Frames", detail?.framesIndex ? framesSummaryLine(detail.framesIndex) : detail?.frames?.toLocaleString("en-US")],
    ["Quantities", detail?.quantities.join(", ")], ["Size", formatBytes(detail?.totalBytes ?? item.sizeBytes)],
    ["Modified", item.modifiedAt ? formatOpened(item.modifiedAt) : null],
  ] as const;
  const copy = async (text: string) => setNotice(await copyText(text) ? "Copied." : "Clipboard access is unavailable.");
  return (
    <>
      {detail?.readError ? <p role="alert">{detail.readError}</p> : null}
      <dl>{facts.map(([name, value]) => value ? <div key={name}><dt>{name}</dt><dd>{value}</dd></div> : null)}</dl>
      <code>{displayPath(item.path)}</code>
      <div className="fm-data-row">
        {project && run ? (
          <Button onClick={() => void copy([project, run].join("\n"))} size="sm" type="button">Copy IDs</Button>
        ) : null}
        <Button onClick={() => void copy(item.path)} size="sm" type="button">
          <Copy aria-hidden="true" data-icon="inline-start" size={15} />Copy path
        </Button>
        <span role="status">{notice}</span>
      </div>
    </>
  );
}

interface BenchProps extends ResultsProps {
  readonly live?: boolean;
  readonly partial?: boolean;
  readonly thumbnailUrl?: ThumbnailUrl;
}

interface ResultPick {
  readonly id: string;
  /** Only keep a search hit if it was outside the current index page. */
  readonly outside?: ApiWorkspaceItem;
}

function ResultsBench({ live, partial, recentResults, onOpen, onPickSource, thumbnailUrl }: BenchProps) {
  const [primary, setPrimary] = useState<ResultPick>();
  const [comparison, setComparison] = useState<ResultPick>();
  const items = (recentResults ?? []).filter(availableResult);
  function selection(item: ApiWorkspaceItem): ResultPick {
    return { id: item.id, outside: partial && !items.some((entry) => entry.id === item.id) ? item : undefined };
  }
  function resolve(pick: ResultPick | undefined) {
    if (!pick) return undefined;
    const current = recentResults?.find((item) => item.id === pick.id) ?? (partial ? pick.outside : undefined);
    return current && availableResult(current) ? current : undefined;
  }
  function pick(item: ApiWorkspaceItem) {
    setPrimary(selection(item));
    setComparison(undefined);
  }
  const selected = resolve(primary) ?? items[0];
  if (!selected) {
    return (
      <section className="fm-data-panel fm-data-empty" data-start-analyze-recent="true">
        <span className="fm-data-glyph"><Database aria-hidden="true" size={32} /></span>
        <h2>{partial ? "No available results in the first " + RESULT_QUERY.limit + " entries" :
          recentResults?.length ? "No available indexed results" : "No indexed results yet"}</h2>
        {partial ? <ResultChooser items={items} onSelect={pick} partial thumbnailUrl={thumbnailUrl} /> : null}
        <p>Open a saved result or load a trajectory to inspect it in Analyze Studio.</p>
        <Button onClick={onPickSource} type="button" variant="primary">
          <FolderOpen aria-hidden="true" data-icon="inline-start" size={16} />Add a source
        </Button>
      </section>
    );
  }

  const others = items.filter((item) => canCompare(item, selected));
  const compared = resolve(comparison);
  const compare = compared && canCompare(compared, selected) ? compared : undefined;
  const recent = items.slice(0, 4);
  if (!recent.includes(selected)) recent.splice(3, 1, selected);
  const actions = (tableButton?: ReactNode) => (
    <div className="fm-data-row fm-data-actions">
      {others.length || partial ? (
        <ResultChooser exclude={selected} items={others} onSelect={(item) => setComparison(selection(item))}
          partial={partial} selectedId={compare?.id} thumbnailUrl={thumbnailUrl} />
      ) : null}
      {compare ? <Button onClick={() => setComparison(undefined)} size="sm" type="button" variant="ghost">Remove comparison</Button> : null}
      {tableButton}
      <Button
        aria-label={"Open " + selected.name + " in Analyze Studio"}
        data-action="open-indexed-result"
        onClick={() => onOpen(selected, compare)}
        type="button"
        variant="primary"
      >
        <ArrowUpRight aria-hidden="true" data-icon="inline-start" size={16} />Open in Analyze
      </Button>
    </div>
  );
  const fallback = (
    <div className="fm-data-fallback">
      <ChartSpline aria-hidden="true" size={32} />
      <h3>{selected.name}</h3>
      <p>No scalar time series is available for this preview. Open the result to inspect its datasets.</p>
      {compare ? <p>Comparison pinned for Analyze Studio · {compare.name}</p> : null}
    </div>
  );
  return (
    <div className="fm-data-bench" data-start-analyze-recent="true">
      <section className="fm-data-panel fm-data-pad fm-data-chart">
        {live ? <AnalyzeLivePreview actions={actions} compare={compare} fallback={fallback} item={selected} key={selected.id} /> : (
          <><h2>Result preview</h2>{fallback}{actions()}</>
        )}
      </section>
      <section className="fm-data-panel fm-data-pad fm-data-recent">
        <div className="fm-data-row fm-data-spread">
          <h2>Recent results</h2>
          <ResultChooser items={items} onSelect={pick} partial={partial} selectedId={selected.id} thumbnailUrl={thumbnailUrl} />
        </div>
        <ResultList items={recent} onSelect={pick} selectedId={selected.id} thumbnailUrl={thumbnailUrl} />
        <div className="fm-data-row fm-data-spread fm-data-index">
          <span>
            <Database aria-hidden="true" size={14} />
            {partial ? items.length + " available in first " + RESULT_QUERY.limit :
              items.length + " indexed " + (items.length === 1 ? "result" : "results")}
          </span>
          <Dialog>
            <DialogTrigger asChild>
              <Button size="sm" type="button" variant="ghost">
                <Info aria-hidden="true" data-icon="inline-start" size={15} />Run details
              </Button>
            </DialogTrigger>
            <DialogContent className="fm-data-dialog fm-data-details">
              <DialogHeader>
                <DialogTitle>{selected.name}</DialogTitle>
                <DialogDescription>Read-only result details</DialogDescription>
              </DialogHeader>
              <div className="fm-dialog__body">
                {live ? <LiveDetails item={selected} /> : <RunFacts item={selected} />}
              </div>
              <DialogFooter><DialogClose asChild><Button type="button">Close</Button></DialogClose></DialogFooter>
            </DialogContent>
          </Dialog>
        </div>
      </section>
    </div>
  );
}
