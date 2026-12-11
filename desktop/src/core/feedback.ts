import type { FeedbackDraft } from "../contracts/FeedbackDraft";
import type { FeedbackRecord } from "../contracts/FeedbackRecord";
import { invokeCommand } from "./invoke";

export const beginFeedback = () => invokeCommand<string>("begin_feedback");
export const saveFeedback = (draft: FeedbackDraft) =>
  invokeCommand<FeedbackRecord>("save_feedback", { draft });
export const listFeedback = () =>
  invokeCommand<FeedbackRecord[]>("list_feedback");
