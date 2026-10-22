import { expect, it } from "vitest";
import { type SceneDirection, TrainingScene } from "./training-scene";

const direction = (action: SceneDirection["action"]): SceneDirection => ({
  action,
  speaker:
    action === "brief" || action === "instructor" ? "instructor" : "tower",
  context: "",
  dialogue:
    action === "brief" || action === "instructor"
      ? ""
      : "Natural role dialogue",
  slow: false,
});
it("progresses from measured briefing and clearance delivery only", () => {
  const scene = new TrainingScene();
  expect(() => scene.accept(direction("clearance"), false)).toThrow();
  expect(scene.accept(direction("brief"), false)).toBe("brief");
  expect(scene.pending).toBe("brief");
  scene.interrupted("brief", 4);
  expect(scene.pending).toBe("brief");
  scene.heard("brief", "brief");
  expect(scene.pending).toBeNull();
  expect(scene.accept(direction("clearance"), false)).toBe("clearance");
  expect(scene.stage).toBe("initial");
  expect(() => scene.accept(direction("complete"), false)).toThrow();
  scene.interrupted("clearance", 8);
  expect(scene.pending).toBe("clearance");
  scene.accept(direction("clearance"), false);
  scene.heard("clearance", "clearance");
  expect(scene.stage).toBe("readback");
  scene.accept(direction("complete"), false);
  expect(scene.stage).toBe("complete");
  expect(() => scene.accept(direction("brief"), false)).toThrow();
  expect(() => scene.accept(direction("clearance"), false)).toThrow();
});
it("uncertainty and malformed routing cannot advance lifecycle", () => {
  const scene = new TrainingScene();
  scene.heard("brief", "brief");
  expect(() => scene.accept(direction("clearance"), true)).toThrow();
  expect(() =>
    scene.accept({ ...direction("clearance"), speaker: "instructor" }, false),
  ).toThrow();
  expect(() =>
    scene.accept({ ...direction("clarify"), action: "invented" as any }, false),
  ).toThrow();
  expect(scene.context()).toMatchObject({ stage: "initial", pending: null });
});
it("bounded history labels only measured assistant speech as complete", () => {
  const scene = new TrainingScene();
  scene.submitted("x".repeat(1000));
  scene.interrupted("unplayed generated speech");
  expect(scene.context().recentConversation).toHaveLength(1);
  expect(scene.context().recentConversation[0]).toMatchObject({
    role: "pilot",
    delivery: "submitted",
  });
  expect(scene.context().recentConversation[0].text).toHaveLength(400);
  scene.heard(null, "actually played");
  expect(scene.context().recentConversation.at(-1)).toMatchObject({
    role: "rio",
    delivery: "measured_complete",
  });
  scene.submitted("another turn");
  expect(scene.context().recentConversation).toHaveLength(2);
});
