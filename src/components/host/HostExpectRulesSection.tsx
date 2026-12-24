import type { Dispatch, SetStateAction } from "react";
import { useI18n } from "../../lib/i18n";
import type { ExpectRule } from "../../lib/ultimateParityIpc";

interface Props {
  rules: ExpectRule[];
  setRules: Dispatch<SetStateAction<ExpectRule[]>>;
}

export function HostExpectRulesSection({ rules, setRules }: Props) {
  const { t } = useI18n();

  const appendRule = (partial: Partial<ExpectRule>) => {
    setRules((prev) => [
      ...prev,
      {
        id: `exp-${Date.now()}-${prev.length}`,
        pattern: "",
        isRegex: false,
        send: "",
        appendNewline: true,
        maskSecret: false,
        delayMs: 200,
        maxTriggers: 1,
        enabled: true,
        ...partial,
      },
    ]);
  };

  return (
    <div className="space-y-2 p-3">
      <div className="flex flex-wrap items-center justify-between gap-2" title={t("expect.sectionHint")}>
        <span className="font-medium text-neutral-100">{t("expect.sectionTitle")}</span>
        <div className="flex flex-wrap items-center gap-1">
          <button
            type="button"
            onClick={() => appendRule({ pattern: "Opt>", send: "1", delayMs: 250 })}
            className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-weak hover:text-neutral-100"
          >
            {t("expect.presetJumpServer")}
          </button>
          <button
            type="button"
            onClick={() => appendRule({ pattern: "$ ", send: "sudo -i", delayMs: 200 })}
            className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-weak hover:text-neutral-100"
          >
            {t("expect.presetSudo")}
          </button>
          <button
            type="button"
            onClick={() => appendRule({ pattern: ">", send: "enable", delayMs: 200 })}
            className="rounded border border-edge bg-panel px-1.5 py-0.5 text-[10px] text-weak hover:text-neutral-100"
          >
            {t("expect.presetCisco")}
          </button>
          <button
            type="button"
            onClick={() => appendRule({})}
            className="rounded border border-edge bg-raised px-2 py-0.5 text-[10px] text-neutral-100 hover:bg-neutral-700/60"
          >
            + {t("expect.addRule")}
          </button>
        </div>
      </div>
      {rules.length === 0 ? (
        <p className="text-[11px] text-neutral-500">{t("expect.empty")}</p>
      ) : (
        <div className="space-y-2">
          {rules.map((rule, idx) => (
            <div key={rule.id} className="space-y-1.5 rounded-md border border-edge bg-panel/70 p-2">
              <div className="grid grid-cols-2 gap-2">
                <input
                  className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                  placeholder={t("expect.pattern")}
                  value={rule.pattern}
                  onChange={(e) =>
                    setRules((prev) =>
                      prev.map((r, i) => (i === idx ? { ...r, pattern: e.target.value } : r)),
                    )
                  }
                />
                <input
                  type={rule.maskSecret ? "password" : "text"}
                  className="rounded border border-edge bg-bg px-2 py-1 font-mono text-[11px] text-neutral-100"
                  placeholder={t("expect.send")}
                  value={rule.send}
                  onChange={(e) =>
                    setRules((prev) => prev.map((r, i) => (i === idx ? { ...r, send: e.target.value } : r)))
                  }
                />
              </div>
              <div className="flex flex-wrap items-center gap-3 text-[10.5px] text-weak">
                <label className="flex cursor-pointer items-center gap-1">
                  <input
                    type="checkbox"
                    checked={rule.isRegex}
                    onChange={(e) =>
                      setRules((prev) =>
                        prev.map((r, i) => (i === idx ? { ...r, isRegex: e.target.checked } : r)),
                      )
                    }
                  />
                  {t("expect.isRegex")}
                </label>
                <label className="flex cursor-pointer items-center gap-1">
                  <input
                    type="checkbox"
                    checked={rule.appendNewline}
                    onChange={(e) =>
                      setRules((prev) =>
                        prev.map((r, i) => (i === idx ? { ...r, appendNewline: e.target.checked } : r)),
                      )
                    }
                  />
                  {t("expect.appendNewline")}
                </label>
                <label className="flex cursor-pointer items-center gap-1">
                  <input
                    type="checkbox"
                    checked={rule.maskSecret}
                    onChange={(e) =>
                      setRules((prev) =>
                        prev.map((r, i) => (i === idx ? { ...r, maskSecret: e.target.checked } : r)),
                      )
                    }
                  />
                  {t("expect.maskSecret")}
                </label>
                <button
                  type="button"
                  onClick={() => setRules((prev) => prev.filter((_, i) => i !== idx))}
                  className="ml-auto text-danger hover:underline"
                >
                  {t("common.delete")}
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
