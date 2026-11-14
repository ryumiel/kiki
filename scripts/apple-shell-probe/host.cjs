const fs = require("node:fs");
const { NativeGateway } = require("../../rio/src/transport/native-gateway");
const { startIOSHost } = require("../../rio/tests/sim/ios-host");
const control = process.argv[2];
let gateway;
const accept = NativeGateway.prototype.accept;
NativeGateway.prototype.accept = function (socket) {
  console.log(JSON.stringify({ event: "connection" }));
  return accept.call(this, socket);
};
const receive = NativeGateway.prototype.receive;
NativeGateway.prototype.receive = function (attachment, message) {
  gateway = this;
  console.log(
    JSON.stringify({
      event: "command",
      type: message.type,
      ready: message.type === "media_ready" ? message.ready : undefined,
    }),
  );
  return receive.call(this, attachment, message);
};
async function run() {
  const host = await startIOSHost((event) =>
    console.log(JSON.stringify(event)),
  );
  console.log(JSON.stringify({ event: "ready", endpoint: host.endpoint }));
  const timer = setInterval(() => {
    if (!control || !fs.existsSync(control)) return;
    const { kind } = JSON.parse(fs.readFileSync(control, "utf8"));
    fs.unlinkSync(control);
    const id = gateway?.session.nativeOperationId();
    if (!id) throw new Error("Fixture operation is absent");
    const send = (text) => {
      gateway.nativeTranscript(id, "rio", text, true);
      console.log(
        JSON.stringify({
          event: "transcript_sent",
          kind,
          bytes: Buffer.byteLength(text),
          at: Date.now(),
        }),
      );
    };
    if (kind === "small") send("qualification small");
    else if (kind === "large") send(`qualification large ${"가".repeat(4050)}`);
    else if (kind === "burst") {
      send("qualification advancing");
      setTimeout(() => send("qualification final marker"), 60);
    }
  }, 20);
  async function close() {
    clearInterval(timer);
    await host.close();
    console.log(JSON.stringify({ event: "closed" }));
  }
  process.once("SIGTERM", close);
  process.once("SIGINT", close);
}
run().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
