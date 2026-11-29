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
	coldPassed := t.Run("cold", testWindowsColdSource)
	sharedRan, reparseVerified := false, false
	sharedPassed := t.Run("shared", func(t *testing.T) {
		sharedRan = true
		testWindowsSharedSource(t, &reparseVerified)
	})
	if !coldPassed && sharedRan && sharedPassed {
		// Go may omit successful subtests when the cold case failed.
		fmt.Printf("synthetic Windows shared helper outcome=passed reparse_verified=%t\n", reparseVerified)
	}
}

func testWindowsColdSource(t *testing.T) {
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
}

func testWindowsSharedSource(t *testing.T, reparseVerified *bool) {
	worker := startWindowsFixtureWorker(t)
	for _, test := range []struct {
		name string
		run  func(*testing.T, *windowsFixtureWorker)
	}{
		{"paths-and-json", testWindowsNativeJSON},
		{"trust", func(t *testing.T, worker *windowsFixtureWorker) {
			testWindowsNativeTrust(t, worker, reparseVerified)
		}},
		{"held-identity", testWindowsHeldIdentity},
	} {
		if !t.Run(test.name, func(t *testing.T) { test.run(t, worker) }) {
			return
		}
	}
	worker.finish(t)
}

func testWindowsNativeJSON(t *testing.T, worker *windowsFixtureWorker) {
	path := syntheticWindowsSource(t)
	for _, invalid := range []string{"synthetic.json", path + ":alternate", path + ".", filepath.Join(filepath.Dir(path), "CON.json")} {
		if safeWindowsSourcePath(invalid) {
			t.Fatal("ambiguous synthetic path accepted")
		}
	}
	worker.request(t, "read", path)
	worker.expect(t, "accepted")
	for _, fixture := range invalidNativeSourceFixtures() {
		t.Run(fixture.name, func(t *testing.T) {
			if err := os.WriteFile(path, []byte(fixture.data), 0600); err != nil {
				t.Fatal("could not write synthetic JSON fixture")
			}
			outcome := "strict-json-denied"
			switch fixture.name {
			case "wrong-keys", "invalid-bearer":
				outcome = "token-denied"
			case "oversized":
				outcome = "size-denied"
			}
			worker.request(t, "read", path)
			worker.expect(t, outcome)
		})
		if t.Failed() {
			return
		}
	}
	worker.request(t, "read", filepath.Dir(path))
	worker.expect(t, "directory-open-denied")
	if err := os.WriteFile(path, []byte(nativeSourceWithUnrelatedFields), 0600); err != nil {
		t.Fatal("could not write synthetic valid JSON fixture")
	}
	worker.request(t, "read", path)
	worker.expect(t, "accepted")
}

func testWindowsNativeTrust(t *testing.T, worker *windowsFixtureWorker, reparseVerified *bool) {
	system, err := windowsSystemDirectory()
	if err != nil {
		t.Fatal("system ACL tool is unavailable")
	}
	for _, fixture := range []struct {
		name, rights, outcome string
		leaf                  bool
	}{
		{"leaf-read", "R", "leaf-acl-denied", true},
		{"ancestor-delete", "DE", "ancestor-acl-denied", false},
	} {
		if !t.Run(fixture.name, func(t *testing.T) {
			path := syntheticWindowsSource(t)
			granted := path
			if !fixture.leaf {
				granted = filepath.Dir(path)
			}
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
			defer cancel()
			if err := exec.CommandContext(ctx, filepath.Join(system, "icacls.exe"), granted,
				"/grant", "*S-1-1-0:("+fixture.rights+")").Run(); err != nil {
				t.Fatal("could not prepare synthetic ACL")
			}
			worker.request(t, "read", path)
			worker.expect(t, fixture.outcome)
		}) {
			return
		}
	}
	t.Run("reparse", func(t *testing.T) {
		path := syntheticWindowsSource(t)
		alias := filepath.Join(filepath.Dir(path), "reparse.json")
		if err := os.Symlink(path, alias); err != nil {
			t.Skip("host cannot create a synthetic reparse fixture")
		}
		worker.request(t, "read", alias)
		worker.expect(t, "leaf-shape-denied")
		*reparseVerified = true
	})
}

func testWindowsHeldIdentity(t *testing.T, worker *windowsFixtureWorker) {
	path := syntheticWindowsSource(t)
	worker.request(t, "hold", path)
	worker.expect(t, "held")
	moved := path + ".moved"
	if os.Rename(path, moved) == nil {
		worker.stop(t)
		t.Fatal("synthetic source could be replaced while its handle was held")
	}
	worker.send(t, "release")
	worker.expect(t, "accepted")
	if err := os.Rename(path, moved); err != nil {
		t.Fatal("synthetic identity still held after inspection reply")
	}
}
