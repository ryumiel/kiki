// Required native-client schema formats. Keep codec behavior aligned with the
// language-neutral definitions in docs/ipc/native-client.md.
const safeCharacters =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_.: /-";

const addNativeClientFormats = (ajv, profile) => {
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
