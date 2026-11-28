const net = require("node:net");
const { once } = require("node:events");

async function open(name) {
  if (!/^\\\\\.\\pipe\\kiki-rio-[a-f0-9-]+-(log|status)$/.test(name ?? "")) {
    throw new Error("Invalid managed Rio pipe name");
  }
  const socket = net.createConnection(name);
  const response = Promise.race([
    once(socket, "data").then(([chunk]) => chunk),
    once(socket, "close").then(() => {
      throw new Error("Managed Rio pipe closed before admission");
    }),
  ]);
  try {
    const acknowledgement = await response;
    if (acknowledgement.length !== 1 || acknowledgement[0] !== 1)
      throw new Error("Invalid managed Rio pipe admission");
  } catch (error) {
    socket.destroy();
    throw error;
  }
  socket.unref();
  socket.on("error", () => process.exit(1));
  socket.on("end", () => process.exit(1));
  return socket;
}

async function run() {
  let log;
  let status;
  try {
    log = await open(process.env.KIKI_MANAGED_RIO_LOG_PIPE);
    status = await open(process.env.KIKI_MANAGED_RIO_STATUS_PIPE);
    globalThis[Symbol.for("kiki.rio.managed-output")] = {
      log: {
        write(line) {
          if (log.writableLength < 1024 * 1024) log.write(line);
        },
      },
      status: (line) => status.write(line),
    };
    require("ts-node/register");
    require("./index.ts");
  } catch (error) {
    status?.end();
    log?.end(JSON.stringify({ level: "fatal", msg: String(error) }) + "\n");
    process.exitCode = 1;
  }
}

void run();
