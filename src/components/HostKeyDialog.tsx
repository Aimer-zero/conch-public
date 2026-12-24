import { useDialog } from "../lib/useDialog";
import { KeyRound, ShieldAlert } from "lucide-react";

interface Props {
  fingerprint: string;
  changed: boolean;
  hostLabel: string;
  onAccept: () => void;
  onReject: () => void;
}

export function HostKeyDialog({ fingerprint, changed, hostLabel, onAccept, onReject }: Props) {
  const dialogRef = useDialog(onReject);

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        className={`max-h-[90vh] max-w-[95vw] overflow-auto w-[460px] rounded-xl border p-5 text-sm shadow-2xl ${changed ? "border-danger/60" : "border-edge"} bg-panel`}
      >
        <h2 className={`mb-3 text-base font-semibold ${changed ? "text-danger" : ""}`}>
          {changed ? (
            <>
              <ShieldAlert size={16} className="mr-1.5 inline-block align-[-3px]" />
              服务器指纹已变更
            </>
          ) : (
            <>
              <KeyRound size={16} className="mr-1.5 inline-block align-[-3px]" />
              首次连接
            </>
          )}
        </h2>
        <p className="mb-3 font-mono text-[13px] text-neutral-300">{hostLabel}</p>
        <p className="mb-1.5 text-xs text-weak">服务器公钥指纹（SHA256）</p>
        <code className="mb-4 block rounded-md bg-bg px-3 py-2.5 font-mono text-xs break-all text-neutral-200">
          {fingerprint}
        </code>
        {changed ? (
          <p className="mb-4 rounded-md border border-danger/30 bg-danger/10 px-3 py-2 text-danger">
            该主机指纹与上次记录不一致，可能存在中间人攻击。确认无误才可继续。
          </p>
        ) : (
          <p className="mb-4 text-xs text-weak">
            请在核对指纹无误后信任该主机；指纹将保存到本地 known_hosts。
          </p>
        )}
        <div className="flex justify-end gap-2">
          <button onClick={onReject} className="rounded-md border border-edge px-3 py-1.5 hover:bg-raised">
            拒绝
          </button>
          <button
            onClick={onAccept}
            className={`rounded-md px-3.5 py-1.5 font-medium transition-colors ${changed ? "bg-danger text-white hover:brightness-110" : "bg-neutral-100 text-bg hover:bg-white"}`}
          >
            信任并连接
          </button>
        </div>
      </div>
    </div>
  );
}
