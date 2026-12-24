/** Preserve the first context and the latest diagnostics within a UTF-16 attachment budget. */
export function outputExcerpt(text: string, limit: number, marker = "\n…\n"): string {
  if (limit <= 0) return "";
  if (text.length <= limit) return text;
  if (limit <= marker.length) return marker.slice(0, limit);
  const room = limit - marker.length;
  let end = Math.floor(room / 2);
  let start = text.length - (room - end);
  if (end > 0 && /[\uD800-\uDBFF]/u.test(text[end - 1])) end--;
  if (/[\uDC00-\uDFFF]/u.test(text[start])) start++;
  return text.slice(0, end) + marker + text.slice(start);
}
