import { ArrowLeft } from "lucide-react";
import type { ReactNode, Ref } from "react";

/**
 * Shared header for every full-page workspace (apps, scheduler, batch, files, remote assist, settings).
 * Layout: [back] | [icon] title · subtitle [status]   [tabs]   [actions]
 * The back button is always on the left and icon-only; its accessible name stays explicit
 * (e.g. "返回工作区") so keyboard and screen-reader users keep the same affordance.
 */
export function PageHeader({
  title,
  titleId,
  titleRef,
  icon,
  subtitle,
  status,
  tabs,
  actions,
  onBack,
  backLabel,
  backDisabled,
  className = "",
}: {
  title: ReactNode;
  titleId?: string;
  titleRef?: Ref<HTMLHeadingElement>;
  icon?: ReactNode;
  subtitle?: ReactNode;
  status?: ReactNode;
  tabs?: ReactNode;
  actions?: ReactNode;
  onBack?: () => void;
  backLabel?: string;
  backDisabled?: boolean;
  className?: string;
}) {
  return (
    <header className={`ui-page-header ${tabs ? "ui-page-header--with-tabs" : ""} ${className}`}>
      <div className="flex min-w-0 items-center gap-2.5">
        {onBack && (
          <>
            <button
              type="button"
              className="ui-icon-btn shrink-0"
              aria-label={backLabel}
              title={backLabel ? `${backLabel} · Esc` : undefined}
              disabled={backDisabled}
              onClick={onBack}
            >
              <ArrowLeft size={15} aria-hidden="true" />
            </button>
            <span aria-hidden="true" className="ui-page-header-divider" />
          </>
        )}
        <div className="flex min-w-0 shrink items-center gap-2">
          {icon && (
            <span aria-hidden="true" className="flex shrink-0 items-center text-weak">
              {icon}
            </span>
          )}
          <h1
            id={titleId}
            ref={titleRef}
            tabIndex={titleRef ? -1 : undefined}
            className="ui-page-header-title"
          >
            {title}
          </h1>
          {subtitle && <span className="ui-page-header-subtitle hidden lg:block">{subtitle}</span>}
          {status && <span className="flex min-w-0 shrink items-center">{status}</span>}
        </div>
      </div>
      {tabs && <div className="flex min-w-0 items-center justify-self-center overflow-x-auto">{tabs}</div>}
      <div className={`${tabs ? "justify-self-end" : "ml-auto"} flex min-w-0 shrink-0 items-center gap-1.5`}>
        {actions}
      </div>
    </header>
  );
}
