import { useI18n } from "../../lib/i18n";
import { useMemo, useState, type RefObject } from "react";
import { computeMultiHunkDiff } from "../../lib/textDiff";

const button = "rounded border border-edge px-2 py-1 text-xs hover:bg-raised disabled:opacity-40";

interface Props {
  previewRef: RefObject<HTMLDivElement | null>;
  before: string;
  after: string;
}

export function RemoteEditorDiff({ previewRef, before, after }: Props) {
  const { t } = useI18n();
  const [mode, setMode] = useState<"unified" | "split">("unified");
  const diff = useMemo(() => computeMultiHunkDiff(before, after, 3), [before, after]);
  const eolOnlyChange = diff.hunks.length === 0 && before !== after;

  return (
    <div
      ref={previewRef}
      tabIndex={0}
      role="region"
      className="min-h-0 flex-1 overflow-auto p-3 select-text"
      aria-label={t("editor.diff")}
    >
      <div className="re-diff-header">
        <div className="re-diff-stats">
          <span className="re-diff-badge-add">+{diff.added}</span>
          <span className="re-diff-badge-del">-{diff.removed}</span>
          <span className="text-weak">
            {diff.hunks.length > 0
              ? diff.hunks.length === 1
                ? t("editor.oneChange")
                : t("editor.hunks", { count: diff.hunks.length })
              : eolOnlyChange
                ? t("editor.eolOnly")
                : t("editor.noChanges")}
          </span>
        </div>
        <div className="inline-flex items-center gap-1" role="group" aria-label={t("editor.diffMode")}>
          <button
            type="button"
            className={`${button}${mode === "unified" ? " text-accent border-accent/50 bg-raised" : ""}`}
            aria-pressed={mode === "unified"}
            onClick={() => setMode("unified")}
          >
            {t("editor.unified")}
          </button>
          <button
            type="button"
            className={`${button}${mode === "split" ? " text-accent border-accent/50 bg-raised" : ""}`}
            aria-pressed={mode === "split"}
            onClick={() => setMode("split")}
          >
            {t("editor.split")}
          </button>
        </div>
      </div>

      {eolOnlyChange && (
        <p className="mb-3 rounded border border-edge bg-panel px-3 py-2 text-weak">{t("editor.eolHint")}</p>
      )}

      {diff.hunks.map((hunk, hunkIdx) => (
        <div key={`${hunk.header}-${hunkIdx}`} className="re-diff-hunk">
          <div className="re-diff-hunk-bar">
            <span>{hunk.header}</span>
            {hunk.omittedBefore > 0 && <span>{t("editor.omittedAbove", { count: hunk.omittedBefore })}</span>}
          </div>
          <div className="overflow-x-auto">
            {mode === "unified" ? (
              <table className="re-diff-table">
                <tbody>
                  {hunk.rows.map((row, idx) => (
                    <tr
                      key={idx}
                      className={
                        row.kind === "added"
                          ? "re-diff-row--added"
                          : row.kind === "removed"
                            ? "re-diff-row--removed"
                            : ""
                      }
                    >
                      <td className="re-diff-ln">{row.oldLine ?? ""}</td>
                      <td className="re-diff-ln">{row.newLine ?? ""}</td>
                      <td className="re-diff-sign">
                        {row.kind === "added" ? "+" : row.kind === "removed" ? "−" : " "}
                      </td>
                      <td className="re-diff-code">{row.text || " "}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            ) : (
              <table className="re-diff-table">
                <tbody>
                  {hunk.sideBySide.map((pair, idx) => (
                    <tr key={idx}>
                      <td
                        className={`re-diff-ln ${
                          pair.left.kind === "removed"
                            ? "re-diff-row--removed"
                            : pair.left.kind === "empty"
                              ? "re-diff-row--empty"
                              : ""
                        }`}
                      >
                        {pair.left.lineNumber ?? ""}
                      </td>
                      <td
                        className={`re-diff-code w-1/2 ${
                          pair.left.kind === "removed"
                            ? "re-diff-row--removed"
                            : pair.left.kind === "empty"
                              ? "re-diff-row--empty"
                              : ""
                        }`}
                      >
                        {pair.left.kind === "removed" ? `− ${pair.left.text}` : pair.left.text || " "}
                      </td>
                      <td
                        className={`re-diff-ln re-diff-sbs-sep ${
                          pair.right.kind === "added"
                            ? "re-diff-row--added"
                            : pair.right.kind === "empty"
                              ? "re-diff-row--empty"
                              : ""
                        }`}
                      >
                        {pair.right.lineNumber ?? ""}
                      </td>
                      <td
                        className={`re-diff-code w-1/2 ${
                          pair.right.kind === "added"
                            ? "re-diff-row--added"
                            : pair.right.kind === "empty"
                              ? "re-diff-row--empty"
                              : ""
                        }`}
                      >
                        {pair.right.kind === "added" ? `+ ${pair.right.text}` : pair.right.text || " "}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        </div>
      ))}

      {diff.omittedAfter > 0 && (
        <p className="mb-2 text-center font-mono text-[11px] text-weak">
          {t("editor.omittedBelow", { count: diff.omittedAfter })}
        </p>
      )}
    </div>
  );
}
