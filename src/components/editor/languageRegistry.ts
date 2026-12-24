/**
 * Unified CodeMirror 6 language resolver covering Conch's K8s YAML, SQL/Redis,
 * and SFTP/Docker remote file editing (JSON, JS/TS, Python, Shell, TOML, INI,
 * Dockerfile, Nginx, Markdown, HTML, CSS, XML, Go, Rust).
 *
 * All heavy grammars (especially the ~594 KB SQL grammar) are dynamically
 * imported on demand so opening K8s YAML or Docker views never parses unused
 * language bundles.
 */
import type { Extension } from "@codemirror/state";
import type { SqlDialectKind } from "./sqlIntel";

export type CodeEditorLanguage =
  | "yaml"
  | "json"
  | "sql"
  | "redis"
  | "javascript"
  | "typescript"
  | "python"
  | "shell"
  | "markdown"
  | "html"
  | "css"
  | "xml"
  | "toml"
  | "ini"
  | "dockerfile"
  | "nginx"
  | "go"
  | "rust"
  | "plain";

export async function resolveEditorLanguage(
  lang: CodeEditorLanguage | string,
  opts?: { sqlDialect?: SqlDialectKind; sqlSchema?: Record<string, string[]>; defaultTable?: string },
): Promise<Extension[]> {
  const norm = lang.toLowerCase();
  switch (norm) {
    case "yaml":
    case "yml": {
      const { yaml } = await import("@codemirror/lang-yaml");
      return [yaml()];
    }
    case "json":
    case "jsonc": {
      const { json } = await import("@codemirror/lang-json");
      return [json()];
    }
    case "sql": {
      const { createSqlExtension } = await import("./sqlIntel");
      return [createSqlExtension(opts?.sqlDialect ?? "postgres", opts?.sqlSchema, opts?.defaultTable)];
    }
    case "js":
    case "jsx":
    case "javascript": {
      const { javascript } = await import("@codemirror/lang-javascript");
      return [javascript({ jsx: true })];
    }
    case "ts":
    case "tsx":
    case "typescript": {
      const { javascript } = await import("@codemirror/lang-javascript");
      return [javascript({ jsx: true, typescript: true })];
    }
    case "py":
    case "python": {
      const { python } = await import("@codemirror/lang-python");
      return [python()];
    }
    case "sh":
    case "bash":
    case "zsh":
    case "shell": {
      const [{ StreamLanguage }, { shell }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/shell"),
      ]);
      return [StreamLanguage.define(shell)];
    }
    case "md":
    case "markdown": {
      const { markdown } = await import("@codemirror/lang-markdown");
      return [markdown()];
    }
    case "html":
    case "htm": {
      const { html } = await import("@codemirror/lang-html");
      return [html()];
    }
    case "css":
    case "scss": {
      const { css } = await import("@codemirror/lang-css");
      return [css()];
    }
    case "xml":
    case "svg": {
      const { xml } = await import("@codemirror/lang-xml");
      return [xml()];
    }
    case "toml": {
      const [{ StreamLanguage }, { toml }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/toml"),
      ]);
      return [StreamLanguage.define(toml)];
    }
    case "ini":
    case "env":
    case "conf":
    case "properties":
    case "systemd": {
      const [{ StreamLanguage }, { properties }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/properties"),
      ]);
      return [StreamLanguage.define(properties)];
    }
    case "dockerfile": {
      const [{ StreamLanguage }, { dockerFile }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/dockerfile"),
      ]);
      return [StreamLanguage.define(dockerFile)];
    }
    case "nginx": {
      const [{ StreamLanguage }, { nginx }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/nginx"),
      ]);
      return [StreamLanguage.define(nginx)];
    }
    case "go": {
      const [{ StreamLanguage }, { go }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/go"),
      ]);
      return [StreamLanguage.define(go)];
    }
    case "rs":
    case "rust": {
      const [{ StreamLanguage }, { rust }] = await Promise.all([
        import("@codemirror/language"),
        import("@codemirror/legacy-modes/mode/rust"),
      ]);
      return [StreamLanguage.define(rust)];
    }
    default:
      return [];
  }
}

export function detectCodeLanguageFromPath(path: string): CodeEditorLanguage {
  const base = path.split("/").pop()?.toLowerCase() ?? "";
  if (base === "dockerfile" || base.startsWith("dockerfile.")) return "dockerfile";
  if (base === "nginx.conf" || base.endsWith(".nginx")) return "nginx";
  if (base.startsWith(".env") || base.endsWith(".env")) return "ini";
  const ext = base.includes(".") ? (base.split(".").pop() ?? "") : "";
  switch (ext) {
    case "yml":
    case "yaml":
      return "yaml";
    case "json":
    case "jsonc":
      return "json";
    case "sql":
      return "sql";
    case "js":
    case "mjs":
    case "cjs":
    case "jsx":
      return "javascript";
    case "ts":
    case "mts":
    case "tsx":
      return "typescript";
    case "py":
      return "python";
    case "sh":
    case "bash":
    case "zsh":
      return "shell";
    case "md":
    case "markdown":
      return "markdown";
    case "html":
    case "htm":
      return "html";
    case "css":
    case "scss":
      return "css";
    case "xml":
    case "svg":
      return "xml";
    case "toml":
      return "toml";
    case "ini":
    case "conf":
    case "cfg":
    case "properties":
    case "service":
      return "ini";
    case "go":
      return "go";
    case "rs":
      return "rust";
    default:
      return "plain";
  }
}
