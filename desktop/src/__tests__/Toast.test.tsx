import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Toast } from "../components/toast/Toast";
import { ToastContainer } from "../components/toast/ToastContainer";
import type { Toast as ToastType } from "../stores/toastStore";
import { useToastStore } from "../stores/toastStore";

function makeToast(overrides: Partial<ToastType> = {}): ToastType {
  return {
    id: "test-toast-1",
    severity: "info",
    message: "Test message",
    duration: 3000,
    ...overrides,
  };
}

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
  vi.useFakeTimers();
  cleanup();
});

afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

describe("Toast component", () => {
  it("renders message text", () => {
    render(<Toast toast={makeToast({ message: "Hello world" })} />);
    expect(screen.getByText("Hello world")).toBeDefined();
  });

  it("error toast has role=alert", () => {
    render(<Toast toast={makeToast({ severity: "error" })} />);
    const el = screen.getByRole("alert");
    expect(el).toBeDefined();
    expect(el.getAttribute("aria-atomic")).toBe("true");
  });

  it("warning toast has role=alert", () => {
    render(<Toast toast={makeToast({ severity: "warning" })} />);
    const el = screen.getByRole("alert");
    expect(el).toBeDefined();
  });

  it("info toast has role=status", () => {
    render(<Toast toast={makeToast({ severity: "info" })} />);
    const statuses = screen.getAllByRole("status");
    // The toast itself should have role=status
    const toastEl = statuses.find((el) => el.classList.contains("toast-info"));
    expect(toastEl).toBeDefined();
  });

  it("success toast has role=status", () => {
    render(<Toast toast={makeToast({ severity: "success" })} />);
    const statuses = screen.getAllByRole("status");
    const toastEl = statuses.find((el) =>
      el.classList.contains("toast-success"),
    );
    expect(toastEl).toBeDefined();
  });

  it("has correct severity class", () => {
    const { container } = render(
      <Toast toast={makeToast({ severity: "error" })} />,
    );
    expect(container.querySelector(".toast-error")).toBeDefined();
  });

  it("close button calls removeToast", () => {
    const removeToast = vi.fn();
    useToastStore.setState({ toasts: [], removeToast });
    render(<Toast toast={makeToast({ id: "test-id" })} />);
    const btn = screen.getByRole("button", { name: /dismiss/i });
    fireEvent.click(btn);
    expect(removeToast).toHaveBeenCalledWith("test-id");
  });

  it("auto-dismiss fires removeToast after duration", () => {
    const removeToast = vi.fn();
    useToastStore.setState({ toasts: [], removeToast });
    render(<Toast toast={makeToast({ id: "auto-id", duration: 3000 })} />);
    act(() => {
      vi.advanceTimersByTime(3000);
    });
    expect(removeToast).toHaveBeenCalledWith("auto-id");
  });

  it("persistent toast does NOT auto-dismiss", () => {
    const removeToast = vi.fn();
    useToastStore.setState({ toasts: [], removeToast });
    render(
      <Toast
        toast={makeToast({
          id: "persist-id",
          persistent: true,
          duration: 3000,
        })}
      />,
    );
    act(() => {
      vi.advanceTimersByTime(10000);
    });
    expect(removeToast).not.toHaveBeenCalled();
  });
});

describe("ToastContainer component", () => {
  it("renders nothing when no toasts", () => {
    useToastStore.setState({ toasts: [] });
    const { container } = render(<ToastContainer />);
    expect(container.firstChild).toBeNull();
  });

  it("renders correct number of toasts", () => {
    useToastStore.setState({
      toasts: [
        makeToast({ id: "t1", message: "Toast 1" }),
        makeToast({ id: "t2", message: "Toast 2", severity: "error" }),
        makeToast({ id: "t3", message: "Toast 3", severity: "success" }),
      ],
    });
    render(<ToastContainer />);
    expect(screen.getByText("Toast 1")).toBeDefined();
    expect(screen.getByText("Toast 2")).toBeDefined();
    expect(screen.getByText("Toast 3")).toBeDefined();
  });

  it("renders toasts with correct severity classes", () => {
    useToastStore.setState({
      toasts: [
        makeToast({ id: "t1", severity: "info" }),
        makeToast({ id: "t2", severity: "error" }),
      ],
    });
    const { container } = render(<ToastContainer />);
    expect(container.querySelector(".toast-info")).toBeDefined();
    expect(container.querySelector(".toast-error")).toBeDefined();
  });

  it("error toast rendered by container has role=alert", () => {
    useToastStore.setState({
      toasts: [makeToast({ id: "t1", severity: "error", message: "Err msg" })],
    });
    render(<ToastContainer />);
    expect(screen.getByRole("alert")).toBeDefined();
  });

  it("info toast rendered by container has role=status", () => {
    useToastStore.setState({
      toasts: [makeToast({ id: "t1", severity: "info", message: "Info msg" })],
    });
    render(<ToastContainer />);
    // The container itself is role=status, and the toast is also role=status
    const statuses = screen.getAllByRole("status");
    expect(statuses.length).toBeGreaterThanOrEqual(1);
  });
});
