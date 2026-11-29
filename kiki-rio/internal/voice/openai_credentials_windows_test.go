package voice

import (
	"context"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"
	"unsafe"
)

// Record fixed stages in the synthetic fixture directory. Diagnostics errors
// must not change the inspection result.
const windowsTraceSetup = `
$testWatch = [Diagnostics.Stopwatch]::StartNew()
function Test-Mark([string] $stage) {
  try {
    [IO.File]::AppendAllText($env:KIKI_RIO_AUTH_FILE + '.stages', $stage + '=' + $testWatch.ElapsedMilliseconds + [Environment]::NewLine)
  } catch {}
}
Test-Mark 'script-entered'
`

func traceWindowsInspection(t *testing.T, script string) string {
	t.Helper()
	steps := []struct{ anchor, before, after string }{
		{"try {\n  Add-Type", windowsTraceSetup, ""},
		{"  Add-Type -TypeDefinition", "Test-Mark 'before-add-type'\n", ""},
		{"  $path = $env:KIKI_RIO_AUTH_FILE", "Test-Mark 'add-type-complete'\n", ""},
		{"  $currentSid = ", "Test-Mark 'volume-accepted'\n", ""},
		{"      $handle = [RioPrivateFile]::Open($parent, $true)", "Test-Mark 'ancestor-open'\n", ""},
		{"      Assert-PrivateAcl $handle $false", "Test-Mark 'ancestor-acl'\n", "\nTest-Mark 'ancestor-accepted'"},
		{"    $handle = [RioPrivateFile]::Open($path, $false)", "Test-Mark 'leaf-open'\n", ""},
		{"    Assert-PrivateAcl $handle $true", "Test-Mark 'leaf-acl'\n", "\nTest-Mark 'leaf-accepted'"},
		{"    $stream = [IO.FileStream]::new($handle, [IO.FileAccess]::Read)", "", "\nTest-Mark 'stream-ready'"},
		{"    [Console]::Write($token)", "Test-Mark 'source-accepted'\n", ""},
	}
	for _, step := range steps {
		if strings.Count(script, step.anchor) != 1 {
			t.Fatal("synthetic inspection trace anchor changed")
		}
		script = strings.Replace(script, step.anchor, step.before+step.anchor+step.after, 1)
	}
	return script
}

type windowsInspectionTrace struct {
	path      string
	started   time.Time
	processMS atomic.Int64
}

func (trace *windowsInspectionTrace) watch(ctx context.Context) func() {
	ctx, cancel := context.WithCancel(ctx)
	trace.started = time.Now()
	trace.processMS.Store(-1)
	go func() {
		ticker := time.NewTicker(50 * time.Millisecond)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				if hasWindowsPowerShellChild() {
					trace.processMS.Store(time.Since(trace.started).Milliseconds())
					return
				}
			}
		}
	}()
	return cancel
}

// A snapshot can miss a short-lived process. The script trace independently
// proves that the helper ran if the first stage is present.
func hasWindowsPowerShellChild() bool {
	snapshot, err := syscall.CreateToolhelp32Snapshot(syscall.TH32CS_SNAPPROCESS, 0)
	if err != nil {
		return false
	}
	defer syscall.CloseHandle(snapshot)
	var entry syscall.ProcessEntry32
	entry.Size = uint32(unsafe.Sizeof(entry))
	for err := syscall.Process32First(snapshot, &entry); err == nil; err = syscall.Process32Next(snapshot, &entry) {
		if entry.ParentProcessID == uint32(os.Getpid()) && strings.EqualFold(syscall.UTF16ToString(entry.ExeFile[:]), "powershell.exe") {
			return true
		}
	}
	return false
}

func (trace *windowsInspectionTrace) report(t *testing.T, ctx context.Context) {
	t.Helper()
	t.Log("synthetic inspection " + trace.summary(ctx))
}

func (trace *windowsInspectionTrace) summary(ctx context.Context) string {
	const maxTraceBytes = 4096
	var data []byte
	state := "unavailable"
	if file, err := os.Open(trace.path + ".stages"); err == nil {
		data, err = io.ReadAll(io.LimitReader(file, maxTraceBytes+1))
		_ = file.Close()
		switch {
		case err != nil:
			data = nil
		case len(data) > maxTraceBytes:
			state = "oversized"
			data = nil
		default:
			state = "recorded"
		}
	}
	var stages []string
	for _, field := range strings.Fields(string(data)) {
		stage, millis, ok := strings.Cut(field, "=")
		if !ok {
			continue
		}
		switch stage {
		case "script-entered", "before-add-type", "add-type-complete", "volume-accepted",
			"ancestor-open", "ancestor-acl", "ancestor-accepted", "leaf-open", "leaf-acl",
			"leaf-accepted", "stream-ready", "held-marker", "source-accepted":
			if elapsed, err := strconv.ParseUint(millis, 10, 32); err == nil {
				stages = append(stages, stage+"="+strconv.FormatUint(elapsed, 10))
			}
		}
	}
	return fmt.Sprintf("elapsed_ms=%d powershell_observed_ms=%d (-1 unobserved) context=%v trace=%s stages_ms=%v",
		time.Since(trace.started).Milliseconds(), trace.processMS.Load(), ctx.Err(), state, stages)
}

const windowsNativeInspectionTimeout = 20 * time.Second

const (
	windowsNativeRead uint8 = 1 << iota
	windowsNativeHeld
)

var windowsCompileControls struct {
	sync.Mutex
	finished        uint8
	failed          bool
	helperUnsettled bool
	ran             bool
}

// Wait for both original outcomes before starting any compile controls. A
// standalone focused test and a healthy pair keep their original behavior.
func afterWindowsNativeInspection(t *testing.T, test uint8, helperUnsettled *bool) {
	t.Helper()
	// Register before fixture construction so this sees the final result,
	// including fixture setup and cleanup failures.
	t.Cleanup(func() {
		windowsCompileControls.Lock()
		windowsCompileControls.finished |= test
		windowsCompileControls.failed = windowsCompileControls.failed || t.Failed()
		if helperUnsettled != nil && *helperUnsettled {
			windowsCompileControls.helperUnsettled = true
		}
		run, unsettled := false, false
		if windowsCompileControls.finished == windowsNativeRead|windowsNativeHeld {
			run = windowsCompileControls.failed && !windowsCompileControls.ran
			unsettled = windowsCompileControls.helperUnsettled
			windowsCompileControls.ran = windowsCompileControls.ran || run
			windowsCompileControls.finished = 0
			windowsCompileControls.failed = false
			windowsCompileControls.helperUnsettled = false
		}
		windowsCompileControls.Unlock()
		switch {
		case run && unsettled:
			fmt.Println("synthetic compile controls outcome=original-helper-unsettled")
		case run:
			compareWindowsCompiler()
		}
	})
}

func compareWindowsCompiler() {
	const start = "  Add-Type -TypeDefinition @'\n"
	const end = "\n'@\n"
	prefix, rest, foundStart := strings.Cut(inspectWindowsPersonalSource, start)
	definitions, _, foundEnd := strings.Cut(rest, end)
	if !foundStart || !foundEnd {
		fmt.Println("synthetic compile controls outcome=script-unavailable")
		return
	}
	parent := filepath.Dir(filepath.Clean(os.TempDir()))
	dir, err := os.MkdirTemp(parent, "kiki-rio-compile-controls-")
	if err != nil {
		fmt.Println("synthetic compile controls outcome=scratch-unavailable")
		return
	}
	defer func() {
		if err := os.Remove(dir); err != nil {
			fmt.Println("synthetic compile controls outcome=scratch-cleanup-failed")
		}
	}()
	for _, control := range []struct{ name, definitions string }{
		{"trivial", "public class RioCompileControl {}"},
		{"production-type-definitions", definitions},
	} {
		// The type definition is the only varied input. The script stops
		// at the compiler boundary, before the source file can be opened.
		script := strings.Replace(prefix, "try {", windowsTraceSetup+"try {", 1) +
			"  Test-Mark 'before-add-type'\n" + start + control.definitions + end +
			"  Test-Mark 'add-type-complete'\n  [Console]::Write('compiled')\n} catch { exit 1 }\n"
		path := filepath.Join(dir, "synthetic-compile-"+control.name+".json")
		ctx, cancel := context.WithTimeout(context.Background(), windowsNativeInspectionTimeout)
		trace := windowsInspectionTrace{path: path}
		stop := trace.watch(ctx)
		result, err := readWindowsPersonalSource(ctx, path, script)
		stop()
		outcome := "helper-failed"
		switch {
		case ctx.Err() == context.DeadlineExceeded:
			outcome = "deadline"
		case err == nil && result == "compiled":
			outcome = "compiled"
		}
		// Emit diagnostics even if the second original test passed. Go
		// retains this fixed output when the package fails.
		fmt.Printf("synthetic compile control=%s outcome=%s %s\n", control.name, outcome, trace.summary(ctx))
		cancel()
		if err := os.Remove(path + ".stages"); err != nil && !os.IsNotExist(err) {
			fmt.Printf("synthetic compile control=%s outcome=trace-cleanup-failed\n", control.name)
		}
	}
}

func syntheticWindowsSource(t *testing.T) string {
	t.Helper()
	// The general-purpose Temp directory may itself grant unrelated accounts
	// mutation rights. Use a sibling under its existing parent and let the
	// production trust reader verify every component, including this one.
	parent := filepath.Dir(filepath.Clean(os.TempDir()))
	dir, err := os.MkdirTemp(parent, "kiki-rio-native-source-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		entries, _ := os.ReadDir(dir)
		for _, entry := range entries {
			if err := os.Remove(filepath.Join(dir, entry.Name())); err != nil {
				t.Error("could not remove a synthetic fixture file")
			}
		}
		if err := os.Remove(dir); err != nil {
			t.Error("could not remove the synthetic fixture directory")
		}
	})
	path := filepath.Join(dir, "synthetic.json")
	if err := os.WriteFile(path, []byte(syntheticPrivateSource), 0600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestPersonalSourceWindowsNative(t *testing.T) {
	afterWindowsNativeInspection(t, windowsNativeRead, nil)
	path := syntheticWindowsSource(t)
	script := traceWindowsInspection(t, inspectWindowsPersonalSource)
	ctx, cancel := context.WithTimeout(context.Background(), windowsNativeInspectionTimeout)
	defer cancel()
	trace := windowsInspectionTrace{path: path}
	stop := trace.watch(ctx)
	token, err := readWindowsPersonalSource(ctx, path, script)
	stop()
	if err != nil || token != syntheticPersonalToken {
		trace.report(t, ctx)
		t.Fatal("private synthetic fixed-NTFS file was not accepted")
	}
	for _, invalid := range []string{"synthetic.json", path + ":alternate", path + ".", filepath.Join(filepath.Dir(path), "CON.json")} {
		if token, err := readPlatformPersonalSource(ctx, invalid); err == nil || token != "" {
			t.Fatal("ambiguous synthetic path accepted")
		}
	}
	rejectInvalidNativeSource(t, ctx, path)
}

func TestPersonalSourceWindowsNativeTrust(t *testing.T) {
	system, err := windowsSystemDirectory()
	if err != nil {
		t.Fatal(err)
	}
	for _, test := range []struct {
		name, rights string
		leaf         bool
	}{
		{"leaf-read", "R", true},
		{"ancestor-delete", "DE", false},
	} {
		t.Run(test.name, func(t *testing.T) {
			path := syntheticWindowsSource(t)
			granted := path
			if !test.leaf {
				granted = filepath.Dir(path)
			}
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
			defer cancel()
			if out, err := exec.CommandContext(ctx, filepath.Join(system, "icacls.exe"), granted,
				"/grant", "*S-1-1-0:("+test.rights+")").CombinedOutput(); err != nil {
				t.Fatalf("could not prepare synthetic ACL: %v %s", err, out)
			}
			if token, err := readPlatformPersonalSource(ctx, path); err == nil || token != "" {
				t.Fatal("source with untrusted ACL grant accepted")
			}
		})
	}
	t.Run("reparse", func(t *testing.T) {
		path := syntheticWindowsSource(t)
		alias := filepath.Join(filepath.Dir(path), "reparse.json")
		if err := os.Symlink(path, alias); err != nil {
			t.Skipf("host cannot create a synthetic reparse fixture: %v", err)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		if token, err := readPlatformPersonalSource(ctx, alias); err == nil || token != "" {
			t.Fatal("reparse point accepted as a private source")
		}
	})
}

func TestPersonalSourceWindowsNativeHeldIdentity(t *testing.T) {
	var helperUnsettled bool
	afterWindowsNativeInspection(t, windowsNativeHeld, &helperUnsettled)
	path := syntheticWindowsSource(t)
	marker := path + ".opened"
	release := path + ".release"
	// The production script is unchanged. Pause the test instance just
	// after it has opened and checked the handle, before reading any bytes.
	const anchor = "$stream = [IO.FileStream]::new($handle, [IO.FileAccess]::Read)"
	script := strings.Replace(inspectWindowsPersonalSource, anchor, anchor+`
    [IO.File]::WriteAllText($path + '.opened', '')
    while (![IO.File]::Exists($path + '.release')) { Start-Sleep -Milliseconds 10 }
`, 1)
	if script == inspectWindowsPersonalSource {
		t.Fatal("could not instrument the synthetic source")
	}
	script = traceWindowsInspection(t, script)
	script = strings.Replace(script, "[IO.File]::WriteAllText($path + '.opened', '')",
		"[IO.File]::WriteAllText($path + '.opened', '')\n    Test-Mark 'held-marker'", 1)
	ctx, cancel := context.WithTimeout(context.Background(), windowsNativeInspectionTimeout)
	trace := windowsInspectionTrace{path: path}
	stop := trace.watch(ctx)
	defer stop()
	result := make(chan bool, 1)
	defer func() {
		cancel()
		// Let CommandContext stop the child before fixture cleanup can remove
		// its sidecar. A stuck helper cannot hold cleanup indefinitely.
		select {
		case <-result:
		case <-time.After(500 * time.Millisecond):
			helperUnsettled = true
			t.Error("synthetic held-file helper did not stop after cancellation")
		}
	}()
	go func() {
		defer close(result)
		token, err := readWindowsPersonalSource(ctx, path, script)
		result <- err == nil && token == syntheticPersonalToken
	}()
	for {
		if _, err := os.Stat(marker); err == nil {
			break
		}
		select {
		case <-ctx.Done():
			trace.report(t, ctx)
			t.Fatal("native inspection did not hold the source")
		case <-result:
			trace.report(t, ctx)
			t.Fatal("native inspection returned before the handle barrier")
		case <-time.After(10 * time.Millisecond):
		}
	}
	if os.Rename(path, path+".moved") == nil {
		t.Fatal("synthetic source could be replaced while its handle was held")
	}
	if err := os.WriteFile(release, nil, 0600); err != nil {
		t.Fatal(err)
	}
	select {
	case ok := <-result:
		if !ok {
			trace.report(t, ctx)
			t.Fatal("held source did not finish reading the original bytes")
		}
	case <-ctx.Done():
		trace.report(t, ctx)
		t.Fatal("native inspection did not release the source")
	}
}
