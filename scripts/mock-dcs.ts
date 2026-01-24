import { connect } from "bun";

const PORT = 44100;
const HOST = "127.0.0.1";

console.log(`[MockDCS] Connecting to Core at ${HOST}:${PORT}...`);

try {
  const socket = await connect({
    hostname: HOST,
    port: PORT,
    socket: {
      data(socket, data) {
        const text = new TextDecoder().decode(data);
        const lines = text.split("\n");

        for (const line of lines) {
          const trimmed = line.trim();
          if (!trimmed) continue;

          try {
            const msg = JSON.parse(trimmed);
            
            // Log for verification
            console.log(`[MockDCS] Received: ${JSON.stringify(msg)}`);

            if (msg.type === "comm_send") {
              const id = msg.id;
              console.log(`[MockDCS] Processing comm_send ID: ${id}`);
              
              // Simulate DCS processing delay
              setTimeout(() => {
                const response = {
                  type: "response",
                  id: id,
                  success: true
                };
                const responseStr = JSON.stringify(response) + "\n";
                socket.write(responseStr);
                console.log(`[MockDCS] Sent response: ${JSON.stringify(response)}`);
              }, 100);
            }
          } catch (e) {
            console.error(`[MockDCS] Failed to parse JSON: ${trimmed}`, e);
          }
        }
      },
      open(socket) {
        console.log("[MockDCS] Connected!");
        // Send handshake
        const handshake = {
          type: "hello",
          version: "1.2.0",
          source: "dcs"
        };
        socket.write(JSON.stringify(handshake) + "\n");
        console.log(`[MockDCS] Sent handshake: ${JSON.stringify(handshake)}`);
      },
      close(socket) {
        console.log("[MockDCS] Connection closed");
      },
      error(socket, error) {
        console.error("[MockDCS] Socket error:", error);
      },
    },
  });
} catch (error) {
  console.error(`[MockDCS] Failed to connect: ${error}`);
  process.exit(1);
}
