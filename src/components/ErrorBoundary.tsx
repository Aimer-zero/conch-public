import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle, RefreshCw, X } from "lucide-react";
import { translate } from "../lib/i18n";

interface Props {
  children: ReactNode;
  resetKey?: string | number;
  fullScreen?: boolean;
  className?: string;
  onClose?: () => void;
}

interface State {
  error: Error | null;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("[conch] React ErrorBoundary caught:", error, info.componentStack);
  }

  componentDidUpdate(prevProps: Props) {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }

  private handleReset = () => {
    this.setState({ error: null });
  };

  render() {
    if (!this.state.error) return this.props.children;
    const title = translate("common.renderError");
    const refreshLabel = translate("common.refresh");
    const closeLabel = translate("common.close");
    const message = this.state.error.message || String(this.state.error);

    const containerClass = this.props.fullScreen
      ? "flex h-screen w-screen items-center justify-center bg-bg p-6 text-neutral-200"
      : (this.props.className ??
        "flex min-h-0 flex-1 flex-col items-center justify-center border-l border-edge bg-sidebar p-4 text-neutral-200");

    return (
      <div className={containerClass} role="alert">
        <div className="w-full max-w-sm rounded-lg border border-danger/35 bg-panel p-3.5 shadow-lg">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 text-xs font-semibold text-danger">
              <AlertTriangle size={14} className="shrink-0" aria-hidden="true" />
              <span>{title}</span>
            </div>
            {this.props.onClose && (
              <button
                type="button"
                aria-label={closeLabel}
                onClick={this.props.onClose}
                className="rounded p-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
              >
                <X size={13} />
              </button>
            )}
          </div>
          <p className="mt-2 break-words rounded border border-edge bg-bg px-2 py-1.5 font-mono text-[10.5px] leading-4 text-neutral-300">
            {message}
          </p>
          <div className="mt-3 flex justify-end gap-1.5">
            {this.props.onClose && (
              <button
                type="button"
                onClick={this.props.onClose}
                className="rounded-md border border-edge bg-bg px-2.5 py-1 text-[11px] text-neutral-300 transition-colors hover:bg-raised"
              >
                {closeLabel}
              </button>
            )}
            <button
              type="button"
              onClick={this.handleReset}
              className="inline-flex items-center gap-1 rounded-md border border-edge bg-raised px-2.5 py-1 text-[11px] font-medium text-neutral-100 transition-colors hover:border-white/20"
            >
              <RefreshCw size={11} aria-hidden="true" />
              <span>{refreshLabel}</span>
            </button>
          </div>
        </div>
      </div>
    );
  }
}
