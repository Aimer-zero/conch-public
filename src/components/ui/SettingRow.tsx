import type { ReactNode } from "react";

/** A titled group of settings rows rendered inside one card. */
export function SettingsGroup({
  title,
  description,
  id,
  children,
  className = "",
}: {
  title?: ReactNode;
  description?: ReactNode;
  id?: string;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section id={id} className={`ui-settings-group ${className}`}>
      {title && <h3 className="ui-settings-group-title">{title}</h3>}
      {description && <p className="ui-settings-group-desc">{description}</p>}
      <div className="ui-settings-card">{children}</div>
    </section>
  );
}

/**
 * One setting: label + one-line description on the left, the control on the right.
 * Use `stacked` for wide controls (text areas, lists) that need the full row width.
 */
export function SettingRow({
  label,
  description,
  title,
  htmlFor,
  stacked = false,
  children,
  className = "",
}: {
  label: ReactNode;
  description?: ReactNode;
  title?: string;
  htmlFor?: string;
  stacked?: boolean;
  children?: ReactNode;
  className?: string;
}) {
  return (
    <div className={`ui-setting-row ${className}`} data-stacked={stacked ? "true" : undefined} title={title}>
      <div className="min-w-0 flex-1">
        {htmlFor ? (
          <label htmlFor={htmlFor} className="ui-setting-row-label">
            {label}
          </label>
        ) : (
          <span className="ui-setting-row-label">{label}</span>
        )}
        {description && <p className="ui-setting-row-desc">{description}</p>}
      </div>
      {children !== undefined && <div className="ui-setting-row-control">{children}</div>}
    </div>
  );
}
