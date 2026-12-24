import type { SerialConfig, SerialPortInfo } from "../../lib/shellParityIpc";
import { useI18n } from "../../lib/i18n";
import { Select } from "../Select";
import { HOST_FIELD_CLS, HOST_LABEL_TITLE_CLS } from "./hostFormDraft";

interface Props {
  serialConfig: SerialConfig;
  serialPorts: SerialPortInfo[];
  onPatchSerial: (patch: Partial<SerialConfig>) => void;
  onScanPorts: () => void;
}

export function HostSerialFields({ serialConfig, serialPorts, onPatchSerial, onScanPorts }: Props) {
  const { t } = useI18n();
  return (
    <div className="space-y-3 rounded-lg border border-edge bg-bg/60 p-3 text-xs">
      <div className="flex items-end gap-2">
        <label className="min-w-0 flex-1">
          <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.serialPort")}</span>
          <input
            className={`${HOST_FIELD_CLS} font-mono`}
            value={serialConfig.portName}
            placeholder="/dev/cu.usbserial-0001"
            onChange={(e) => onPatchSerial({ portName: e.target.value })}
            required
          />
        </label>
        <button
          type="button"
          onClick={onScanPorts}
          className="h-8 shrink-0 rounded-md border border-edge bg-raised px-2.5 text-xs text-neutral-200 hover:bg-white/[0.1]"
        >
          {t("shellParity.serialScan")}
        </button>
      </div>
      {serialPorts.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {serialPorts.map((sp) => (
            <button
              key={sp.path}
              type="button"
              onClick={() => onPatchSerial({ portName: sp.path })}
              className={`rounded border px-2 py-0.5 font-mono text-[10.5px] ${
                serialConfig.portName === sp.path
                  ? "border-white/30 bg-raised text-neutral-100"
                  : "border-edge bg-panel text-weak hover:text-neutral-200"
              }`}
            >
              {sp.path}
            </button>
          ))}
        </div>
      )}
      <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
        <label className="block">
          <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.serialBaud")}</span>
          <Select
            aria-label={t("shellParity.serialBaud")}
            className="mt-1 w-full"
            value={String(serialConfig.baudRate)}
            onValueChange={(v) => onPatchSerial({ baudRate: Number(v) })}
            options={[9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600].map((b) => ({
              value: String(b),
              label: String(b),
            }))}
          />
        </label>
        <label className="block">
          <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.serialDataBits")}</span>
          <Select
            aria-label={t("shellParity.serialDataBits")}
            className="mt-1 w-full"
            value={String(serialConfig.dataBits)}
            onValueChange={(v) => onPatchSerial({ dataBits: Number(v) })}
            options={[5, 6, 7, 8].map((b) => ({ value: String(b), label: String(b) }))}
          />
        </label>
        <label className="block">
          <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.serialStopBits")}</span>
          <Select
            aria-label={t("shellParity.serialStopBits")}
            className="mt-1 w-full"
            value={String(serialConfig.stopBits)}
            onValueChange={(v) => onPatchSerial({ stopBits: Number(v) })}
            options={[
              { value: "1", label: "1" },
              { value: "2", label: "2" },
            ]}
          />
        </label>
        <label className="block">
          <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.serialParity")}</span>
          <Select
            aria-label={t("shellParity.serialParity")}
            className="mt-1 w-full"
            value={serialConfig.parity}
            onValueChange={(v) => onPatchSerial({ parity: v as "none" | "odd" | "even" })}
            options={[
              { value: "none", label: "None" },
              { value: "odd", label: "Odd" },
              { value: "even", label: "Even" },
            ]}
          />
        </label>
      </div>
      <label className="block">
        <span className={HOST_LABEL_TITLE_CLS}>{t("shellParity.serialFlowControl")}</span>
        <Select
          aria-label={t("shellParity.serialFlowControl")}
          className="mt-1 w-full"
          value={serialConfig.flowControl}
          onValueChange={(v) => onPatchSerial({ flowControl: v as "none" | "software" | "hardware" })}
          options={[
            { value: "none", label: "None" },
            { value: "software", label: "XON/XOFF (Software)" },
            { value: "hardware", label: "RTS/CTS (Hardware)" },
          ]}
        />
      </label>
    </div>
  );
}
