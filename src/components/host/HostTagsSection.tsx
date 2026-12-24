import { Tag } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { HOST_COLOR_META, HOST_COLOR_ORDER, type HostColorTag } from "../../lib/hostTags";
import type { HostEnv } from "../../lib/pasteGuard";
import { ENV_PILLS, HOST_LABEL_TITLE_CLS } from "./hostFormDraft";

interface Props {
  hostEnv: HostEnv;
  hostColor: HostColorTag;
  onChangeEnv: (env: HostEnv) => void;
  onChangeColor: (color: HostColorTag) => void;
}

export function HostTagsSection({ hostEnv, hostColor, onChangeEnv, onChangeColor }: Props) {
  const { t, en } = useI18n();
  return (
    <section className="border-t border-edge px-5 py-3.5">
      <div className="mb-2.5 flex items-center gap-1.5 text-[10.5px] font-semibold uppercase tracking-[0.07em] text-weak">
        <Tag size={12} className="text-neutral-400" aria-hidden="true" />
        <span>{t("hosts.environmentColorTag")}</span>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div>
          <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.environment")}</span>
          <div
            role="group"
            aria-label={t("hosts.environmentTag")}
            className="mt-1.5 flex items-center gap-0.5 rounded-md border border-edge bg-bg p-0.5"
          >
            {ENV_PILLS.map((pill) => {
              const active = hostEnv === pill.value;
              return (
                <button
                  key={pill.value || "none"}
                  type="button"
                  aria-pressed={active}
                  onClick={() => onChangeEnv(pill.value)}
                  className={`inline-flex flex-1 items-center justify-center gap-1 rounded-[4px] border px-1.5 py-1 font-mono text-[10px] font-medium transition-colors ${
                    active
                      ? pill.activeClass
                      : "border-transparent text-weak hover:bg-white/[0.04] hover:text-neutral-200"
                  }`}
                >
                  {pill.dotClass && (
                    <span
                      aria-hidden="true"
                      className={`h-1.5 w-1.5 shrink-0 rounded-full ${pill.dotClass}`}
                    />
                  )}
                  <span>{en ? pill.en : pill.zh}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div>
          <span className={HOST_LABEL_TITLE_CLS}>{t("hosts.colorMarker")}</span>
          <div
            role="group"
            aria-label={t("hosts.hostColorTag")}
            className="mt-1.5 flex min-h-[30px] flex-wrap items-center justify-between gap-1 rounded-md border border-edge bg-bg px-2.5 py-1"
          >
            {HOST_COLOR_ORDER.map((c) => {
              const meta = c ? HOST_COLOR_META[c] : null;
              const active = hostColor === c;
              return (
                <button
                  key={c || "none"}
                  type="button"
                  aria-label={meta ? (en ? `Color: ${meta.id}` : `色标：${meta.label}`) : t("hosts.noColor")}
                  aria-pressed={active}
                  title={meta ? (en ? meta.id : meta.label) : t("hosts.noColor")}
                  onClick={() => onChangeColor(c)}
                  className={`flex h-5 w-5 items-center justify-center rounded-full border transition-all ${
                    active
                      ? "scale-110 border-white/90 ring-2 ring-white/25"
                      : "border-white/15 opacity-75 hover:scale-105 hover:opacity-100"
                  }`}
                >
                  {meta ? (
                    <span className={`h-3 w-3 rounded-full ${meta.swatchClass}`} />
                  ) : (
                    <span className="h-2.5 w-2.5 rounded-full border border-weak/70" />
                  )}
                </button>
              );
            })}
          </div>
        </div>
      </div>
    </section>
  );
}
