import { Component, type ErrorInfo, type ReactNode } from "react";
import { Alert, Button, Space } from "antd";

export interface ErrorBoundaryProps {
  children: ReactNode;
  variant?: "app" | "section";
  title?: string;
  resetKey?: string | number | null;
  onReset?: () => void;
}

interface ErrorBoundaryState {
  error: Error | null;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error("[ErrorBoundary]", error, info.componentStack);
  }

  componentDidUpdate(prevProps: ErrorBoundaryProps): void {
    if (this.state.error && prevProps.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
    }
  }

  private handleReset = (): void => {
    this.setState({ error: null });
    this.props.onReset?.();
  };

  private handleReload = (): void => {
    window.location.reload();
  };

  render(): ReactNode {
    const { error } = this.state;
    if (!error) {
      return this.props.children;
    }

    const variant = this.props.variant ?? "section";
    const title = this.props.title ?? (variant === "app" ? "页面出现异常" : "当前视图加载失败");
    const detail = error.message?.trim() || undefined;

    const actions = (
      <Space size={8}>
        <Button size="small" type="primary" onClick={this.handleReset}>
          重试
        </Button>
        {variant === "app" && (
          <Button size="small" onClick={this.handleReload}>
            重新加载
          </Button>
        )}
      </Space>
    );

    if (variant === "app") {
      return (
        <main className="app-loading">
          <div style={{ maxWidth: 480, width: "100%" }}>
            <Alert type="error" showIcon title={title} description={detail} action={actions} />
          </div>
        </main>
      );
    }

    return (
      <div style={{ padding: 20 }}>
        <Alert type="error" showIcon title={title} description={detail} action={actions} />
      </div>
    );
  }
}

export default ErrorBoundary;
