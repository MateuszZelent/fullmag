function normalize(text: string) {
  return text
    .toLowerCase()
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replaceAll("ł", "l");
}

export function matches(text: string, search: string) {
  const trimmed = search.trim();
  if (!trimmed) return true;
  const name = normalize(text);
  return normalize(trimmed)
    .split(/\s+/)
    .every((word) => name.includes(word));
}
