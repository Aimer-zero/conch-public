import { useI18n } from "../../lib/i18n";
import { Select } from "../Select";

export function ExportMenu({ onExport }: { onExport: (format: "csv" | "json" | "sql") => void }) {
  const { t } = useI18n();
  return (
    <Select
      aria-label={t("common.export")}
      value=""
      valueLabel={t("common.export")}
      options={[
        { value: "csv", label: t("db.exportCsv") },
        { value: "json", label: t("db.exportJson") },
        { value: "sql", label: t("db.exportSql") },
      ]}
      onValueChange={(format) => {
        if (format === "csv" || format === "json" || format === "sql") onExport(format);
      }}
    />
  );
}
