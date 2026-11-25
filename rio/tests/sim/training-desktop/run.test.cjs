"use strict";
const assert = require("node:assert/strict"),
  fs = require("node:fs"),
  os = require("node:os"),
  path = require("node:path"),
  { execFileSync } = require("node:child_process"),
  { test } = require("node:test");
const { repositoryRoot } = require("./support.cjs");

function endpointRefusal(closeFails) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "runner-offline-"));
  try {
    fs.writeFileSync(path.join(root, "fixture.json"), "{}");
    const script = `
      const fs=require('node:fs'),path=require('node:path'),Module=require('node:module');
      const filename=path.resolve('rio/tests/sim/training-desktop/run.cjs');
      const original=Module._load,real=require('./rio/tests/sim/training-desktop/support.cjs');
      const calls=[];const call=name=>calls.push(name);
      const fixture=path.join(process.env.OFFLINE_FIXTURE_ROOT,'fixture.json');
      const config={plan:real.fixedPlan('acceptance',5),runDir:process.env.OFFLINE_FIXTURE_ROOT,recordingsPath:fixture,manifestPath:fixture,binary:'/not-a-real-desktop',output:'offline',admission:{sourceHead:'offline',frozenManifestSHA256:'offline',configSHA256:'offline'}};
      const provider={director:{act:async()=>{call('cloud');throw Error('CLOUD_FORBIDDEN');}},assessor:{assess:async()=>{},provider:null},transcription:{append(){},commit:async()=>{}},voice:{synthesize:async()=>{call('mlx');throw Error('MLX_FORBIDDEN');}}};
      class Session{nativeInput(){}nativeRelease(){}async close(){call('session.close');}}
      class Gateway{async listen(){call('gateway.listen');throw Error('unsafe endpoint secret-sentinel');}async close(){call('gateway.close');if(process.env.OFFLINE_CLOSE_FAILS==='1')throw Error('cleanup secret-sentinel');}}
      const support={...real,loadRunConfig:()=>config,verifyRunFreeze:()=>({sourceHead:'offline'}),freezeSnapshot:()=>config.admission,claimRun:()=>({runId:'offline'}),validateRecordings:()=>({}),createNativeRunRoot:()=>process.env.OFFLINE_FIXTURE_ROOT,terminalFreezeAttestation:()=>{call('terminal.verify');return {metric:'terminalFreezeAttestation',status:'passed',afterCleanup:true};}};
      Module._load=function(request,parent,isMain){
        if(request==='./support.cjs'&&parent?.filename===filename)return support;
        if(request==='../../../src/conversation/config')return {configuredProvider:()=>provider};
        if(request==='../../../src/transport/native-source')return {selectServiceComposition:()=>({mode:'training',voiceRoute:'kiki_frontend',provider:'openai'})};
        if(request==='../../../src/conversation/session')return {ConversationSession:Session};
        if(request==='../../../src/transport/native-gateway')return {NativeGateway:Gateway};
        if(request==='../../../src/conversation/training-drill')return {LESSON:{clearance:'Offline One, cleared for takeoff.'}};
        if(request==='./trace.cjs'&&parent?.filename===filename)return {instrument:()=>({coverage:()=>({events:0})})};
        if(request==='node:child_process'&&parent?.filename===filename)return {spawn:()=>{call('desktop');throw Error('DESKTOP_FORBIDDEN');}};
        return Reflect.apply(original,this,arguments);
      };
      process.argv[2]='run';process.env.KIKI_TEST_LIVE_APPROVED='1';
      const loaded=new Module(filename,module);loaded.filename=filename;loaded.paths=module.paths;
      loaded._compile(fs.readFileSync(process.env.KIKI_OFFLINE_RUNNER_SOURCE||filename,'utf8'),filename);
      loaded.exports.main().then(()=>console.log(JSON.stringify({metric:'offlineCalls',calls}))).catch(()=>{process.exitCode=2;});
    `;
    let output;
    try {
      output = execFileSync(process.execPath, ["-e", script], {
        cwd: repositoryRoot,
        env: {
          ...process.env,
          OFFLINE_FIXTURE_ROOT: root,
          OFFLINE_CLOSE_FAILS: closeFails ? "1" : "0",
        },
        encoding: "utf8",
        timeout: 10000,
        stdio: ["ignore", "pipe", "pipe"],
      });
      assert.fail("endpoint refusal must produce a failed process exit");
    } catch (error) {
      assert.equal(error.status, 1);
      output = String(error.stdout);
    }
    assert(!output.includes("secret-sentinel"));
    const events = output
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    const calls = events.find((e) => e.metric === "offlineCalls").calls;
    assert.deepEqual(calls, [
      "gateway.listen",
      "gateway.close",
      "session.close",
      "terminal.verify",
    ]);
    const fatal = events.find((e) => e.metric === "fatal");
    assert.equal(fatal.reason, "NATIVE_ENDPOINT_STARTUP_FAILED");
    assert.equal(fatal.phase, "local_endpoint");
    assert(fatal.action.includes("canonical"));
    assert.equal(fatal.observedCases, 0);
    assert.equal(fatal.populationComplete, false);
    assert.equal(events.filter((e) => e.metric === "caseSummary").length, 0);
    assert.equal(
      events.filter((e) => e.metric === "cleanupFailure").length,
      closeFails ? 1 : 0,
    );
    assert.equal(events.at(-2).metric, "terminalFreezeAttestation");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
test("endpoint refusal precedes MLX, cloud and desktop, emits safe fatal, then tears down and verifies freeze", () =>
  endpointRefusal(false));
test("endpoint cleanup failure still closes session and emits terminal freeze evidence", () =>
  endpointRefusal(true));
