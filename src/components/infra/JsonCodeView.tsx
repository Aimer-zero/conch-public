import { useMemo } from "react";
import { tokenizeJson, type JsonToken } from "../../lib/httpFormat";

const TOKEN_CLASS: Record<JsonToken["kind"], string> = {
  key: "text-neutral-100 font-medium",
  string: "text-ok/90",
  number: "text-warn",
  boolean: "text-sky-300",
  null: "text-neutral-500 italic",
  punct: "text-neutral-500",
  plain: "text-neutral-300",
};

interface Props {
  text: string;
  wrap?: boolean;
}

/**
 * Pure Ink-Black syntax-highlighted JSON renderer without external deps or dangerouslySetInnerHTML.
 * Falls back to plain monospace text for very large payloads (>200 KB) to keep rendering instantaneous.
 */
export function JsonCodeView({ text, wrap = true }: Props) {
  const tokens = useMemo(() => {
    if (!text || text.length > 200_000) return null;
    return tokenizeJson(text);
  }, [text]);

  const cls = `${
    wrap ? "whitespace-pre-wrap break-all" : "whitespace-pre"
  } font-mono text-[11.5px] leading-relaxed text-neutral-200 select-text`;

  if (!tokens) {
    return <pre className={cls}>{text}</pre>;
  }

  return (
    <pre className={cls}>
      {tokens.map((tok, i) => (
        <span key={i} className={TOKEN_CLASS[tok.kind]}>
          {tok.text}
        </span>
      ))}
    </pre>
  );
}
