import { ChevronLeft, ChevronRight } from "lucide-react";
import type { useStudyRuns } from "../hooks/useRunQueue";

export type StudyRuns = ReturnType<typeof useStudyRuns>;

export function StudyRunPages({ page }: { page: StudyRuns }) {
  return (
    <>
      {page.error && (
        <div className="tl-alert tl-alert--danger" role="alert">
          <span>{page.error}</span>{" "}
          <button type="button" className="fm-button fm-button--secondary" onClick={page.refresh}>Ponów odczyt</button>
        </div>
      )}
      {page.pending && !page.runs.length && <span role="status">Wczytywanie prób tej wersji…</span>}
      {(page.hasNext || page.number > 1) && (
        <div className="tl-study-run-pages" role="group" aria-label="Strony uruchomień tej wersji" aria-busy={page.pending}>
          <button type="button" className="tl-icon-btn" title="Nowsze próby" aria-label="Nowsze próby"
            disabled={page.pending || page.number <= 1} onClick={page.previous}>
            <ChevronLeft size={16} aria-hidden="true" />
          </button>
          <span aria-live="polite">Strona {page.number}</span>
          <button type="button" className="tl-icon-btn" title="Załaduj starsze" aria-label="Załaduj starsze"
            disabled={page.pending || !page.hasNext} onClick={page.next}>
            <ChevronRight size={16} aria-hidden="true" />
          </button>
        </div>
      )}
    </>
  );
}
