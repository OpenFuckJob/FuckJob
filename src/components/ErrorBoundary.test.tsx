import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { ErrorBoundary } from "./ErrorBoundary";

function Boom({ shouldThrow, label }: { shouldThrow: boolean; label: string }) {
  if (shouldThrow) {
    throw new Error(`boom: ${label}`);
  }
  return <div>{`正常渲染 · ${label}`}</div>;
}

describe("ErrorBoundary", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("catches render error in section variant and recovers via 重试 button", () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const onReset = vi.fn();
    let shouldThrow = true;

    function DynamicBoom() {
      return <Boom shouldThrow={shouldThrow} label="section" />;
    }

    render(
      <ErrorBoundary variant="section" onReset={onReset}>
        <DynamicBoom />
      </ErrorBoundary>,
    );
    expect(screen.getByText("当前视图加载失败")).toBeInTheDocument();
    expect(screen.getByText("boom: section")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重新加载" })).not.toBeInTheDocument();

    shouldThrow = false;
    fireEvent.click(screen.getByRole("button", { name: /重\s*试/ }));
    expect(onReset).toHaveBeenCalledTimes(1);
    expect(screen.getByText("正常渲染 · section")).toBeInTheDocument();
    expect(errorSpy).toHaveBeenCalled();
  });

  it("renders app variant with 重新加载 button and auto-resets when resetKey changes", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});

    const { rerender } = render(
      <ErrorBoundary variant="app" resetKey="tab-a">
        <Boom shouldThrow={true} label="tab-a" />
      </ErrorBoundary>,
    );

    expect(screen.getByText("页面出现异常")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /重新加载/ })).toBeInTheDocument();

    rerender(
      <ErrorBoundary variant="app" resetKey="tab-b">
        <Boom shouldThrow={false} label="tab-b" />
      </ErrorBoundary>,
    );

    expect(screen.queryByText("页面出现异常")).not.toBeInTheDocument();
    expect(screen.getByText("正常渲染 · tab-b")).toBeInTheDocument();
  });
});
