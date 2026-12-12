import type { FeedbackDraft } from "../contracts/FeedbackDraft";
import type { FeedbackReply } from "../contracts/FeedbackReply";
import { invokeCommand } from "./invoke";

export function rioFeedback(action: FeedbackDraft, connection = "") {
  return invokeCommand<FeedbackReply>("rio_feedback", { connection, action });
}
