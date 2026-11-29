package voice

import (
	"context"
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

// The test script records fixed stages in the synthetic fixture directory.
// Diagnostics errors must not change the inspection result.
func traceWindowsInspection(t *testing.T, script string) string {
	t.Helper()
	const setup = `
$testWatch = [Diagnostics.Stopwatch]::StartNew()
function Test-Mark([string] $stage) {
  try {
    [IO.File]::AppendAllText($env:KIKI_RIO_AUTH_FILE + '.stages', $stage + '=' + $testWatch.ElapsedMilliseconds + [Environment]::NewLine)
  } catch {}
}
Test-Mark 'script-entered'
`
	steps := []struct{ anchor, before, after string }{
		{"try {\n  Add-Type", setup, ""},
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
	t.Logf("synthetic inspection elapsed_ms=%d powershell_observed_ms=%d (-1 unobserved) context=%v trace=%s stages_ms=%v",
		time.Since(trace.started).Milliseconds(), trace.processMS.Load(), ctx.Err(), state, stages)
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
	path := syntheticWindowsSource(t)
	script := traceWindowsInspection(t, inspectWindowsPersonalSource)
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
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
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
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
