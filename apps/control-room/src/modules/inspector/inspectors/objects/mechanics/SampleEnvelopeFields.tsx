"use client";

import { Input } from "@/shared/ui/Input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";
import { Textarea } from "@/shared/ui/Textarea";

import type { MechanicalSamples } from "./mechanicalEnvelopeDraft";

export function SampleEnvelopeFields({ draft, onEdit }: {
  draft: MechanicalSamples & { envelopeKind: string };
  onEdit: (key: keyof MechanicalSamples, value: string) => void;
}) {
  if (draft.envelopeKind === "piecewise_linear") {
    return (
      <label className="flex flex-col gap-1">
        Time (s) and multiplier
        <Textarea aria-label="Envelope samples" spellCheck={false} rows={5}
          value={draft.samplePairs} onChange={(event) => onEdit("samplePairs", event.target.value)} />
        <span className="text-fm-muted">Enter two numbers per line, separated by a space. Times must increase.</span>
      </label>
    );
  }
  return (
    <div className="flex flex-col gap-2">
      <label className="flex flex-col gap-1">
        Table in the model
        <Input aria-label="Envelope artifact reference" value={draft.sampleRef}
          onChange={(event) => onEdit("sampleRef", event.target.value)} />
        <span className="text-fm-muted">Use a JSON or two-column CSV file available to the solver. Times are in seconds.</span>
      </label>
      <label className="flex flex-col gap-1">
        Interpolation
        <Select value={draft.sampleInterpolation} onValueChange={(next) => onEdit("sampleInterpolation", next)}>
          <SelectTrigger aria-label="Table interpolation"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem value="linear">Linear</SelectItem>
            <SelectItem value="previous">Hold previous value</SelectItem>
          </SelectContent>
        </Select>
      </label>
      <label className="flex flex-col gap-1">
        Outside the table
        <Select value={draft.sampleExtrapolation} onValueChange={(next) => onEdit("sampleExtrapolation", next)}>
          <SelectTrigger aria-label="Table extrapolation"><SelectValue /></SelectTrigger>
          <SelectContent>
            <SelectItem value="error">Stop with an error</SelectItem>
            <SelectItem value="hold">Hold nearest endpoint</SelectItem>
            <SelectItem value="zero">Use zero</SelectItem>
          </SelectContent>
        </Select>
      </label>
      <label className="flex flex-col gap-1">
        Bandwidth (Hz, optional)
        <Input aria-label="Envelope table bandwidth in Hz" value={draft.sampleBandwidthHz} inputMode="decimal"
          onChange={(event) => onEdit("sampleBandwidthHz", event.target.value)} />
      </label>
    </div>
  );
}
