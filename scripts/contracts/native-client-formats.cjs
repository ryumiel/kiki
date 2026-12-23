// Voice v4 control formats shared by native and protected clients.
const safeCharacters =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_.: /-";

const addNativeClientFormats = (ajv) => {
  ajv.addFormat("kiki-hex-id", (value) => {
    const decoded = Buffer.from(value, "hex");
    return decoded.length === 16 && decoded.toString("hex") === value;
  });
  ajv.addFormat("kiki-safe-text", (value) =>
    Array.from(value).every((character) => safeCharacters.includes(character)),
  );
};

module.exports = { addNativeClientFormats };
