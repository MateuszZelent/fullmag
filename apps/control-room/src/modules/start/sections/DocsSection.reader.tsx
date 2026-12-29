"use client";

import {
  ArrowRight, ArrowUp, ArrowUpRight, BookOpen, Bookmark, BookmarkCheck, ChevronRight, ExternalLink, Library, Link2,
} from "lucide-react";
import { useRef } from "react";

import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { toast } from "@/shared/ui/toastStore";

import { onlineDocsUrl } from "../model/docs";
import { copyScript } from "../model/scriptExport";
import { GUIDES, type Guide } from "./DocsSection.model";
import { inspectStudy, LibraryIconButton, StudyModel, StudyScript, studyById } from "./LibraryStudy";
import { libraryPreferences, useLibraryPreferences } from "./libraryPreferences";

export function PublishedDocs({ page }: { readonly page: string }) {
  const href = onlineDocsUrl(page);
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button type="button"><ExternalLink aria-hidden="true" data-icon="inline-start" size={16} />Published docs</Button>
      </DialogTrigger>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Published documentation</DialogTitle>
          <DialogDescription>Open the full reference in a new tab. Your reading position will be preserved here.</DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body"><code className="fm-library-url">{href}</code></div>
        <DialogFooter>
          <DialogClose asChild><Button type="button">Stay here</Button></DialogClose>
          <DialogClose asChild>
            <Button asChild variant="primary">
              <a href={href} target="_blank" rel="noopener noreferrer">
                Open online <ExternalLink aria-hidden="true" data-icon="inline-end" size={16} />
              </a>
            </Button>
          </DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function GuideReader({ guide, onGuide, onReference }: {
  readonly guide: Guide;
  readonly onGuide: (guide: Guide) => void;
  readonly onReference?: (path: string) => void;
}) {
  const { bookmarks, readingSize } = useLibraryPreferences();
  const saved = bookmarks.includes(guide.id);
  const study = guide.studyId && studyById(guide.studyId);
  const next = GUIDES[(GUIDES.indexOf(guide) + 1) % GUIDES.length];
  const article = useRef<HTMLElement>(null);

  return (
    <article
      aria-label={guide.heading}
      className="fm-library-panel fm-library-article"
      data-size={readingSize}
      ref={article}
      tabIndex={-1}
    >
      <div className="fm-library-between">
        <div className="fm-library-row fm-library-hint">
          <Library aria-hidden="true" size={16} />{guide.group}<ChevronRight aria-hidden="true" size={13} />{guide.title}
        </div>
        <div className="fm-library-row">
          <LibraryIconButton
            icon={saved ? BookmarkCheck : Bookmark}
            label={saved ? "Remove bookmark" : "Bookmark page"}
            onClick={() => {
              libraryPreferences.toggle("bookmarks", guide.id);
              toast.info(saved ? "Bookmark removed" : "Page bookmarked");
            }}
            pressed={saved}
          />
          <LibraryIconButton
            icon={Link2}
            label="Copy documentation link"
            onClick={async () => {
              if (await copyScript(onlineDocsUrl(guide.page))) toast.success("Documentation link copied");
              else toast.error("Clipboard unavailable");
            }}
          />
        </div>
      </div>
      <h2>{guide.heading}</h2>
      <p className="fm-library-abstract">{guide.summary}</p>
      {study && (
        <div className="fm-library-related">
          <div>
            <span className="fm-library-hint">Related study</span>
            <h3>{study.name}</h3>
            <Button onClick={() => inspectStudy(study.id)} size="sm" type="button">
              <ArrowUpRight aria-hidden="true" data-icon="inline-start" size={15} />Inspect template
            </Button>
          </div>
          <StudyModel className="fm-library-model--related" key={study.id} study={study} />
        </div>
      )}
      {guide.sections.map(([title, body], index) => (
        <section className="fm-library-prose" key={title}>
          <h3>{title}</h3>
          <p>{body}</p>
          {study && index === 0 && (guide.id === "python" || guide.id === study.id) && <StudyScript study={study} />}
        </section>
      ))}
      <div className="fm-library-row fm-library-doclinks">
        {onReference && (
          <Button onClick={() => onReference(guide.page)} size="sm" type="button">
            <BookOpen aria-hidden="true" data-icon="inline-start" size={15} />Full reference
          </Button>
        )}
        <Button asChild size="sm" variant="ghost">
          <a href={onlineDocsUrl(guide.page)} target="_blank" rel="noopener noreferrer">
            Open online <ExternalLink aria-hidden="true" data-icon="inline-end" size={14} />
          </a>
        </Button>
      </div>
      <footer className="fm-library-between fm-library-rule">
        <Button onClick={() => {
          article.current?.focus({ preventScroll: true });
          article.current?.scrollIntoView?.({ block: "start" });
        }} size="sm" type="button" variant="ghost">
          <ArrowUp aria-hidden="true" data-icon="inline-start" size={15} />Top
        </Button>
        <Button onClick={() => onGuide(next)} size="sm" type="button">
          {next.title}<ArrowRight aria-hidden="true" data-icon="inline-end" size={15} />
        </Button>
      </footer>
    </article>
  );
}
