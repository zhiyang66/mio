import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertCircle, RotateCcw } from "lucide-react";

interface ChunkErrorBoundaryProps {
  children: ReactNode;
  compact?: boolean;
}

interface ChunkErrorBoundaryState {
  hasError: boolean;
}

export class ChunkErrorBoundary extends Component<
  ChunkErrorBoundaryProps,
  ChunkErrorBoundaryState
> {
  state: ChunkErrorBoundaryState = { hasError: false };

  static getDerivedStateFromError(): ChunkErrorBoundaryState {
    return { hasError: true };
  }

  componentDidCatch(_error: Error, _info: ErrorInfo) {
    // Error UI provides safe one-click reload recovery
  }

  render() {
    if (!this.state.hasError) {
      return this.props.children;
    }
    return (
      <section
        className="card"
        role="alert"
        style={{
          padding: this.props.compact ? "20px 18px" : "36px 24px",
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          justifyContent: "center",
          gap: 10,
          textAlign: "center",
        }}
      >
        <AlertCircle size={20} style={{ color: "var(--error)", display: "block" }} />
        <div style={{ fontSize: 13.5, fontWeight: 600, color: "var(--text)" }}>
          页面模块加载失败
        </div>
        <div style={{ fontSize: 12, color: "var(--text-sub)", maxWidth: 360, lineHeight: 1.5 }}>
          可能是网络波动或应用刚刚更新所致，请点击下方按钮重新加载界面。
        </div>
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={() => window.location.reload()}
        >
          <RotateCcw size={13} />
          <span>重新加载</span>
        </button>
      </section>
    );
  }
}
