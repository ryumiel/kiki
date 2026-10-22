export type SceneAction =
  | "brief"
  | "clearance"
  | "clarify"
  | "complete"
  | "instructor";
export type TowerSceneAction = "clearance" | "clarify" | "complete";
export type SceneDirection = {
  action: SceneAction;
  speaker: "tower" | "instructor";
  context: string;
  dialogue: string;
  slow: boolean;
};
/** Scenario lifecycle only. Semantic radio decisions belong to the Director. */
export class TrainingScene {
  stage: "initial" | "readback" | "complete" = "initial";
  pending: "brief" | "clearance" | null = "brief";
  private clearanceIssued = false;
  private conversation: { role: "pilot" | "rio"; text: string }[] = [];
  playback: {
    text: string;
    status: "complete" | "interrupted";
    playedSamples?: number;
  } | null = null;
  context() {
    return {
      stage: this.stage,
      pending: this.pending,
      recentConversation: this.conversation.slice(-2).map((e) => ({
        ...e,
        text: e.text.slice(0, 400),
        delivery: e.role === "rio" ? "measured_complete" : "submitted",
      })),
      playback: this.playback,
    };
  }
  submitted(text: string) {
    this.conversation.push({ role: "pilot", text });
    this.conversation = this.conversation.slice(-8);
  }
  /** Header validation never claims a prompt heard or a drill complete. */
  validateTower(action: TowerSceneAction, unclear: boolean) {
    if (!["clearance", "clarify", "complete"].includes(action))
      throw new Error("SCENE_HEADER_INVALID");
    if (
      action === "clearance" &&
      (unclear ||
        this.stage === "complete" ||
        this.pending === "brief" ||
        (this.stage === "readback" && !this.clearanceIssued))
    )
      throw new Error("SCENE_CLEARANCE_INVALID");
    if (
      action === "complete" &&
      (unclear || this.stage !== "readback" || this.pending)
    )
      throw new Error("SCENE_COMPLETION_INVALID");
  }
  reserveTower(action: TowerSceneAction, unclear: boolean): "clearance" | null {
    this.validateTower(action, unclear);
    if (action === "clearance") {
      this.clearanceIssued = true;
      this.pending = "clearance";
      return "clearance";
    }
    return null;
  }
  accept(
    direction: SceneDirection,
    unclear: boolean,
    deferCompletion = false,
  ): "brief" | "clearance" | null {
    if (
      !direction ||
      !["brief", "clearance", "clarify", "complete", "instructor"].includes(
        direction.action,
      ) ||
      !["tower", "instructor"].includes(direction.speaker) ||
      typeof direction.context !== "string" ||
      direction.context.length > 400 ||
      typeof direction.dialogue !== "string" ||
      direction.dialogue.length > 1600 ||
      typeof direction.slow !== "boolean" ||
      (direction.speaker === "tower"
        ? !direction.dialogue.trim()
        : direction.dialogue !== "")
    )
      throw new Error("SCENE_DIRECTION_INVALID");
    const { action, speaker } = direction;
    if (
      (action === "brief" || action === "instructor") !==
      (speaker === "instructor")
    )
      throw new Error("SCENE_SPEAKER_INVALID");
    if (action === "brief") {
      if (this.stage === "complete" || this.pending === "clearance")
        throw new Error("SCENE_BRIEF_INVALID");
      this.pending = "brief";
      return "brief";
    }
    if (action === "clearance") {
      if (
        unclear ||
        this.stage === "complete" ||
        this.pending === "brief" ||
        (this.stage === "readback" && !this.clearanceIssued)
      )
        throw new Error("SCENE_CLEARANCE_INVALID");
      this.clearanceIssued = true;
      this.pending = "clearance";
      return "clearance";
    }
    if (action === "complete") {
      if (unclear || this.stage !== "readback" || this.pending)
        throw new Error("SCENE_COMPLETION_INVALID");
      if (!deferCompletion) this.stage = "complete";
    }
    return null;
  }
  heard(prompt: "brief" | "clearance" | null, text: string, completed = false) {
    if (completed) {
      this.validateTower("complete", false);
      this.stage = "complete";
    }
    this.conversation.push({ role: "rio", text });
    this.conversation = this.conversation.slice(-8);
    this.playback = { text: text.slice(0, 1600), status: "complete" };
    if (prompt && this.pending === prompt) {
      this.pending = null;
      if (prompt === "clearance") this.stage = "readback";
    }
  }
  interrupted(text: string, playedSamples?: number) {
    this.playback = {
      text: text.slice(0, 1600),
      status: "interrupted",
      playedSamples,
    };
  }
}
