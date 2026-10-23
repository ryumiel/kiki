import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ClientTranscript } from "../components/ClientTranscript";
import type { ClientSnapshot } from "../core/deploymentApi";

vi.mock("@ionic/react", () => import("./ionicMock"));
let resize: () => void;
beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: () => void) {
        resize = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});
const entries = (start = 0, count = 128): ClientSnapshot["transcript"] =>
  Array.from({ length: count }, (_, i) => ({
    id: String(start + i),
    role: (["pilot", "tower", "instructor", "rio"] as const)[i % 4],
    text: `Message ${start + i} ${"long wrapped content ".repeat(8)}`,
  }));
async function fixture() {
  let data = entries();
  const view = render(<ClientTranscript entries={data} />);
  const el = await screen.findByRole("region", {
    name: "Conversation transcript",
  });
  let top = 0,
    height = 300,
    rowHeight = 100,
    writes = 0;
  Object.defineProperties(el, {
    clientHeight: { get: () => height },
    scrollHeight: { get: () => data.length * rowHeight },
    scrollTop: {
      get: () => top,
      set: (v: number) => {
        writes++;
        top = Math.max(0, Math.min(v, data.length * rowHeight - height));
      },
    },
  });
  const rect = (y: number, h: number) => ({
    top: y,
    bottom: y + h,
    height: h,
    left: 0,
    right: 300,
    width: 300,
    x: 0,
    y,
    toJSON: () => ({}),
  });
  el.getBoundingClientRect = () => rect(0, height);
  function geometry() {
    el.querySelectorAll<HTMLElement>("[data-entry-id]").forEach((node, i) => {
      node.getBoundingClientRect = () => rect(i * rowHeight - top, rowHeight);
    });
  }
  geometry();
  act(() => resize());
  return {
    el,
    view,
    get top() {
      return top;
    },
    get writes() {
      return writes;
    },
    scroll(value: number) {
      el.scrollTop = value;
      fireEvent.scroll(el);
    },
    update(next: ClientSnapshot["transcript"]) {
      data = next;
      view.rerender(<ClientTranscript entries={data} />);
      geometry();
      act(() => resize());
    },
    resize(h: number, r: number) {
      height = h;
      rowHeight = r;
      act(() => resize());
    },
  };
}
it("renders authoritative roles and text without interpreting markup", async () => {
  render(
    <ClientTranscript
      entries={[
        { id: "a", role: "rio", text: "<script>not HTML</script>" },
        { id: "b", role: "pilot", text: "Pilot text" },
        { id: "c", role: "tower", text: "Tower text" },
        { id: "d", role: "instructor", text: "Instructor text" },
      ]}
    />,
  );
  await screen.findByRole("region", { name: "Conversation transcript" });
  for (const role of ["Pilot", "Rio", "Tower", "Instructor"])
    expect(screen.getByText(role)).toBeDefined();
  expect(screen.getByText("<script>not HTML</script>")).toBeDefined();
  expect(document.querySelector("script")).toBeNull();
});
it("follows at bottom, preserves history through append and fixed-length rotation, then resumes explicitly", async () => {
  const f = await fixture();
  expect(f.top).toBe(12500);
  f.scroll(400);
  expect(screen.getByRole("button", { name: "Jump to latest" })).toBeDefined();
  f.update(entries(0, 129));
  expect(f.top).toBe(400);
  f.update(entries(1, 128));
  expect(f.top).toBe(300);
  fireEvent.click(screen.getByRole("button", { name: "Jump to latest" }));
  expect(f.top).toBe(12500);
  expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
});
it("preserves an anchor on reflow, reports eviction, and resets follow only on empty content", async () => {
  const f = await fixture();
  f.scroll(450);
  f.resize(200, 120);
  expect(f.top).toBe(530);
  f.update(entries(20, 128));
  expect(f.top).toBe(0);
  expect(
    screen.getByText("Earlier messages are no longer retained."),
  ).toBeDefined();
  f.update([]);
  expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
  f.update(entries(200, 10));
  expect(f.top).toBe(1000);
});
it("does not restore on unchanged polls and lets keyboard reach both retained ends", async () => {
  const f = await fixture();
  f.scroll(400);
  const writes = f.writes;
  f.view.rerender(<ClientTranscript entries={entries()} />);
  expect(f.writes).toBe(writes);
  f.el.focus();
  fireEvent.keyDown(f.el, { key: "Home" });
  expect(f.top).toBe(0);
  fireEvent.keyDown(f.el, { key: "PageDown" });
  expect(f.top).toBe(300);
  fireEvent.keyDown(f.el, { key: "End" });
  expect(f.top).toBe(12500);
  expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
});

it("keeps the history anchor while the latest utterance grows in place", async () => {
  const f = await fixture();
  f.scroll(500);
  const before = f.top;
  for (const text of ["Gun", "Gunfighter", "Gunfighter One One."]) {
    const next = entries();
    next[127].text = text;
    f.update(next);
    expect(f.top).toBe(before);
    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();
  }
  f.update([
    ...entries(),
    { id: "128", role: "tower", text: "Cleared for takeoff" },
  ]);
  expect(f.top).toBe(before);
});
