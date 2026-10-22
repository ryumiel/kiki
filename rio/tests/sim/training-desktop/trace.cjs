"use strict";
// Private harness diagnostics, not a wire/contract schema. No listeners are added.
// Method this/arguments/return/throw (including Promise identity) are preserved.
// Exact safe observe/updateContext/request payloads are distinct from send attempts,
// socket.send dispatches and server events. A send return is NOT a write/receipt ack.
// Socket first-open and successful write callbacks are NOT observed: no callback
// replacement or constructor/header/protocol interception is used.
const crypto = require("node:crypto");
const denied = new Set([
  "authorization",
  "auth",
  "access_token",
  "refresh_token",
  "token",
  "client_secret",
  "api_key",
  "headers",
  "protocols",
  "url",
  "pcm",
  "audio",
  "delta",
  "socket",
]);
function exact(value, max = 24000) {
  let nodes = 0;
  const visit = (x, depth) => {
    if (++nodes > 3000 || depth > 18) throw Error("shape");
    if (typeof x === "string") {
      if (
        x.length > 16000 ||
        [
          "Bearer ",
          "openai-insecure-api-key.",
          "sk-",
          '"access_token"',
          '"refresh_token"',
          '"client_secret"',
          '"authorization"',
          '"pcm"',
          '"audio"',
        ].some((s) => x.includes(s))
      )
        throw Error("sensitive");
      const candidate = x.trimStart();
      if (["{", "[", '"'].some((c) => candidate.startsWith(c))) {
        let decoded;
        try {
          decoded = JSON.parse(candidate);
        } catch {}
        if (decoded !== undefined && decoded !== x) visit(decoded, depth + 1);
      }
      return;
    }
    if (x === null || ["number", "boolean", "undefined"].includes(typeof x))
      return;
    if (typeof x !== "object" || Buffer.isBuffer(x)) throw Error("shape");
    for (const [k, v] of Object.entries(x)) {
      if (denied.has(k.toLowerCase())) throw Error("sensitive");
      visit(v, depth + 1);
    }
  };
  try {
    visit(value, 0);
    const text = JSON.stringify(value);
    if (typeof text !== "string" || Buffer.byteLength(text) > max)
      return { exact: false, reason: "capacity" };
    return {
      exact: true,
      text,
      sha256: crypto.createHash("sha256").update(text).digest("hex"),
      bytes: Buffer.byteLength(text),
    };
  } catch {
    return { exact: false, reason: "sensitive_or_unsupported_shape" };
  }
}
const safeId = (x) =>
  typeof x === "string" &&
  x.length <= 128 &&
  [...x].every((c) =>
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.-".includes(
      c,
    ),
  )
    ? x
    : null;
function instrument(director, emit, getCase = () => null, host = null) {
  const backend = director.provider;
  if (!backend) throw Error("EXPECTED_DIRECTOR_BACKEND");
  let seq = 0,
    connections = 0,
    requests = 0,
    observations = 0,
    packets = 0,
    jobs = 0,
    activeObserve = null,
    activeRequest = null,
    activePacket = null,
    events = 0,
    gap = false,
    sinkFailures = 0,
    captureOmissions = 0;
  const jobIds = new WeakMap(),
    signalJobs = new WeakMap(),
    connIds = new WeakMap(),
    socketSeen = new WeakSet(),
    requestBySource = new Map(),
    responseRequests = new Map();
  const caseId = () => {
    try {
      return safeId(getCase()?.id ?? getCase());
    } catch {
      return null;
    }
  };
  const omitted = (x, depth = 0) =>
    !!x &&
    typeof x === "object" &&
    depth < 8 &&
    (x.exact === false || Object.values(x).some((v) => omitted(v, depth + 1)));
  const record = (x) => {
    try {
      if (omitted(x)) captureOmissions++;
      if (++events > 50000) {
        if (!gap) {
          gap = true;
          emit({ metric: "directorTraceGap", reason: "event_capacity" });
        }
        return;
      }
      emit({ metric: "directorTrace", sequence: ++seq, ...x });
    } catch {
      sinkFailures++;
    }
  };
  const cid = (c) => {
    if (!c || typeof c !== "object") return null;
    if (!connIds.has(c)) connIds.set(c, `dc${++connections}`);
    return connIds.get(c);
  };
  const pending = (connection) => {
    const p = backend.textRequest;
    return p && p.connection === connection
      ? {
          sourceRequestId: safeId(p.timing?.requestId),
          localRequestId:
            requestBySource.get(p.timing?.requestId) ?? activeRequest,
          responseId: safeId(p.response),
          outcome: ["success", "failure", "cancelled", "timeout"].includes(
            p.timing?.outcome,
          )
            ? p.timing.outcome
            : null,
        }
      : {};
  };
  function wrap(target, key, before, after) {
    const original = target[key];
    if (typeof original !== "function") return;
    target[key] = function (...args) {
      let state;
      try {
        state = before?.call(this, args);
      } catch {}
      try {
        const result = Reflect.apply(original, this, args);
        try {
          after?.call(this, args, result, null, state);
        } catch {}
        return result;
      } catch (error) {
        try {
          after?.call(this, args, undefined, error, state);
        } catch {}
        throw error;
      }
    };
  }
  function watchPromise(result, done) {
    if (result && typeof result.then === "function")
      try {
        result.then(
          () => {
            try {
              done("fulfilled");
            } catch {}
          },
          () => {
            try {
              done("rejected");
            } catch {}
          },
        );
      } catch {}
  }
  function outbound(payload) {
    if (!payload || typeof payload !== "object") return null;
    if (
      payload.type === "conversation.item.create" &&
      payload.item?.role === "system"
    )
      return { type: payload.type, item: exact(payload.item, 12000) };
    if (payload.type === "response.create")
      return { type: payload.type, response: exact(payload.response, 22000) };
    if (payload.type === "response.cancel")
      return {
        type: payload.type,
        responseId: safeId(payload.response_id),
        eventId: safeId(payload.event_id),
      };
    if (payload.type === "session.update")
      return { type: payload.type, configuration: "omitted" };
    return null;
  }
  function socket(c) {
    const s = c?.socket;
    if (!s || socketSeen.has(s)) return;
    socketSeen.add(s);
    const connectionId = cid(c);
    record({
      kind: "socketFirstObserved",
      connectionId,
      readyState: s.readyState,
      initialOpenNotObserved: true,
    });
    wrap(
      s,
      "send",
      (args) => {
        let p;
        try {
          p = JSON.parse(typeof args[0] === "string" ? args[0] : "");
        } catch {}
        const view = outbound(p);
        const state = { packetId: activePacket, view };
        if (view)
          record({
            kind: "socketSendDispatch",
            connectionId,
            packetId: activePacket,
            localRequestId: activeRequest,
            observeId: activeObserve,
            payload: view,
          });
        return state;
      },
      (_args, _result, error, state) => {
        if (state?.view)
          record({
            kind: error ? "socketSendThrow" : "socketSendReturned",
            connectionId,
            packetId: state.packetId,
            writeCompletionObserved: false,
            serverReceiptObserved: false,
          });
      },
    );
    wrap(
      s,
      "emit",
      (args) => {
        const type = args[0];
        return ["open", "close", "error"].includes(type) ? type : null;
      },
      (args, _result, _error, type) => {
        if (type)
          record({
            kind: "socketEventObserved",
            connectionId,
            event: type,
            closeCode:
              type === "close" && Number.isInteger(args[1]) ? args[1] : null,
          });
      },
    );
  }
  wrap(
    director,
    "observe",
    (args) => {
      const previous = activeObserve,
        id = `do${++observations}`;
      activeObserve = id;
      const state = { previous, id, caseId: caseId() };
      record({
        kind: "observeCall",
        observeId: id,
        caseId: state.caseId,
        payload: exact(args[0]),
      });
      return state;
    },
    (_args, _result, error, s) => {
      record({
        kind: error ? "observeThrow" : "observeReturned",
        observeId: s?.id,
        caseId: s?.caseId,
      });
      activeObserve = s?.previous ?? null;
    },
  );
  wrap(
    backend,
    "updateContext",
    (args) => {
      const id = activeObserve;
      record({
        kind: "updateContextCall",
        observeId: id,
        connectionId: cid(backend.active),
        payload: exact(args[0], 16000),
      });
      return id;
    },
    (_args, _result, error, id) =>
      record({
        kind: error ? "updateContextThrow" : "updateContextReturned",
        observeId: id,
      }),
  );
  wrap(
    backend,
    "requestText",
    (args) => {
      const id = `dr${++requests}`,
        previous = activeRequest;
      activeRequest = id;
      let parsed;
      try {
        parsed = JSON.parse(args[0]);
      } catch {}
      const state = {
        id,
        previous,
        caseId: caseId(),
        connectionId: cid(backend.active),
        connection: backend.active,
        priorPending: backend.textRequest,
        signal: args[1],
      };
      record({
        kind: "requestTextCall",
        localRequestId: id,
        jobId: signalJobs.get(args[1]) ?? null,
        caseId: state.caseId,
        connectionId: state.connectionId,
        input: exact(parsed, 18000),
        serializedInput:
          typeof args[0] === "string" && exact(parsed, 18000).exact
            ? {
                text: args[0],
                sha256: crypto
                  .createHash("sha256")
                  .update(args[0])
                  .digest("hex"),
              }
            : null,
        tool: safeId(args[2]),
        options: {
          isolated: args[3]?.isolated === true,
          onArguments: typeof args[3]?.onArguments === "function",
        },
        signalAborted: args[1]?.aborted === true,
      });
      return state;
    },
    (_args, result, error, s) => {
      const owned =
        backend.textRequest &&
        backend.textRequest !== s?.priorPending &&
        backend.textRequest.connection === s?.connection;
      const source = owned
        ? safeId(backend.textRequest.timing?.requestId)
        : null;
      if (source && requestBySource.size < 512)
        requestBySource.set(source, s.id);
      record({
        kind: error ? "requestTextThrow" : "requestTextReturned",
        localRequestId: s?.id,
        sourceRequestId: source,
        connectionId: s?.connectionId,
      });
      watchPromise(result, (status) =>
        record({
          kind: "requestTextSettled",
          localRequestId: s?.id,
          caseId: s?.caseId,
          connectionId: s?.connectionId,
          status,
          signalAborted: s?.signal?.aborted === true,
        }),
      );
      activeRequest = s?.previous ?? null;
    },
  );
  wrap(
    backend,
    "send",
    (args) => {
      const c = args[0];
      socket(c);
      const previous = activePacket;
      activePacket = `dp${++packets}`;
      const state = {
        previous,
        id: activePacket,
        connectionId: cid(c),
        view: outbound(args[1]),
      };
      if (state.view)
        record({
          kind: "providerSendAttempt",
          connectionId: state.connectionId,
          packetId: state.id,
          localRequestId: activeRequest,
          observeId: activeObserve,
          payload: state.view,
        });
      return state;
    },
    (_args, _result, error, s) => {
      if (s?.view)
        record({
          kind: error ? "providerSendThrow" : "providerSendReturned",
          connectionId: s.connectionId,
          packetId: s.id,
        });
      activePacket = s?.previous ?? null;
    },
  );
  wrap(
    backend,
    "receive",
    (args) => {
      let e;
      try {
        e = JSON.parse(args[1].toString());
      } catch {}
      return {
        connectionId: cid(args[0]),
        type: safeId(e?.type),
        eventId: safeId(e?.event_id),
        responseId: safeId(e?.response?.id ?? e?.response_id),
        itemId: safeId(e?.item?.id),
        errorCode: safeId(e?.error?.code),
        readyBefore: args[0]?.ready === true,
      };
    },
    (args, _result, error, s) => {
      if (
        s &&
        [
          "session.updated",
          "error",
          "response.created",
          "response.done",
          "conversation.item.created",
        ].includes(s.type)
      )
        record({
          kind: "receiveFrameHandled",
          ...s,
          localRequestId: s.responseId
            ? (responseRequests.get(`${s.connectionId}:${s.responseId}`) ??
              null)
            : null,
          readyAfter: args[0]?.ready === true,
          originalThrew: !!error,
        });
    },
  );
  wrap(
    backend,
    "event",
    (args) => {
      const e = args[1],
        c = args[0],
        id = safeId(e?.response?.id ?? e?.response_id),
        p = pending(c);
      return {
        connectionId: cid(c),
        type: safeId(e?.type),
        responseId: id,
        pending: p,
        readyBefore: c?.ready === true,
        eventId: safeId(e?.event_id),
        itemId: safeId(e?.item?.id),
      };
    },
    (args, _result, error, s) => {
      if (!s) return;
      const allowed = [
        "session.created",
        "session.updated",
        "conversation.item.created",
        "response.created",
        "response.done",
        "error",
      ];
      if (!allowed.includes(s.type)) return;
      if (
        s.type === "response.created" &&
        s.responseId &&
        s.pending.localRequestId &&
        !error &&
        backend.textRequest?.connection === args[0] &&
        backend.textRequest?.response === s.responseId &&
        responseRequests.size < 512
      )
        responseRequests.set(
          `${s.connectionId}:${s.responseId}`,
          s.pending.localRequestId,
        );
      record({
        kind: "providerEvent",
        ...s,
        localRequestId: s.responseId
          ? (responseRequests.get(`${s.connectionId}:${s.responseId}`) ?? null)
          : null,
        readyAfter: args[0]?.ready === true,
        originalThrew: !!error,
      });
    },
  );
  wrap(
    backend,
    "fail",
    (args) => {
      const c = args[0];
      const state = {
        connectionId: cid(c),
        aliveBefore: c?.alive === true,
        readyBefore: c?.ready === true,
        ...pending(c),
      };
      record({ kind: "providerFailCall", ...state });
      return state;
    },
    (args, _result, error, s) =>
      record({
        kind: "providerFailReturned",
        ...s,
        aliveAfter: args[0]?.alive === true,
        readyAfter: args[0]?.ready === true,
        originalThrew: !!error,
      }),
  );
  for (const method of ["connect", "disconnect"])
    wrap(
      backend,
      method,
      () => {
        const c = cid(backend.active);
        record({ kind: `${method}Call`, connectionId: c });
        return { connectionId: c };
      },
      (_args, result, error, s) => {
        const c = cid(backend.active) ?? s.connectionId;
        record({
          kind: method + (error ? "Throw" : "Returned"),
          connectionId: c,
        });
        watchPromise(result, (status) =>
          record({
            kind: `${method}Settled`,
            entryConnectionId: c,
            settlementActiveConnectionId: cid(backend.active),
            status,
          }),
        );
      },
    );
  if (typeof backend.logTextTiming === "function")
    wrap(backend, "logTextTiming", (args) => {
      const p = args[0];
      record({
        kind: "sourceTextTerminal",
        connectionId: cid(p?.connection),
        localRequestId:
          requestBySource.get(p?.timing?.requestId) ?? activeRequest,
        sourceRequestId: safeId(p?.timing?.requestId),
        responseId: safeId(p?.response),
        outcome: ["success", "failure", "cancelled", "timeout"].includes(
          args[1],
        )
          ? args[1]
          : null,
      });
    });
  if (host)
    wrap(
      host,
      "direct",
      (args) => ({
        caseId: caseId(),
        identity: exact(args[0]?.identity, 1000),
        speculative: args[3] === true,
      }),
      (args, job, error, state) => {
        if (error || !job || typeof job !== "object") return;
        const jobId = `dj${++jobs}`;
        jobIds.set(job, jobId);
        if (job.controller?.signal)
          signalJobs.set(job.controller.signal, jobId);
        record({
          kind: "jobCreated",
          jobId,
          ...state,
          text: exact({ text: args[1] }, 6000),
        });
        if (job.audio)
          wrap(
            job.audio,
            "cancel",
            () => {
              record({
                kind: "jobAudioCancelCall",
                jobId,
                settled: job.settled === true,
                controllerAborted: job.controller?.signal?.aborted === true,
              });
            },
            (_a, _r, e) =>
              record({
                kind: "jobAudioCancelReturned",
                jobId,
                settled: job.settled === true,
                controllerAborted: job.controller?.signal?.aborted === true,
                originalThrew: !!e,
              }),
          );
        if (job.controller)
          wrap(
            job.controller,
            "abort",
            () => {
              record({
                kind: "jobAbortCall",
                jobId,
                settled: job.settled === true,
                signalAborted: job.controller.signal.aborted,
              });
            },
            (_a, _r, e) =>
              record({
                kind: "jobAbortReturned",
                jobId,
                settled: job.settled === true,
                signalAborted: job.controller.signal.aborted,
                originalThrew: !!e,
              }),
          );
        watchPromise(job.result, (status) =>
          record({
            kind: "jobResultSettled",
            jobId,
            status,
            settled: job.settled === true,
            signalAborted: job.controller?.signal?.aborted === true,
          }),
        );
      },
    );
  if (host)
    wrap(host, "candidateTiming", (args) => {
      const turn = args[0],
        job = turn?.speculation;
      record({
        kind: "candidateLifecycle",
        caseId: caseId(),
        identity: exact(turn?.identity, 1000),
        jobId: job ? (jobIds.get(job) ?? null) : null,
        event: safeId(args[1]),
        reason: safeId(args[2]),
        extra: exact(args[3] ?? {}, 4000),
        released: turn?.released === true,
        finalResolved: turn?.finalResolved === true,
        candidate: job
          ? {
              settled: job.settled === true,
              armed: job.armed === true,
              admitted: job.admitted === true,
              controllerAborted: job.controller?.signal?.aborted === true,
              text: exact({ text: job.text }, 6000),
            }
          : null,
      });
    });
  return {
    recordCandidate: (...args) =>
      record({ kind: "candidateLifecycle", args: exact(args, 12000) }),
    coverage: () => ({
      events,
      gap,
      sinkFailures,
      captureOmissions,
      connections,
      requests,
      observations,
      socketFirstOpenObserved: false,
      successfulWriteCallbacksObserved: false,
    }),
  };
}
module.exports = { instrument, exact, safeId };
