$ErrorActionPreference='Stop'
$src="$env:GITHUB_WORKSPACE/candidate-status-src"
$base=$env:GITHUB_WORKSPACE
if ((git -C $base rev-parse HEAD) -ne '575b7e78e8e2eda93eb7e2e5b91dc8bae0f78b4d') {throw 'Unexpected fixture checkout'}
Set-Location $src
$env:PATH="$env:USERPROFILE/.cargo/bin;D:/actions-runner/_work/_tool/kiki-trial-llvm-23.1.2;$env:VSINSTALLDIR/Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin;$src/third_party/vosk-win64-0.3.45;$env:PATH"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER='lld-link'
$env:CARGO_TARGET_DIR="$src/target/shared"
$env:CARGO_PROFILE_TEST_DEBUG='1'
$env:CARGO_PROFILE_DEV_DEBUG='1'
$env:CARGO_INCREMENTAL='0'
$env:VOSK_LIB_DIR="$src/third_party/vosk-win64-0.3.45"
$env:KIKI_DATA_DIR=Join-Path $env:TEMP ('status-check-'+[Guid]::NewGuid())
New-Item -ItemType Directory $env:KIKI_DATA_DIR | Out-Null
$path=(Resolve-Path crates/kiki-desktop/src/main.rs).Path
if ((git rev-parse HEAD) -ne '1f164ca0512782c8274161ddae9f91bc12210d09' -or (git status --porcelain -- crates/kiki-desktop/src/main.rs)) {throw 'Expected clean candidate source'}
$original=[IO.File]::ReadAllBytes($path)
try {
  $code=[IO.File]::ReadAllText($path)
  $scenarios='for scenario in ["session-end", "incomplete", "failed", "tray"]'
  if(!$code.Contains($scenarios)){throw 'Expected parent scenario list'}
  [IO.File]::WriteAllText($path,$code.Replace($scenarios,'for scenario in ["failed"]'))
  cargo test --locked -p kiki-desktop --bin kiki-desktop tests::lifecycle::actual_lifecycle_faults_retain_custody -- --exact --nocapture > "$src/target/status-failed-only.log" 2>&1
  $rc=$LASTEXITCODE
  Get-Content "$src/target/status-failed-only.log" | Select-String 'status retained|retirement confirmed|failed status retained|panicked at|test result:|missing user-facing' | ForEach-Object Line
} finally {[IO.File]::WriteAllBytes($path,$original)}
exit $rc
