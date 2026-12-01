//go:build windows

package voice

import (
	"bufio"
	"context"
	"encoding/base64"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
	"unicode/utf16"
)

// Build the test worker around the production type definition and native
// inspection body. The replacements expose fixture outcomes and a held-handle
// barrier without changing the native checks.
func windowsFixtureScript(t *testing.T) string {
	t.Helper()
	const open = "  $path = $env:KIKI_RIO_AUTH_FILE\n"
	const close = "\n} catch {\n  if ($inspectingSource) {"
	compile, inspect, found := strings.Cut(inspectWindowsPersonalSource, open)
	if !found || strings.Count(inspect, close) != 1 || strings.Count(compile, "  Add-Type -TypeDefinition") != 1 {
		t.Fatal("production inspection boundaries changed")
	}
	inspect, _, _ = strings.Cut(inspect, close)
	compile = strings.Replace(compile, "  Add-Type -TypeDefinition", "  [Console]::WriteLine('compiling')\n  Add-Type -TypeDefinition", 1)
	const stream = "$stream = [IO.FileStream]::new($handle, [IO.FileAccess]::Read)"
	const hold = `
    if ($hold) {
      [Console]::WriteLine('held')
      if ([Console]::ReadLine() -cne 'release') { throw 'protocol' }
    }`
	steps := []struct{ old, new string }{
		{"Assert-PrivateAcl $handle $false", "$phase = 'ancestor-acl'\n      Assert-PrivateAcl $handle $false"},
		{"$handle = [RioPrivateFile]::Open($path, $false)", "$phase = 'leaf-open'\n    $handle = [RioPrivateFile]::Open($path, $false)"},
		{"Assert-PrivateAcl $handle $true", "$phase = 'leaf-acl'\n    Assert-PrivateAcl $handle $true\n    $phase = ''"},
		{stream, stream + hold + "\n    $phase = 'size'"},
		{"$encoding = [Text.UTF8Encoding]::new($false, $true)", "$phase = ''\n    $encoding = [Text.UTF8Encoding]::new($false, $true)"},
		{"[RioStrictJson]::Verify($text)", "$phase = 'strict-json'\n    [RioStrictJson]::Verify($text)\n    $phase = 'token'"},
		{"[Console]::Write($token)", "if ($token -ceq '" + syntheticPersonalToken + "') { return 'accepted' }; return 'unexpected-token'"},
	}
	for _, step := range steps {
		if strings.Count(inspect, step.old) != 1 {
			t.Fatal("production inspection observation point changed")
		}
		inspect = strings.Replace(inspect, step.old, step.new, 1)
	}
	const worker = `
  function Read-SyntheticSource([string] $path, [bool] $hold) {
    $phase = ''
    try {
__PRODUCT_BODY__
    } catch {
      $errorMessage = $_.Exception.Message
      $nativeError = $_.Exception.InnerException
      if ($phase -eq 'ancestor-acl' -and $errorMessage -ceq 'access') { return 'ancestor-acl-denied' }
      if ($phase -eq 'leaf-acl' -and $errorMessage -ceq 'access') { return 'leaf-acl-denied' }
      if ($phase -eq 'leaf-open' -and $nativeError -is [InvalidOperationException]) { return 'leaf-shape-denied' }
      if ($phase -eq 'leaf-open' -and $nativeError -is [ComponentModel.Win32Exception] -and
          $nativeError.NativeErrorCode -eq 5 -and [IO.Directory]::Exists($path)) { return 'directory-open-denied' }
      if ($phase -eq 'size' -and $errorMessage -ceq 'size') { return 'size-denied' }
      if ($phase -eq 'strict-json' -and $nativeError -is [FormatException]) { return 'strict-json-denied' }
      if ($phase -eq 'token' -and $errorMessage -ceq 'token') { return 'token-denied' }
      return 'inspection-error'
    }
  }

  [Console]::WriteLine('compiled')
  while ($null -ne ($request = [Console]::ReadLine())) {
    if ($request -ceq 'quit') {
      [Console]::WriteLine('closed')
      exit 0
    }
    $separator = $request.IndexOf(' ')
    if ($separator -lt 0) { throw 'protocol' }
    $mode = $request.Substring(0, $separator)
    if ($mode -cnotin @('read', 'hold')) { throw 'protocol' }
    $path = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($request.Substring($separator + 1)))
    $result = Read-SyntheticSource $path ($mode -ceq 'hold')
    [Console]::WriteLine($result)
  }
  throw 'protocol'
} catch {
  [Console]::WriteLine('worker-error')
  exit 1
}
`
	return compile + strings.Replace(worker, "__PRODUCT_BODY__", inspect, 1)
}

type windowsFixtureWorker struct {
	input  io.WriteCloser
	output io.ReadCloser
	lines  chan string
	exit   chan error
	cancel context.CancelFunc
}

func startWindowsFixtureWorker(t *testing.T) *windowsFixtureWorker {
	t.Helper()
	system, err := windowsSystemDirectory()
	if err != nil {
		t.Fatal("system PowerShell is unavailable")
	}
	script := windowsFixtureScript(t)
	units := utf16.Encode([]rune(script))
	raw := make([]byte, len(units)*2)
	for i, ch := range units {
		raw[2*i], raw[2*i+1] = byte(ch), byte(ch>>8)
	}
	ctx, cancel := context.WithCancel(context.Background())
	executable := filepath.Join(system, "WindowsPowerShell", "v1.0", "powershell.exe")
	cmd := exec.CommandContext(ctx, executable, "-NoLogo", "-NoProfile", "-NonInteractive",
		"-EncodedCommand", base64.StdEncoding.EncodeToString(raw))
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
	cmd.WaitDelay = 250 * time.Millisecond
	cmd.Env = []string{"SystemRoot=" + filepath.Dir(system), "TEMP=" + os.TempDir(), "TMP=" + os.TempDir()}
	cmd.Stderr = io.Discard
	in, err := cmd.StdinPipe()
	if err != nil {
		cancel()
		t.Fatal("could not open shared helper input")
	}
	out, writer, err := os.Pipe()
	if err != nil {
		cancel()
		_ = in.Close()
		t.Fatal("could not open shared helper output")
	}
	cmd.Stdout = writer
	if err := cmd.Start(); err != nil {
		cancel()
		_ = in.Close()
		_ = out.Close()
		_ = writer.Close()
		t.Fatal("could not start shared helper")
	}
	_ = writer.Close()
	worker := &windowsFixtureWorker{input: in, output: out, lines: make(chan string), exit: make(chan error, 1), cancel: cancel}
	go func() {
		defer close(worker.lines)
		defer out.Close()
		scanner := bufio.NewScanner(out)
		scanner.Buffer(make([]byte, 128), 128)
		for scanner.Scan() {
			select {
			case worker.lines <- scanner.Text():
			case <-ctx.Done():
			}
			if ctx.Err() != nil {
				break
			}
		}
	}()
	// Reap the helper even if another process inherited its stdout writer.
	go func() {
		worker.exit <- cmd.Wait()
		close(worker.exit)
	}()
	t.Cleanup(func() { worker.stop(t) })
	worker.expect(t, "compiling")
	worker.expect(t, "compiled")
	return worker
}

func (worker *windowsFixtureWorker) stop(t *testing.T) {
	t.Helper()
	worker.cancel()
	_ = worker.input.Close()
	_ = worker.output.Close()
	select {
	case <-worker.exit:
	case <-time.After(500 * time.Millisecond):
		t.Error("shared helper did not stop after cancellation")
	}
}

func (worker *windowsFixtureWorker) request(t *testing.T, mode, path string) {
	t.Helper()
	if !safeWindowsSourcePath(path) {
		t.Fatal("unsafe synthetic fixture path")
	}
	worker.send(t, mode+" "+base64.StdEncoding.EncodeToString([]byte(path)))
}

func (worker *windowsFixtureWorker) send(t *testing.T, line string) {
	t.Helper()
	if _, err := io.WriteString(worker.input, line+"\n"); err != nil {
		worker.stop(t)
		t.Fatal("shared helper input failed")
	}
}

func (worker *windowsFixtureWorker) expect(t *testing.T, want string) {
	t.Helper()
	select {
	case got, ok := <-worker.lines:
		if !ok {
			worker.stop(t)
			t.Fatalf("shared helper stopped while waiting for %s", want)
		}
		switch got {
		case "compiling", "compiled", "held", "closed", "accepted", "unexpected-token",
			"ancestor-acl-denied", "leaf-acl-denied", "leaf-shape-denied", "size-denied",
			"directory-open-denied", "strict-json-denied", "token-denied", "inspection-error", "worker-error":
			if got != want {
				worker.stop(t)
				t.Fatalf("shared helper returned %s, want %s", got, want)
			}
		default:
			worker.stop(t)
			t.Fatalf("invalid shared helper response while waiting for %s", want)
		}
	case <-time.After(windowsNativeInspectionTimeout):
		worker.stop(t)
		t.Fatalf("shared helper timeout waiting for %s", want)
	}
}

func (worker *windowsFixtureWorker) finish(t *testing.T) {
	t.Helper()
	worker.send(t, "quit")
	worker.expect(t, "closed")
	select {
	case err := <-worker.exit:
		if err != nil {
			t.Fatal("shared helper did not exit normally")
		}
	case <-time.After(windowsNativeInspectionTimeout):
		t.Fatal("shared helper did not exit")
	}
}
