type WarningProps = {
  text: string;
  priority: string;
};

function Warning({ text, priority }: WarningProps) {
  const priorityClass = priority === "high" ? "warning-high" : "warning-normal";

  return (
    <div className={`warning ${priorityClass}`}>
      <span className="warning-text">{text}</span>
    </div>
  );
}

export default Warning;
