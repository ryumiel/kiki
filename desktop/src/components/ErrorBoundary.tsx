import type { ErrorInfo, ReactNode } from "react";
import { Component } from "react";
import { invokeCommand } from "../core/invoke";
import "./ErrorBoundary.css";

interface ErrorBoundaryProps {
  children: ReactNode;
  /** When set, renders an inline fallback instead of a full-screen crash page. */
  viewName?: string;
}

interface ErrorBoundaryState {
  error: Error | null;
}

function logErrorToBackend(
  error: Error,
  errorInfo: ErrorInfo,
  viewName?: string,
): void {
  invokeCommand("log_frontend_error", {
    message: error.message,
    source: viewName ?? "root",
    componentStack: errorInfo.componentStack ?? null,
  }).catch((e: unknown) => {
    // Best-effort — if the backend is unreachable we already logged to console.
    console.warn("Failed to log error to backend:", e);
  });
}

/**
 * React error boundary.
 *
 * - Without `viewName`: renders a full-screen crash page with a Reload button.
 * - With `viewName`: renders an inline panel so only the affected view crashes.
 */
export class ErrorBoundary extends Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  constructor(props: ErrorBoundaryProps) {
    super(props);
    this.state = { error: null };
  }

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, errorInfo: ErrorInfo): void {
    console.error(
      `[ErrorBoundary${this.props.viewName ? `:${this.props.viewName}` : ""}]`,
      error,
      errorInfo,
    );
    logErrorToBackend(error, errorInfo, this.props.viewName);
  }

  private handleReset = () => {
    this.setState({ error: null });
  };

  render(): ReactNode {
    if (!this.state.error) {
      return this.props.children;
    }

    if (this.props.viewName) {
      return (
        <div className="error-boundary-view" role="alert">
          <h3>Something went wrong in {this.props.viewName}</h3>
          <p className="error-boundary-message">{this.state.error.message}</p>
          <button
            type="button"
            className="control-btn start"
            onClick={this.handleReset}
          >
            Retry
          </button>
        </div>
      );
    }

    return (
      <div className="error-boundary-root" role="alert">
        <h1>Kiki encountered an unexpected error</h1>
        <p className="error-boundary-message">{this.state.error.message}</p>
        <button
          type="button"
          className="control-btn start"
          onClick={() => window.location.reload()}
        >
          Reload
        </button>
      </div>
    );
  }
}
