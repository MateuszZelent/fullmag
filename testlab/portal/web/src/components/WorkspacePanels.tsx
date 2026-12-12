import { Component, useEffect, useRef, useState, type ReactNode } from "react";
import { LoaderCircle, RefreshCw, X } from "lucide-react";
import { PortalDialog } from "./PortalDialog";

export function useMediaQuery(query: string) {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const media = window.matchMedia(query);
    const update = () => setMatches(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, [query]);
  return matches;
}

export function PanelDrawer({ side, title, children, onClose }: {
  side: "left" | "right"; title: string; children: ReactNode; onClose: () => void;
}) {
  return (
    <PortalDialog label={title} onDismiss={onClose} className={"tl-sheet tl-sheet--" + side}>
      <div className="tl-sheet__body">
        <div className="tl-sheet__head">
          <h2>{title}</h2>
          <button type="button" className="tl-icon-btn" onClick={onClose} aria-label="Zamknij panel">
            <X size={18} aria-hidden="true" />
          </button>
        </div>
        {children}
      </div>
    </PortalDialog>
  );
}

type Edge = "left" | "right" | "bottom";

const dimensions = {
  left: { min: 240, max: 440, label: "Szerokość drzewa badania" },
  right: { min: 288, max: 520, label: "Szerokość inspektora" },
  bottom: { min: 140, max: 440, label: "Wysokość panelu aktywności" },
};

export function PanelSeparator({ edge, size, initial, onResize }: {
  edge: Edge; size: number; initial: number; onResize: (next: number) => void;
}) {
  const start = useRef(0);
  const { min, max, label } = dimensions[edge];
  const horizontal = edge === "bottom";
  const direction = edge === "left" ? 1 : -1;
  const set = (next: number) => onResize(Math.max(min, Math.min(max, Math.round(next))));
  return (
    <div role="separator" aria-orientation={horizontal ? "horizontal" : "vertical"}
      aria-label={label} aria-valuenow={size} aria-valuemin={min} aria-valuemax={max}
      tabIndex={0} className="tl-divider"
      onDoubleClick={() => set(initial)}
      onPointerDown={event => {
        event.currentTarget.setPointerCapture(event.pointerId);
        start.current = size - direction * (horizontal ? event.clientY : event.clientX);
      }}
      onPointerMove={event => {
        if (event.currentTarget.hasPointerCapture(event.pointerId)) {
          set(start.current + direction * (horizontal ? event.clientY : event.clientX));
        }
      }}
      onKeyDown={event => {
        const { key } = event;
        if (key === (horizontal ? "ArrowUp" : "ArrowLeft")) set(size - direction * 16);
        else if (key === (horizontal ? "ArrowDown" : "ArrowRight")) set(size + direction * 16);
        else if (key === "Home") set(min);
        else if (key === "End") set(max);
        else if (key === "Enter") set(initial);
        else return;
        event.preventDefault();
      }}
    />
  );
}

export function LoadingView({ label = "Wczytywanie widoku…" }: { label?: string }) {
  return <div className="tl-view-loading" role="status">
    <LoaderCircle className="tl-spin" size={18} aria-hidden="true" />{label}
  </div>;
}

/** Keep other views usable if an asset from the previous Hub build is no longer available. */
export class ViewBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="tl-empty-state" role="alert">
        <h2>Nie udało się otworzyć widoku</h2>
        <p>Sprawdź połączenie z Hubem. Odświeżenie strony pobierze bieżącą wersję portalu.</p>
        <button className="fm-button fm-button--secondary" type="button" onClick={() => window.location.reload()}>
          <RefreshCw size={15} aria-hidden="true" /> Odśwież stronę
        </button>
      </div>
    );
  }
}
