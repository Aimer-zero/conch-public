import { useCallback, useEffect, useState } from "react";
import App from "../App";
import { useI18n } from "../lib/i18n";
import { watchResponsiveness } from "../lib/diagnostics";

// App acknowledges startup after the host list and restored workspace are mounted.
export function Startup() {
  const { t } = useI18n();
  const [pending, setPending] = useState(
    !!(window as Window & { __CONCH_UPGRADE_PENDING__?: boolean }).__CONCH_UPGRADE_PENDING__,
  );
  const ready = useCallback(() => setPending(false), []);
  useEffect(() => {
    return watchResponsiveness();
  }, []);
  return (
    <>
      <div className="h-full" inert={pending}>
        <App onStartupReady={ready} />
      </div>
      {pending && (
        <div className="fixed inset-0 z-[1000] flex items-center justify-center bg-bg text-sm" role="status">
          {t("app.verifyingUpgrade")}
        </div>
      )}
    </>
  );
}
