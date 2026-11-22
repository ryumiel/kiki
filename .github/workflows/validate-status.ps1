$ErrorActionPreference='Stop'
$src="$env:GITHUB_WORKSPACE/candidate-status-src"
$base=$env:GITHUB_WORKSPACE
if ((git -C $base rev-parse HEAD) -ne '575b7e78e8e2eda93eb7e2e5b91dc8bae0f78b4d') {throw 'Unexpected fixture checkout'}
Set-Location $src
foreach ($f in (git lfs ls-files --name-only)) {
  if (!$f) {continue}
  Copy-Item -LiteralPath "$base/$f" -Destination "$src/$f" -Force
}
git -c protocol.file.allow=always -c "submodule.third_party/dcs-bios.url=$base/third_party/dcs-bios" submodule update --init third_party/dcs-bios
if ($LASTEXITCODE) {exit $LASTEXITCODE}
$env:PATH="$env:USERPROFILE/.cargo/bin;D:/actions-runner/_work/_tool/kiki-trial-llvm-23.1.2;$env:VSINSTALLDIR/Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin;$src/third_party/vosk-win64-0.3.45;$env:PATH"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER='lld-link'
$env:CARGO_TARGET_DIR="$src/target/shared"
$env:CARGO_PROFILE_TEST_DEBUG='1'
$env:CARGO_PROFILE_DEV_DEBUG='1'
$env:CARGO_INCREMENTAL='0'
$env:VOSK_LIB_DIR="$src/third_party/vosk-win64-0.3.45"
$env:KIKI_DATA_DIR=Join-Path $env:TEMP ('status-check-'+[Guid]::NewGuid())
New-Item -ItemType Directory $env:KIKI_DATA_DIR | Out-Null
cargo test --locked -p kiki-desktop --bin kiki-desktop --no-run > "$env:RUNNER_TEMP/status-build.log" 2>&1
if ($LASTEXITCODE) {Get-Content "$env:RUNNER_TEMP/status-build.log" -Tail 30; exit 1}
$exe=@(Get-ChildItem "$env:CARGO_TARGET_DIR/debug/deps/kiki_desktop-*.exe")
if($exe.Count -ne 1){throw "Unexpected harness inventory"}
$log="$src/target/status-parent.log"
& $exe[0].FullName --exact tests::lifecycle::actual_lifecycle_faults_retain_custody --nocapture > $log 2>&1
$code=$LASTEXITCODE
Get-Content $log | Select-String 'status retained|retirement confirmed|failed status retained|tray|panicked at|test result:|left == right|missing user-facing' | ForEach-Object Line
Write-Output "Full lifecycle parent exit=$code"
exit $code
