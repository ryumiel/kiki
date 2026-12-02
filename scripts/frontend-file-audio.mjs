import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmdirSync,
  writeFileSync,
} from "node:fs";
import { createConnection } from "node:net";
import { basename, dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../", import.meta.url));
const driver =
  "client_transport::client_transport_file_audio_driver::file_audio_frontend_driver";
const marker = "kiki-frontend-file-audio-v1";
const rate = 24_000;
const frames = 1501;
const response = Buffer.alloc(481 * 2);
response.fill(Buffer.from([0x34, 0x12]));
response.writeInt16LE(-2, response.length - 2);

function wav(label) {
  const data = Buffer.alloc(44 + frames * 2);
  data.write("RIFF");
  data.writeUInt32LE(data.length - 8, 4);
  data.write("WAVEfmt ", 8);
  data.writeUInt32LE(16, 16);
  data.writeUInt16LE(1, 20);
  data.writeUInt16LE(1, 22);
  data.writeUInt32LE(rate, 24);
  data.writeUInt32LE(rate * 2, 28);
  data.writeUInt16LE(2, 32);
  data.writeUInt16LE(16, 34);
  data.write("data", 36);
  data.writeUInt32LE(data.length - 44, 40);
  for (let i = 0; i < frames; i++) {
    const sample = (label === "A" ? 1 : -1) * (4000 + (i % 47) * 91);
    data.writeInt16LE(sample, 44 + i * 2);
  }
  return data;
}

function build(command, args, cwd, log) {
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  writeFileSync(log, result.stderr ?? "");
  if (result.error) throw result.error;
  assert.equal(result.status, 0, `Build failed. See ${log}`);
  return result.stdout;
}

function launch(executable, args, env, name, trace) {
  const process = spawn(executable, args, {
    env,
    windowsHide: true,
    stdio: ["pipe", "pipe", "pipe"],
  });
  const events = [];
  let exit;
  const done = new Promise((resolveExit) => {
    process.on("error", (error) => {
      exit = { error };
    });
    process.on("close", (code, signal) => {
      exit ??= { code, signal };
      resolveExit(exit);
    });
  });
  process.stdin.on("error", () => {}); // A child may fail before reading its command.
  process.stderr.on("data", (chunk) =>
    appendFileSync(`${trace}.${name}.stderr`, chunk),
  );
  createInterface({ input: process.stdout }).on("line", (line) => {
    if (!line.startsWith("{")) {
      if (line) appendFileSync(`${trace}.${name}.stdout`, `${line}\n`);
      return;
    }
    try {
      const event = JSON.parse(line);
      events.push(event);
      const { code, ...safe } = event; // Invitations stay in the private pipes.
      appendFileSync(trace, `${JSON.stringify({ source: name, ...safe })}\n`);
    } catch (error) {
      exit = { error };
    }
  });
  return {
    send(command) {
      assert.equal(exit, undefined, `${name} stopped. See ${trace}`);
      process.stdin.write(`${command}\n`);
    },
    async next(predicate, from = events.length) {
      const deadline = Date.now() + 12_000;
      while (Date.now() < deadline) {
        const event = events.slice(from).find(predicate);
        if (event) return event;
        if (exit) break;
        await delay(20);
      }
      throw new Error(
        `${name} did not report the expected stage. See ${trace}`,
        { cause: exit?.error },
      );
    },
    events,
    async stop() {
      process.stdin.end();
      const closed = await Promise.race([
        done,
        delay(3000, null, { ref: false }),
      ]);
      if (closed) return closed;
      process.kill();
      return await Promise.race([
        done,
        delay(
          5000,
          { error: new Error(`${name} did not exit`) },
          { ref: false },
        ),
      ]);
    },
  };
}

function request(child, command, event = command) {
  const from = child.events.length;
  child.send(command);
  return child.next((message) => message.event === event, from);
}

async function state(child, predicate) {
  const deadline = Date.now() + 8_000;
  let observed;
  while (Date.now() < deadline) {
    observed = await request(child, "snapshot");
    if (predicate(observed)) return observed;
    await delay(40);
  }
  throw new Error(`Frontend state timed out at ${JSON.stringify(observed)}`);
}

async function turn(rio, owner, observer, label, conversation, trace) {
  const active = await request(owner, "snapshot");
  const idle = await request(observer, "snapshot");
  assert.equal(active.snapshot.shared_conversation_id, conversation);
  assert.equal(idle.snapshot.shared_conversation_id, conversation);
  assert.equal(active.snapshot.shared_voice_role, "owner");
  assert.equal(idle.snapshot.shared_voice_role, "observer");
  const commitFrom = rio.events.length;
  // The observer actively tries its own physical PTT path during this turn.
  assert.equal((await request(observer, "press")).ok, false);
  assert.equal((await request(owner, "press")).ok, true);
  await state(
    owner,
    ({ media }) => media.captures === active.media.captures + 1,
  );
  assert.equal((await request(owner, "release")).ok, true);
  const received = await rio.next(
    ({ event }) => event === "rio_commit",
    commitFrom,
  );
  assert.equal(received.samples, frames);
  assert.equal(
    received.sha256,
    createHash("sha256").update(wav(label).subarray(44)).digest("hex"),
  );
  const completed = await state(owner, ({ media }) =>
    media.stages
      .slice(active.media.stages.length)
      .some(({ stage }) => stage === "playback_complete_queued"),
  );
  assert.equal(
    completed.media.captured_samples - active.media.captured_samples,
    frames,
  );
  assert.equal(
    completed.media.played_samples - active.media.played_samples,
    response.length / 2,
  );
  const after = await request(observer, "snapshot");
  for (const key of ["captures", "captured_samples", "played_samples"]) {
    assert.equal(after.media[key], idle.media[key], `observer ${key}`);
  }
  assert.equal(after.snapshot.ptt_pressed, false);
  appendFileSync(
    trace,
    `${JSON.stringify({
      event: "turn_verified",
      owner: label,
      conversation,
      captured_samples: received.samples,
      capture_sha256: received.sha256,
      played_samples:
        completed.media.played_samples - active.media.played_samples,
      observer_captured_samples:
        after.media.captured_samples - idle.media.captured_samples,
      observer_played_samples:
        after.media.played_samples - idle.media.played_samples,
    })}\n`,
  );
}

async function select(target, previous, id) {
  let selection;
  const deadline = Date.now() + 5_000;
  do {
    selection = await request(target, "select");
    if (!selection.ok && /^Wait for Rio/.test(selection.error ?? "")) {
      await delay(50);
      continue;
    }
    break;
  } while (Date.now() < deadline);
  assert.equal(selection.ok, true, selection.error);
  const stages = selection.media.stages;
  const decision = stages.findLast(({ stage }) => stage === "rio_decision");
  const role = stages.findLast(({ stage }) => stage === "role_applied");
  assert.equal(decision.result, "ok");
  assert.equal(role.role, "owner");
  assert.equal(String(role.revision), decision.revision);
  const newOwner = await state(
    target,
    ({ snapshot }) =>
      snapshot.shared_voice_role === "owner" &&
      snapshot.input_ready &&
      snapshot.output_ready,
  );
  const newObserver = await state(
    previous,
    ({ snapshot }) => snapshot.shared_voice_role === "observer",
  );
  assert.equal(newOwner.snapshot.shared_conversation_id, id);
  assert.equal(newObserver.snapshot.shared_conversation_id, id);
}

function listenerClosed(address) {
  return new Promise((done, fail) => {
    const socket = createConnection({
      host: "127.0.0.1",
      port: Number(address.split(":")[1]),
    });
    socket.setTimeout(1000);
    socket.once("connect", () => {
      socket.destroy();
      fail(new Error("owned Rio listener remained open"));
    });
    socket.once("timeout", () => {
      socket.destroy();
      fail(new Error("listener cleanup check timed out"));
    });
    socket.once("error", (error) => {
      if (error.code === "ECONNREFUSED") done();
      else fail(error);
    });
  });
}

async function run(
  profile,
  buildDir,
  frontend,
  rioBinary,
  pass,
  priorInstallations,
) {
  const trace = join(buildDir, `pass-${pass}.jsonl`);
  const rio = launch(
    rioBinary,
    ["-test.run=^TestFrontendFileAudioRio$"],
    {
      ...process.env,
      KIKI_FILE_AUDIO_RIO_PROFILE: join(profile, "rio-profile"),
      KIKI_FILE_AUDIO_RIO_LISTEN: "127.0.0.1:0",
    },
    "rio",
    trace,
  );
  const children = [];
  let address;
  let evidence;
  let failure;
  try {
    ({ address } = await rio.next(({ event }) => event === "rio_listening", 0));
    const before = (await request(rio, "installations", "rio_installations"))
      .installations;
    assert.ok(
      before.length === 0 || before.length === 2,
      "expected an empty or enrolled profile",
    );
    if (priorInstallations) assert.deepEqual(before, priorInstallations);
    const connect = async (label) => {
      const root = join(profile, label);
      const output = join(root, `${basename(buildDir)}-${pass}.pcm`);
      const child = launch(
        frontend,
        ["--exact", driver, "--ignored", "--nocapture"],
        {
          ...process.env,
          KIKI_FILE_AUDIO_FRONTEND: root,
          KIKI_FILE_AUDIO_PCM: output,
          KIKI_FILE_AUDIO_ADDRESS: address,
          KIKI_FILE_AUDIO_LABEL: label,
        },
        label,
        trace,
      );
      children.push(child);
      const auth = await child.next(({ event }) => event === "profile", 0);
      assert.equal(auth.reuse, before.length === 2);
      if (!auth.reuse) {
        const { code } = await request(rio, "invite", "rio_invitation");
        await request(child, code, "enrolled");
      }
      return { child, output };
    };
    const { child: a, output: aPcm } = await connect("A");
    const initial = await state(
      a,
      ({ snapshot }) =>
        snapshot.shared_voice_role === "owner" &&
        snapshot.input_ready &&
        snapshot.output_ready,
    );
    const id = initial.snapshot.shared_conversation_id;
    assert.ok(id);
    const { child: b, output: bPcm } = await connect("B");
    await state(b, ({ snapshot }) => snapshot.shared_voice_role === "observer");
    evidence = (await request(rio, "installations", "rio_installations"))
      .installations;
    assert.deepEqual(evidence.map(({ device }) => device).sort(), [
      "File Audio A",
      "File Audio B",
    ]);
    assert.equal(new Set(evidence.map(({ id }) => id)).size, 2);
    assert.ok(evidence.every(({ app }) => app === "Kiki Frontend"));
    if (before.length) assert.deepEqual(evidence, before);
    assert.equal((await request(a, "start")).ok, true);
    await state(
      a,
      ({ snapshot }) =>
        snapshot.operation_active &&
        snapshot.provider_ready &&
        snapshot.conversation_mode === "general",
    );
    await turn(rio, a, b, "A", id, trace);
    await select(b, a, id);
    const wavPath = join(profile, "A", "input.wav");
    const faultPath = join(buildDir, `unavailable-A-${pass}.wav`);
    renameSync(wavPath, faultPath);
    try {
      const previous = await request(a, "snapshot");
      const refused = await request(a, "select");
      assert.equal(refused.ok, false);
      assert.match(refused.error, /Prepare the local microphone and speakers/);
      assert.equal(
        refused.media.failed_preparations,
        previous.media.failed_preparations + 1,
      );
      assert.deepEqual(
        refused.media.stages.slice(previous.media.stages.length),
        [{ stage: "device_preparation", ready: false }],
      );
      assert.equal(refused.snapshot.shared_voice_role, "observer");
      await turn(rio, b, a, "B", id, trace);
    } finally {
      renameSync(faultPath, wavPath);
    }
    await select(a, b, id);
    await turn(rio, a, b, "A", id, trace);
    assert.equal(
      rio.events.filter(({ event }) => event === "rio_commit").length,
      3,
    );
    assert.deepEqual(readFileSync(aPcm), Buffer.concat([response, response]));
    assert.deepEqual(readFileSync(bPcm), response);
  } catch (error) {
    failure = error;
    const lastStages = children.map((child) => {
      const latest = child.events.findLast(({ media }) => media);
      return latest?.media.stages.at(-1) ?? { stage: "profile" };
    });
    const summary = {
      event: "runner_failure",
      last_a_stage: lastStages[0],
      last_b_stage: lastStages[1],
    };
    appendFileSync(trace, `${JSON.stringify(summary)}\n`);
    console.error(`Last Frontend stages: ${JSON.stringify(summary)}`);
  } finally {
    const results = await Promise.allSettled(
      children.map((child) => child.stop()),
    );
    results.push(...(await Promise.allSettled([rio.stop()])));
    const cleanupErrors = [];
    for (const result of results) {
      if (result.status === "rejected") cleanupErrors.push(result.reason);
      else if (result.value.error) cleanupErrors.push(result.value.error);
      else if (result.value.code === null)
        cleanupErrors.push(
          new Error("owned subprocess required forced termination"),
        );
    }
    if (address) {
      try {
        await listenerClosed(address);
      } catch (error) {
        cleanupErrors.push(error);
      }
    }
    if (cleanupErrors.length) {
      failure = new AggregateError(
        [...(failure ? [failure] : []), ...cleanupErrors],
        `Subprocess cleanup failed. See ${trace}`,
      );
    } else {
      appendFileSync(
        trace,
        `${JSON.stringify({
          event: "runner_cleanup",
          exited: results.length,
          listener_closed: Boolean(address),
        })}\n`,
      );
      if (!failure && results.some((result) => result.value.code !== 0)) {
        failure = new Error(`Subprocess exited with an error. See ${trace}`);
      }
    }
  }
  if (failure) throw failure;
  return evidence;
}

async function main() {
  assert.equal(
    process.platform,
    "win32",
    "The protected file-audio runner requires Windows",
  );
  const args = process.argv.slice(2);
  assert.ok(
    args.length === 0 || (args.length === 2 && args[0] === "--profile"),
    "Usage: node scripts/frontend-file-audio.mjs [--profile <existing runner profile>]",
  );
  const scratch = join(repository, ".ephemeral");
  mkdirSync(scratch, { recursive: true });
  const canonicalScratch = realpathSync(scratch);
  assert.equal(
    canonicalScratch,
    join(realpathSync(repository), ".ephemeral"),
    "expected a worktree-owned .ephemeral directory",
  );
  const profile = args.length
    ? realpathSync(resolve(args[1]))
    : mkdtempSync(join(canonicalScratch, "frontend-file-audio-"));
  assert.equal(dirname(profile), canonicalScratch);
  assert.ok(basename(profile).startsWith("frontend-file-audio-"));
  if (!args.length)
    writeFileSync(join(profile, marker), marker, { flag: "wx" });
  assert.equal(readFileSync(join(profile, marker), "utf8"), marker);
  for (const label of ["A", "B"]) {
    const folder = join(profile, label);
    mkdirSync(folder, { recursive: true });
    assert.equal(realpathSync(folder), folder);
    if (!args.length) {
      writeFileSync(join(folder, "file-audio-profile"), marker, { flag: "wx" });
      writeFileSync(join(folder, "input.wav"), wav(label), { flag: "wx" });
    }
    assert.deepEqual(readFileSync(join(folder, "input.wav")), wav(label));
  }
  const rioProfile = join(profile, "rio-profile");
  if (existsSync(rioProfile))
    assert.equal(realpathSync(rioProfile), rioProfile);
  const buildDir = mkdtempSync(join(profile, "run-"));
  console.log(`File-audio evidence: ${buildDir}`);
  const rio = join(buildDir, "file-audio-rio.exe");
  build(
    "go",
    ["test", "-mod=readonly", "-c", "-o", rio, "./internal/pairing"],
    join(repository, "kiki-rio"),
    join(buildDir, "go.log"),
  );
  const artifacts = build(
    "cargo",
    [
      "test",
      "--locked",
      "-p",
      "kiki-desktop",
      "--bin",
      "kiki-desktop",
      "--no-default-features",
      "--no-run",
      "--message-format=json",
    ],
    repository,
    join(buildDir, "cargo.log"),
  );
  const frontend = artifacts
    .trim()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line))
    .find(
      ({ executable, target, profile }) =>
        executable && target?.name === "kiki-desktop" && profile?.test,
    )?.executable;
  assert.ok(frontend, "Cargo did not produce the Frontend test worker");
  const lock = join(profile, "active-run");
  mkdirSync(lock);
  try {
    const first = await run(profile, buildDir, frontend, rio, 1);
    await run(profile, buildDir, frontend, rio, 2, first);
  } finally {
    rmdirSync(lock);
  }
  console.log(
    "Protected A/B pairing, reuse, A → B → A, failed return, and cleanup passed.",
  );
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
