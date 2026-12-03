/** Iterate complex components in response-axis / drive-axis order. */
export function susceptibilityTensorEntries(entries: readonly unknown[]): readonly unknown[] {
  const matrix = entries.length > 0 && entries.every((row) =>
    Array.isArray(row) && row.length > 0 && row.every((pair) => Array.isArray(pair) && pair.length === 2),
  );
  return matrix ? entries.flat() : entries;
}
