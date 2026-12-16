import { cn } from "@/shared/utils/className";

const KNOWN_EXTENSIONS = [
  ".zarr.zip",
  ".hdf5",
  ".zarr",
  ".fms",
  ".mx3",
  ".stl",
  ".py",
  ".h5",
] as const;

export function splitFilenameExtension(value: string): {
  readonly stem: string;
  readonly ext: string | null;
} {
  const lower = value.toLowerCase();
  for (const candidate of KNOWN_EXTENSIONS) {
    if (lower.endsWith(candidate) && value.length > candidate.length) {
      const cut = value.length - candidate.length;
      const stem = value.slice(0, cut);
      if (stem.trim().length > 0 && !stem.endsWith("/") && !stem.endsWith("\\")) {
        return { stem, ext: value.slice(cut) };
      }
    }
  }
  return { stem: value, ext: null };
}

export function FilenameLabel({
  value,
  className,
}: {
  readonly value: string;
  readonly className?: string;
}) {
  const { stem, ext } = splitFilenameExtension(value);
  if (!ext) {
    return <span className={className}>{value}</span>;
  }
  return (
    <span className={cn("fm-start-filename", className)}>
      <span className="fm-start-filename__stem">{stem}</span>
      <span className="fm-start-filename__ext">{ext}</span>
    </span>
  );
}
