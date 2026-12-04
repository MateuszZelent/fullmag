import { useEffect, useRef, useState } from "react";

import type { ScenarioRecord } from "@testlab/contracts";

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
  const [query, setQuery] = useState("");
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!props.open) return;
    setQuery("");
    inputRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") props.onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [props.open, props.onClose]);

  if (!props.open) return null;

  const q = query.trim().toLowerCase();
  const matchedActions = props.actions.filter(
    (a) =>
      !q || a.label.toLowerCase().includes(q) || a.detail.toLowerCase().includes(q),
  );
  const matchedScenarios = props.scenarios.filter(
    (s) =>
      !q ||
      s.scenario_id.toLowerCase().includes(q) ||
      s.title.toLowerCase().includes(q),
  );

  return (
    <div
      className="tl-palette-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="Paleta poleceń TestLab"
      onClick={props.onClose}
    >
      <div className="tl-palette-dialog" onClick={(e) => e.stopPropagation()}>
        <input
          ref={inputRef}
          className="tl-palette-input"
          placeholder="Wpisz nazwę scenariusza albo polecenie TestLab…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <div className="tl-palette-list">
          {matchedActions.map((action) => (
            <button
              key={action.id}
              type="button"
              className="tl-menu-item"
              onClick={() => {
                props.onClose();
                action.onRun();
              }}
            >
              <span>{action.label}</span>
              <span className="tl-menu-shortcut">{action.detail}</span>
            </button>
          ))}
          {matchedScenarios.length > 0 ? <div className="tl-menu-sep" /> : null}
          {matchedScenarios.map((scenario) => (
            <button
              key={scenario.scenario_id}
              type="button"
              className="tl-menu-item"
              onClick={() => {
                props.onClose();
                props.onSelectScenario(scenario.scenario_id);
              }}
            >
              <span>{scenario.title}</span>
              <span className="tl-menu-shortcut">
                {scenario.scenario_id} · v{scenario.latest_version_number}
              </span>
            </button>
          ))}
          {matchedActions.length === 0 && matchedScenarios.length === 0 ? (
            <p style={{ margin: 8, fontSize: 12, color: "var(--fm-text-muted)" }}>
              Brak dopasowań dla „{query}”.
            </p>
          ) : null}
        </div>
      </div>
    </div>
  );
}
