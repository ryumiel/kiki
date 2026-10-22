"use strict";
const assert = require("node:assert/strict"),
  { EventEmitter, getEventListeners } = require("node:events");
const { instrument, exact } = require("./trace.cjs");
async function test() {
  const output = [],
    order = [],
    sentinel = {},
    boom = Error("same original exception"),
    controller = new AbortController();
  let current = { id: "case1" },
    resolveRequest,
    _rejectRequest,
    originalPromise,
    callbackSeen,
    source = 0;
  const sock = new EventEmitter();
  sock.readyState = 1;
  sock.send = function (...args) {
    assert.equal(this, sock);
    callbackSeen = args[1];
    order.push("socket");
    return sentinel;
  };
  const conn = { alive: true, ready: true, socket: sock };
  const backend = {
    active: conn,
    textRequest: null,
    connect() {
      return Promise.resolve();
    },
    disconnect() {
      this.active = null;
      return Promise.resolve();
    },
    updateContext(c) {
      assert.equal(this, backend);
      this.send(conn, {
        type: "conversation.item.create",
        item: {
          type: "message",
          role: "system",
          content: [{ type: "input_text", text: JSON.stringify(c) }],
        },
      });
      return sentinel;
    },
    send(c, p) {
      assert.equal(this, backend);
      const cb = () => {};
      this.originalCallback = cb;
      return c.socket.send(JSON.stringify(p), cb);
    },
    requestText(text, _signal, _tool, _options) {
      assert.equal(this, backend);
      if (this.textRequest) return Promise.reject(boom);
      originalPromise = new Promise((r, j) => {
        resolveRequest = r;
        _rejectRequest = j;
      });
      this.textRequest = {
        connection: conn,
        response: null,
        timing: { requestId: `source${++source}`, outcome: "failure" },
      };
      this.send(conn, {
        type: "response.create",
        response: {
          conversation: "none",
          input: [
            {
              type: "message",
              role: "user",
              content: [{ type: "input_text", text }],
            },
          ],
        },
      });
      return originalPromise;
    },
    event(c, e) {
      assert.equal(this, backend);
      if (c !== conn) return sentinel;
      if (e.type === "response.created") {
        if (e.response.id === "throw") throw boom;
        this.textRequest.response = e.response.id;
      }
      return sentinel;
    },
    receive() {
      return sentinel;
    },
    fail(c) {
      assert.equal(this, backend);
      c.alive = false;
      return sentinel;
    },
    logTextTiming() {
      return sentinel;
    },
  };
  const director = {
    provider: backend,
    observe(c) {
      assert.equal(this, director);
      return backend.updateContext({ channel: null, state: JSON.stringify(c) });
    },
  };
  let cancelCalls = 0,
    cancelThrow = false,
    abortEvents = 0;
  const jobController = new AbortController(),
    jobResult = Promise.resolve(null),
    firstPhrase = Promise.resolve(sentinel),
    job = {
      controller: jobController,
      audio: {
        firstPhrase,
        cancel() {
          assert.equal(this, job.audio);
          cancelCalls++;
          if (cancelThrow) throw boom;
          return sentinel;
        },
      },
      result: jobResult,
      settled: true,
    };
  jobController.signal.addEventListener("abort", () => {
    abortEvents++;
  });
  const host = {
    candidateTiming() {
      return sentinel;
    },
    direct() {
      return job;
    },
  };
  const trace = instrument(
    director,
    (e) => output.push(e),
    () => current,
    host,
  );
  const abortListeners = getEventListeners(controller.signal, "abort").length;
  assert.equal(
    director.observe({
      phase: "turn",
      scene: { stage: "readback", pending: null },
    }),
    sentinel,
  );
  assert.equal(callbackSeen, backend.originalCallback);
  assert.deepEqual(order, ["socket"]);
  assert.equal(sock.listenerCount("close"), 0);
  const opts = { isolated: true, onArguments() {} };
  const promise = backend.requestText(
    '{"phase":"speculative","provisionalTranscript":{"text":"safe words","unclear":false}}',
    controller.signal,
    "radio_scene",
    opts,
  );
  assert.equal(promise, originalPromise);
  assert.equal(
    getEventListeners(controller.signal, "abort").length,
    abortListeners,
  );
  assert.equal(callbackSeen, backend.originalCallback);
  const pendingSource = backend.textRequest.timing.requestId;
  const busy = backend.requestText(
    "{}",
    controller.signal,
    "radio_scene",
    opts,
  );
  await assert.rejects(busy, (e) => e === boom);
  const busyReturn = output
    .filter((e) => e.kind === "requestTextReturned")
    .at(-1);
  assert.equal(busyReturn.sourceRequestId, null);
  const stale = { alive: false, ready: false };
  assert.equal(
    backend.event(stale, {
      type: "response.created",
      response: { id: "stale" },
    }),
    sentinel,
  );
  assert.equal(
    output.filter((e) => e.kind === "providerEvent").at(-1).localRequestId,
    null,
  );
  assert.throws(
    () =>
      backend.event(conn, {
        type: "response.created",
        response: { id: "throw" },
      }),
    (e) => e === boom,
  );
  assert.equal(
    output.filter((e) => e.kind === "providerEvent").at(-1).localRequestId,
    null,
  );
  assert.equal(
    backend.event(conn, {
      type: "response.created",
      response: { id: "resp1" },
    }),
    sentinel,
  );
  assert.equal(
    output.filter((e) => e.kind === "providerEvent").at(-1).localRequestId,
    "dr1",
  );
  current = { id: "case2" };
  resolveRequest("same result");
  assert.equal(await promise, "same result");
  await Promise.resolve();
  const settled = output.find(
    (e) => e.kind === "requestTextSettled" && e.localRequestId === "dr1",
  );
  assert.equal(settled.caseId, "case1");
  assert.equal(settled.signalAborted, false);
  controller.abort();
  assert.equal(settled.signalAborted, false);
  backend.logTextTiming(backend.textRequest, "success");
  assert.equal(
    output.find((e) => e.kind === "sourceTextTerminal").sourceRequestId,
    pendingSource,
  );
  backend.textRequest = null;
  backend.event(conn, { type: "response.done", response: { id: "resp1" } });
  assert.equal(
    output.filter((e) => e.kind === "providerEvent").at(-1).localRequestId,
    "dr1",
  );
  assert.equal(sock.emit("close", 1000), false);
  assert.equal(
    output.filter((e) => e.kind === "socketEventObserved").at(-1).closeCode,
    1000,
  );
  assert.equal(
    host.candidateTiming(
      {
        identity: { operationId: "op", utteranceId: 1, authorityEpoch: 1 },
        speculation: {
          text: "safe",
          settled: true,
          controller: { signal: controller.signal },
        },
      },
      "discard",
      "replaced",
    ),
    sentinel,
  );
  const secret = "SENTINEL_DO_NOT_LOG";
  for (const x of [
    { authorization: secret },
    { headers: { x: secret } },
    { protocols: [`openai-insecure-api-key.${secret}`] },
    { state: `{"access_token":"${secret}"}` },
    { state: `  {"Headers":{"Authorization":"${secret}"}}` },
    { pcm: Buffer.from(secret) },
    { text: `Bearer ${secret}` },
  ])
    assert.equal(exact(x).exact, false);
  const circular = {};
  circular.self = circular;
  assert.equal(exact(circular).exact, false);
  assert.equal(exact({ text: "x".repeat(17000) }).exact, false);
  director.observe({ authorization: secret });
  assert(!JSON.stringify(output).includes(secret));
  const throwing = {
    provider: {
      updateContext() {
        return sentinel;
      },
      requestText() {
        throw boom;
      },
    },
  };
  throwing.observe = function (c) {
    return this.provider.updateContext(c);
  };
  instrument(throwing, () => {
    throw Error("sink");
  });
  assert.equal(throwing.observe({ safe: true }), sentinel);
  assert.throws(
    () =>
      throwing.provider.requestText(
        "{}",
        controller.signal,
        "radio_scene",
        opts,
      ),
    (e) => e === boom,
  );
  const jobListeners = getEventListeners(jobController.signal, "abort").length;
  assert.equal(
    host.direct(
      { identity: { operationId: "op", utteranceId: 1, authorityEpoch: 1 } },
      "words",
      false,
      true,
    ),
    job,
  );
  assert.equal(job.result, jobResult);
  assert.equal(job.audio.firstPhrase, firstPhrase);
  assert.equal(
    getEventListeners(jobController.signal, "abort").length,
    jobListeners,
  );
  assert.equal(job.audio.cancel(), sentinel);
  cancelThrow = true;
  assert.throws(
    () => job.audio.cancel(),
    (e) => e === boom,
  );
  assert.equal(cancelCalls, 2);
  const jobRequest = backend.requestText(
    "{}",
    jobController.signal,
    "radio_scene",
    opts,
  );
  assert.equal(
    output.filter((e) => e.kind === "requestTextCall").at(-1).jobId,
    "dj1",
  );
  resolveRequest("job done");
  await jobRequest;
  await Promise.resolve();
  job.controller.abort(sentinel);
  assert.equal(jobController.signal.reason, sentinel);
  assert.equal(abortEvents, 1);
  assert.equal(jobController.signal.aborted, true);
  assert.equal(output.find((e) => e.kind === "jobAbortReturned").settled, true);
  assert.equal(
    output.find((e) => e.kind === "jobAudioCancelCall").controllerAborted,
    false,
  );
  assert.equal(exact({ text: "v".repeat(24001) }).exact, false);
  assert.equal(require("./trace.cjs").safeId("x".repeat(129)), null);
  let boundedEvents = 0;
  const bounded = {
    provider: {
      updateContext() {
        return sentinel;
      },
    },
    observe(x) {
      return this.provider.updateContext(x);
    },
  };
  const boundedTrace = instrument(bounded, () => {
    boundedEvents++;
  });
  for (let i = 0; i < 13000; i++)
    assert.equal(bounded.observe({ safe: true }), sentinel);
  assert.equal(boundedTrace.coverage().gap, true);
  assert(boundedEvents <= 50001);
  assert.equal(trace.coverage().gap, false);
  assert.equal(trace.coverage().successfulWriteCallbacksObserved, false);
  console.log(
    JSON.stringify({
      tests: "pass",
      promiseIdentity: true,
      callbackIdentity: true,
      argumentThisAndThrowForwarding: true,
      noAddedListeners: true,
      stableLateResponseIdentity: true,
      busyRequestNotRebound: true,
      secretRedaction: true,
      sinkErrorContained: true,
    }),
  );
}
require("node:test")(
  "Director tracing preserves forwarding, privacy and identity",
  test,
);
