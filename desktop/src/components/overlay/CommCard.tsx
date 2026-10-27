type CommCardProps = {
  intent: string;
  status: string;
  correctedLine?: string;
  blockedReason?: string;
};

function CommCard({
  intent,
  status,
  correctedLine,
  blockedReason,
}: CommCardProps) {
  const isBlocked = status === "blocked";
  const intentName = intent.split(".").pop() ?? intent;

  return (
    <div
      className={`comm-card ${isBlocked ? "comm-card-blocked" : "comm-card-executed"}`}
    >
      <div className="comm-card-header">
        <span className="comm-card-intent">{intentName}</span>
        <span
          className={`comm-card-status ${isBlocked ? "status-blocked" : "status-executed"}`}
        >
          {isBlocked ? "BLOCKED" : status === "queued" ? "QUEUED" : "SENT"}
        </span>
      </div>
      {correctedLine && (
        <div className="comm-card-corrected">
          <span className="gold-line">{correctedLine}</span>
        </div>
      )}
      {isBlocked && blockedReason && (
        <div className="comm-card-reason">
          {blockedReason.replace(/_/g, " ")}
        </div>
      )}
    </div>
  );
}

export default CommCard;
