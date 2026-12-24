export interface AnsiSegment {
  text: string;
  className: string;
}

const FG_COLORS: Record<number, string> = {
  30: "text-neutral-500",
  31: "text-danger",
  32: "text-ok",
  33: "text-warn",
  34: "text-sky-400",
  35: "text-violet-300",
  36: "text-cyan-300",
  37: "text-neutral-200",
  90: "text-neutral-500",
  91: "text-rose-400",
  92: "text-emerald-300",
  93: "text-amber-300",
  94: "text-sky-300",
  95: "text-fuchsia-300",
  96: "text-cyan-200",
  97: "text-neutral-50",
};

const BG_COLORS: Record<number, string> = {
  40: "bg-neutral-900",
  41: "bg-danger/20",
  42: "bg-ok/20",
  43: "bg-warn/20",
  44: "bg-sky-500/20",
  45: "bg-violet-500/20",
  46: "bg-cyan-500/20",
  47: "bg-neutral-200/15",
};

// Matches ANSI CSI sequences (SGR 'm' and non-SGR sequences)
// eslint-disable-next-line no-control-regex
const ANSI_CSI_RE = /\x1b\[([0-9;]*)([A-Za-z])/g;

export function stripAnsi(text: string): string {
  return text.replace(ANSI_CSI_RE, "");
}

export function parseAnsiSegments(line: string): AnsiSegment[] {
  if (!line.includes("\x1b")) {
    return [{ text: line, className: "" }];
  }
  const segments: AnsiSegment[] = [];
  let fg = "";
  let bg = "";
  let bold = false;
  let dim = false;
  let italic = false;
  let underline = false;

  const currentClass = () =>
    [
      fg,
      bg,
      bold ? "font-semibold" : "",
      dim ? "opacity-65" : "",
      italic ? "italic" : "",
      underline ? "underline" : "",
    ]
      .filter(Boolean)
      .join(" ");

  let lastIndex = 0;
  ANSI_CSI_RE.lastIndex = 0;
  for (let match = ANSI_CSI_RE.exec(line); match !== null; match = ANSI_CSI_RE.exec(line)) {
    if (match.index > lastIndex) {
      segments.push({ text: line.slice(lastIndex, match.index), className: currentClass() });
    }
    lastIndex = match.index + match[0].length;
    if (match[2] !== "m") continue;
    const raw = match[1];
    const codes = raw === "" ? [0] : raw.split(";").map((n) => Number(n));
    for (const code of codes) {
      if (code === 0 || Number.isNaN(code)) {
        fg = "";
        bg = "";
        bold = false;
        dim = false;
        italic = false;
        underline = false;
      } else if (code === 1) {
        bold = true;
      } else if (code === 2) {
        dim = true;
      } else if (code === 3) {
        italic = true;
      } else if (code === 4) {
        underline = true;
      } else if (code === 22) {
        bold = false;
        dim = false;
      } else if (code === 23) {
        italic = false;
      } else if (code === 24) {
        underline = false;
      } else if (code === 39) {
        fg = "";
      } else if (code === 49) {
        bg = "";
      } else if (FG_COLORS[code]) {
        fg = FG_COLORS[code];
      } else if (BG_COLORS[code]) {
        bg = BG_COLORS[code];
      }
    }
  }

  if (lastIndex < line.length) {
    segments.push({ text: line.slice(lastIndex), className: currentClass() });
  }
  return segments.length ? segments : [{ text: "", className: "" }];
}
