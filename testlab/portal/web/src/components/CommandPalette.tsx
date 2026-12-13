import { CornerDownLeft, FileSearch, Search, Terminal, X } from "lucide-react";
import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ScenarioRecord } from "@testlab/contracts";
import { searchTerms } from "../model/v2Helpers";
import { PortalDialog } from "./PortalDialog";

export interface CommandPaletteAction {
  readonly id: string;
  readonly label: string;
  readonly detail: string;
  readonly onRun: () => void;
}

export interface CommandPaletteProps {
  readonly open: boolean;
  readonly scenarios: readonly ScenarioRecord[];
  readonly actions: readonly CommandPaletteAction[];
  readonly onSelectScenario: (scenarioId: string) => void;
  readonly onClose: () => void;
}

export function CommandPalette(props: CommandPaletteProps) {
  return props.open ? <PaletteContent {...props} /> : null;
}

function PaletteContent(props: CommandPaletteProps) {
  const listId = useId();
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState(0);
  const selectedRef = useRef<HTMLDivElement>(null);
  const items = useMemo(() => {
    const matches = searchTerms(query);
    const actions = props.actions.filter(a => matches(a.label + " " + a.detail));
    const scenarios = props.scenarios
      .filter(s => matches(s.title + " " + s.scenario_id))
      .map(s => ({
        id: "scenario:" + s.scenario_id,
        label: s.title,
        detail: s.scenario_id,
        onRun: () => props.onSelectScenario(s.scenario_id),
      }));
    return [...actions, ...scenarios];
  }, [props.actions, props.scenarios, props.onSelectScenario, query]);
  const active = Math.min(selected, items.length - 1);

  useLayoutEffect(() => {
    selectedRef.current?.scrollIntoView({ block: "nearest" });
  }, [active, query]);

  function run(item: CommandPaletteAction | undefined) {
    if (!item) return;
    props.onClose();
    item.onRun();
  }

  return (
    <PortalDialog label="Paleta poleceń FullMagValid" className="tl-command-dialog" onDismiss={props.onClose}>
      <div className="tl-command-body">
        <div className="tl-command-query">
          <Search size={19} aria-hidden="true" />
          <input type="text" role="combobox" data-initial-focus aria-label="Szukaj scenariuszy i poleceń"
            aria-autocomplete="list" aria-expanded="true" aria-controls={listId}
            aria-activedescendant={active < 0 ? undefined : listId + "-" + active} autoComplete="off"
            placeholder="Szukaj scenariuszy i poleceń" value={query}
            onChange={event => { setSelected(0); setQuery(event.target.value); }}
            onKeyDown={event => {
              if (event.nativeEvent.isComposing || !items.length) return;
              switch (event.key) {
                case "ArrowDown": setSelected((active + 1) % items.length); break;
                case "ArrowUp": setSelected((active + items.length - 1) % items.length); break;
                case "Home": if (query && !event.ctrlKey) return; setSelected(0); break;
                case "End": if (query && !event.ctrlKey) return; setSelected(items.length - 1); break;
                case "Enter": run(items[active]); break;
                default: return;
              }
              event.preventDefault();
            }}
          />
          <button type="button" className="tl-icon-btn" onClick={props.onClose} aria-label="Zamknij wyszukiwanie">
            <X size={18} aria-hidden="true" />
          </button>
        </div>
        <div className="tl-command-list" role="listbox" aria-label="Wyniki" id={listId}>
          {items.map((item, index) => {
            const Icon = item.id.startsWith("scenario:") ? FileSearch : Terminal;
            return (
              <div role="option" key={item.id} id={listId + "-" + index} aria-selected={index === active}
                ref={index === active ? selectedRef : null}
                onMouseDown={event => event.preventDefault()} onClick={() => run(item)}>
                <Icon size={16} aria-hidden="true" />
                <span>{item.label}</span>
                <small>{item.detail}</small>
              </div>
            );
          })}
        </div>
        {items.length === 0 && <p className="tl-command-empty" role="status">Brak wyników. Spróbuj krótszej frazy.</p>}
        <div className="tl-command-hints" aria-hidden="true">
          <kbd>↑ ↓</kbd> Wybór <kbd><CornerDownLeft size={13} /></kbd> Otwórz <kbd>Esc</kbd> Zamknij
        </div>
      </div>
    </PortalDialog>
  );
}
