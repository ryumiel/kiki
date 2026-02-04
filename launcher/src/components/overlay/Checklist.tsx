type ChecklistProps = {
  title: string;
  status: string;
  currentStep: string;
  nextStep?: string;
};

function Checklist({ title, status, currentStep, nextStep }: ChecklistProps) {
  const isCompleted = status === "completed";

  return (
    <div className={`checklist ${isCompleted ? "checklist-completed" : ""}`}>
      <div className="checklist-header">
        <span className="checklist-title">{title}</span>
        {isCompleted && <span className="checklist-done">✓</span>}
      </div>
      <div className="checklist-steps">
        <div className="checklist-step current">
          <span className="step-marker">▶</span>
          <span className="step-text">{currentStep}</span>
        </div>
        {nextStep && (
          <div className="checklist-step next">
            <span className="step-marker">○</span>
            <span className="step-text">{nextStep}</span>
          </div>
        )}
      </div>
    </div>
  );
}

export default Checklist;
