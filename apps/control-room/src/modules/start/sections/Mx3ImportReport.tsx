"use client";

import { Copy, Download } from "lucide-react";
import { useId, useState } from "react";

import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { DisabledReason } from "@/shared/ui/DisabledReason";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { keyedOccurrences } from "@/shared/utils/keyedOccurrences";

import type { Mx3Translation } from "../model/mx3Import";
import { importSaveState, type ScriptSaver } from "../model/scriptOpen";
import { buildMx3ProjectSource, type ProjectCreator } from "../model/scriptProject";
import { CreateProjectAction } from "../ui/CreateProjectAction";
import { SourceEditor, SourceWell } from "./ImportSectionReview";

export interface Mx3ImportReportProps {
  readonly source?: string;
  readonly onEdit?: (source: string) => void;
  readonly fileName: string;
  readonly translation: Mx3Translation;
  readonly saver: ScriptSaver | null;
  readonly busy: boolean;
  /** Opens the native Save dialog for the translated script. */
  readonly onCreate: () => void;
  readonly onSave: () => void;
  readonly onCopy: () => void;
  readonly onDiscard: () => void;
  /** Creates a project from the translated script after consent; null without a project document service. */
  readonly projectCreator?: ProjectCreator | null;
}

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

/**
 * What the importer mapped and what it did not, shown before anything is
 * written. Nothing here is a success claim: every untranslated statement is
 * listed with its line and reason.
 */
export function Mx3ImportReport({
  fileName,
  source,
  onEdit,
  translation,
  saver,
  busy,
  onCreate,
  onSave,
  onCopy,
  onDiscard,
  projectCreator = null,
}: Mx3ImportReportProps) {
  const { supported, unsupported } = translation;
  const [pane, setPane] = useState<"report" | "source" | "translation">("report");
  const caption = useId();
  const save = importSaveState(saver);
  const saveButton = (
    <Button
      disabled={!save.available || busy}
      onClick={onCreate}
      type="button"
      variant="secondary"
      size="sm"
    >
      Save translated script…
    </Button>
  );

  return (
    <section aria-label="Import report" className="fm-data-panel fm-data-pad fm-data-mx3">
      <div className="fm-data-row fm-data-spread">
        {source !== undefined ? (
          <SegmentedControl
            aria-label="Review content"
            onValueChange={setPane}
            options={[
              { value: "report", label: "Report" },
              { value: "source", label: "MuMax3" },
              { value: "translation", label: "Python" },
            ]}
            value={pane}
          />
        ) : <h2>Import report</h2>}
        <div className="fm-data-row">
          <Badge variant="success">{supported.length} mapped</Badge>
          <Badge variant={unsupported.length > 0 ? "warning" : "secondary"}>
            {unsupported.length} unmapped
          </Badge>
        </div>
      </div>
      <p>
        {plural(supported.length, "statement")} translated,{" "}
        {plural(unsupported.length, "statement")} not translated. Nothing is written until you confirm.
      </p>
      {pane !== "report" ? (
        <SourceWell
          text={pane === "translation" ? translation.script : source ?? ""}
          title={pane === "translation" ? "Translated Python" : "Original MuMax3"}
        />
      ) : unsupported.length > 0 ? (
        <>
          <p className="fm-start-notice fm-start-notice--warning" role="alert">
            The statements below are not in the translated script, so the Fullmag model differs from
            the mumax3 original. The same list is written at the top of the script.
          </p>
          <div
            aria-labelledby={caption}
            className="fm-authoring-table-region fm-data-table"
            role="region"
            tabIndex={0}
          >
            <table className="fm-start-report__unsupported">
              <caption className="fm-start-visually-hidden" id={caption}>
                Statements that were not translated
              </caption>
              <thead>
                <tr>
                  <th scope="col">Line</th>
                  <th scope="col">Statement</th>
                  <th scope="col">Reason</th>
                </tr>
              </thead>
              <tbody>
                {keyedOccurrences(unsupported, ({ line, text, reason }) =>
                  JSON.stringify([line, text, reason]),
                ).map(({ item, key }) => (
                  <tr key={key}>
                    <th scope="row">{item.line > 0 ? item.line : "n/a"}</th>
                    <td className="fm-start-formats__ext" data-label="Statement">
                      {item.text}
                    </td>
                    <td data-label="Reason">{item.reason}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      ) : (
        <p className="fm-start-inspector__note">Every statement in the source was translated.</p>
      )}

      {!translation.runnable ? (
        <p className="fm-start-notice fm-start-notice--warning" role="alert">
          The script is incomplete and stops when run: {translation.blockers.join("; ")}. You can
          still save it and finish it by hand.
        </p>
      ) : null}

      {pane === "report" && supported.length > 0 ? (
        <details className="fm-authoring-details fm-start-report__translated">
          <summary>Translated statements ({supported.length})</summary>
          <div className="fm-authoring-details__body">
            <ul className="fm-start-report__list">
              {supported.map((entry) => (
                <li className="fm-start-formats__ext" key={entry}>
                  {entry}
                </li>
              ))}
            </ul>
          </div>
        </details>
      ) : null}

      <div className="fm-data-row">
        {!save.available && save.reason ? (
          <DisabledReason reason={save.reason}>{saveButton}</DisabledReason>
        ) : (
          saveButton
        )}
        <Button disabled={busy} onClick={onSave} size="sm" type="button" variant="secondary">
          <Download aria-hidden="true" data-icon="inline-start" size={14} /> Download script
        </Button>
        <Button disabled={busy} onClick={onCopy} size="sm" type="button" variant="secondary">
          <Copy aria-hidden="true" data-icon="inline-start" size={14} /> Copy script
        </Button>
        {source !== undefined && onEdit ? (
          <SourceEditor
            disabled={busy}
            mx3
            onApply={(text) => { onEdit(text); setPane("report"); }}
            text={source}
          />
        ) : null}
      </div>
      <div className="fm-data-row fm-data-actions">
        <Button disabled={busy} onClick={onDiscard} type="button" variant="ghost">Discard</Button>
        <CreateProjectAction
          creator={projectCreator}
          disabled={busy || !translation.runnable}
          source={buildMx3ProjectSource(fileName, translation)}
          variant="primary"
        />
      </div>
      <details className="fm-authoring-details">
        <summary>Saving and evaluating the script</summary>
        <p className="fm-authoring-details__body">
        Save translated script asks where to save the .py file, lists it under Recent scripts and
        selects it. Nothing runs until you choose Run in new window. Create project, after you
        confirm, evaluates the translated script twice. The first evaluation reads its model into a
        project that keeps the script. The second checks the round trip. The solver stays idle. Any
        side effects or random choices in the script happen on each evaluation.
        </p>
      </details>
    </section>
  );
}
