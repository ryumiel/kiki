type SubtitleProps = {
  text: string;
  severity?: string;
};

function Subtitle({ text, severity = "info" }: SubtitleProps) {
  const severityClass = `subtitle-${severity}`;

  return (
    <div className={`subtitle ${severityClass}`}>
      <span className="subtitle-text">{text}</span>
    </div>
  );
}

export default Subtitle;
