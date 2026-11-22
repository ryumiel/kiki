import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const [src, dst] = process.argv.slice(2);
if (fs.existsSync(dst)) throw Error("Expected new diagnostic source directory");
function mirror(repo, out) {
  const files = execFileSync("git", ["ls-files", "-z"], {
    cwd: repo,
    encoding: "utf8",
  })
    .split("\0")
    .filter(Boolean);
  for (const f of files) {
    const input = path.join(repo, f),
      dest = path.join(out, f);
    if (fs.statSync(input).isDirectory()) {
      if (f !== "third_party/dcs-bios") throw Error(f);
      mirror(input, dest);
      continue;
    }
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(input, dest);
  }
}
mirror(src, dst);
const file = path.join(dst, "crates/kiki-desktop/src/main.rs");
let s = fs.readFileSync(file, "utf8").replaceAll("\r\n", "\n");
function change(needle, replacement) {
  if (s.split(needle).length !== 2)
    throw Error("Expected one match: " + needle);
  s = s.replace(needle, replacement);
}
function mark(needle, label) {
  change(
    needle,
    'eprintln!("[probe] ' + label + '");\n                    ' + needle,
  );
}
mark(
  "let setup_result = fence_failed_setup(setup_result, || {",
  "enter setup fence",
);
mark("if let Err(error) = setup_result {", "setup fence returned");
change(
  "app.handle().exit(1);",
  'eprintln!("[probe] dispatch setup exit"); app.handle().exit(1); eprintln!("[probe] setup exit dispatched");',
);
mark("let native_code = app.run_return(callback);", "enter run_return");
mark(
  "let RunEvent::ExitRequested { api, code, .. } = event else {",
  "event-pump {event:?}",
);
mark(
  "let startup_failed = setup_failure_exit.lock().is_some();",
  "exit_requested before setup flag",
);
change(
  "exit_ready.store(true, Ordering::Release);\n                    app_handle.exit(code.unwrap_or(1));",
  'eprintln!("[probe] no frontend preferences; requeue exit"); exit_ready.store(true, Ordering::Release); app_handle.exit(code.unwrap_or(1)); eprintln!("[probe] requeued exit");',
);
fs.writeFileSync(file, s);
