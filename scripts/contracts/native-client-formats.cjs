// Required native-client schema formats. Keep codec behavior aligned with the
// language-neutral definitions in docs/ipc/native-client.md.
const safeCharacters =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_.: /-";

const addNativeClientFormats = (ajv, profile) => {
  const feedbackText = (value) =>
    value.isWellFormed() &&
    /\P{White_Space}/u.test(value) &&
    !Array.from(value).some(
      (ch) => ch.charCodeAt(0) < 32 && !"\t\r\n".includes(ch),
    );
  ajv.addFormat("kiki-feedback-text", feedbackText);
  ajv.addFormat(
    "kiki-feedback-title",
    (value) =>
      feedbackText(value) &&
      !/[\r\n]/.test(value) &&
      Buffer.byteLength(value) <= 256,
  );
  ajv.addFormat(
    "kiki-feedback-bytes",
    (value) => value.isWellFormed() && Buffer.byteLength(value) <= 16384,
  );
  ajv.addFormat("kiki-feedback-cursor", /^[ -~]{1,256}$/);
  ajv.addFormat(
    "kiki-feedback-time",
    /^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$/,
  );
  ajv.addFormat("kiki-hex-id", (value) => {
    const decoded = Buffer.from(value, "hex");
    return decoded.length === 16 && decoded.toString("hex") === value;
  });
  ajv.addFormat("kiki-safe-text", (value) =>
    Array.from(value).every((character) => safeCharacters.includes(character)),
  );
  ajv.addFormat("kiki-pcm-base64", (value) => {
    const decoded = Buffer.from(value, "base64");
    return (
      decoded.length > 0 &&
      decoded.length % 2 === 0 &&
      decoded.length <= profile.audio.max_frame_samples * 2 &&
      decoded.toString("base64") === value
    );
  });
};

module.exports = { addNativeClientFormats };
