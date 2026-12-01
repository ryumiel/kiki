package voice

import (
	"context"
	"encoding/base64"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"
	"unicode/utf16"
	"unsafe"
)

// The v2 Win32 trust inspection opens and holds every component with
// read-only sharing, checks the opened handles, and emits only the access token
// through a private pipe. The source path is never interpolated into the script.
const inspectWindowsPersonalSource = `
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$inspectingSource = $false
try {
  Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public sealed class RioAuthRejectedException : InvalidOperationException {
  public RioAuthRejectedException() {}
  public RioAuthRejectedException(string reason) : base(reason) {}
}

public static class RioPrivateFile {
  [StructLayout(LayoutKind.Sequential)]
  struct FileInformation {
    public uint Attributes;
    public System.Runtime.InteropServices.ComTypes.FILETIME Created, Accessed, Written;
    public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
  }

  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern SafeFileHandle CreateFile(string path, uint access, uint share,
    IntPtr security, uint disposition, uint flags, IntPtr template);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool GetFileInformationByHandle(SafeFileHandle handle, out FileInformation information);
  [DllImport("kernel32.dll")]
  static extern uint GetFileType(SafeFileHandle handle);
  [DllImport("advapi32.dll")]
  static extern uint GetSecurityInfo(SafeFileHandle handle, uint type, uint requested,
    IntPtr owner, IntPtr group, IntPtr dacl, IntPtr sacl, out IntPtr descriptor);
  [DllImport("advapi32.dll")]
  static extern int GetSecurityDescriptorLength(IntPtr descriptor);
  [DllImport("kernel32.dll")]
  static extern IntPtr LocalFree(IntPtr memory);

  public static SafeFileHandle Open(string path, bool directory) {
    const uint readControl = 0x00020000, genericRead = 0x80000000;
    const uint shareRead = 1, openExisting = 3;
    const uint reparsePoint = 0x00200000, backupSemantics = 0x02000000;
    var handle = CreateFile(path, readControl | (directory ? 0 : genericRead), shareRead,
      IntPtr.Zero, openExisting, reparsePoint | (directory ? backupSemantics : 0), IntPtr.Zero);
    if (handle.IsInvalid) {
      var error = Marshal.GetLastWin32Error();
      handle.Dispose();
      throw new Win32Exception(error);
    }
    const uint reparseAttribute = 0x400, deviceAttribute = 0x40, directoryAttribute = 0x10;
    var fileType = GetFileType(handle);
    if (fileType != 1) {
      handle.Dispose();
      if (fileType == 0) throw new InvalidOperationException();
      throw new RioAuthRejectedException();
    }
    FileInformation info;
    if (!GetFileInformationByHandle(handle, out info)) {
      var error = Marshal.GetLastWin32Error();
      handle.Dispose();
      throw new Win32Exception(error);
    }
    if ((info.Attributes & (reparseAttribute | deviceAttribute)) != 0
        || ((info.Attributes & directoryAttribute) != 0) != directory) {
      handle.Dispose();
      throw new RioAuthRejectedException();
    }
    return handle;
  }

  public static byte[] SecurityDescriptor(SafeFileHandle handle) {
    const uint fileObject = 1, ownerAndDacl = 5;
    IntPtr descriptor;
    var error = GetSecurityInfo(handle, fileObject, ownerAndDacl, IntPtr.Zero,
      IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, out descriptor);
    if (error != 0) throw new Win32Exception((int)error);
    try {
      var bytes = new byte[GetSecurityDescriptorLength(descriptor)];
      Marshal.Copy(descriptor, bytes, 0, bytes.Length);
      return bytes;
    } finally { LocalFree(descriptor); }
  }
}

// Windows PowerShell's ConvertFrom-Json accepts some non-JSON syntax.
// Validate the original document before using that cmdlet for extraction.
public sealed class RioStrictJson {
  readonly string input;
  int index;

  RioStrictJson(string input) { this.input = input; }

  public static void Verify(string input) {
    var reader = new RioStrictJson(input);
    reader.Value(0);
    reader.Space();
    if (reader.index != input.Length) Invalid();
  }

  static void Invalid() { throw new FormatException("invalid JSON"); }
  char Next { get { return index == input.Length ? '\0' : input[index]; } }
  static bool Digit(char c) { return c >= '0' && c <= '9'; }

  void Space() {
    while (Next == ' ' || Next == '\t' || Next == '\r' || Next == '\n') index++;
  }

  bool Take(char c) {
    if (Next != c) return false;
    index++;
    return true;
  }

  void Need(char c) { if (!Take(c)) Invalid(); }

  void Value(int depth) {
    if (depth > 100) Invalid();
    Space();
    switch (Next) {
      case '{': Container('}', depth, true); return;
      case '[': Container(']', depth, false); return;
      case '"': StringToken(); return;
      case 't': Literal("true"); return;
      case 'f': Literal("false"); return;
      case 'n': Literal("null"); return;
      default: Number(); return;
    }
  }

  void Container(char end, int depth, bool members) {
    index++;
    Space();
    if (Take(end)) return;
    do {
      Space();
      if (members) {
        StringToken();
        Space();
        Need(':');
      }
      Value(depth + 1);
      Space();
    } while (Take(','));
    Need(end);
  }

  void StringToken() {
    Need('"');
    while (index < input.Length) {
      char c = input[index++];
      if (c == '"') return;
      if (c < 0x20) Invalid();
      if (c != '\\') continue;
      if (index == input.Length) Invalid();
      char escape = input[index++];
      if (escape == 'u') {
        for (int n = 0; n < 4; n++) {
          if (!Uri.IsHexDigit(Next)) Invalid();
          index++;
        }
      } else if ("\"\\/bfnrt".IndexOf(escape) < 0) {
        Invalid();
      }
    }
    Invalid();
  }

  void Literal(string text) {
    foreach (char c in text) Need(c);
  }

  void Digits() {
    if (!Digit(Next)) Invalid();
    do { index++; } while (Digit(Next));
  }

  void Number() {
    Take('-');
    if (!Take('0')) Digits();
    if (Take('.')) Digits();
    if (Take('e') || Take('E')) {
      if (!Take('+')) Take('-');
      Digits();
    }
  }
}
'@
  $path = $env:KIKI_RIO_AUTH_FILE
  $inspectingSource = $true
  $root = [IO.Path]::GetPathRoot($path)
  $drive = [IO.DriveInfo]::new($root)
  if ($drive.DriveType -ne [IO.DriveType]::Fixed -or $drive.DriveFormat -ne 'NTFS') { throw [RioAuthRejectedException]::new('volume') }
  $currentSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  # The local account and Windows administrative principals can control NTFS.
  $trusted = @($currentSid, 'S-1-5-18', 'S-1-5-32-544',
    'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')

  function Assert-PrivateAcl($handle, [bool] $file) {
    $descriptor = [Security.AccessControl.RawSecurityDescriptor]::new(
      [RioPrivateFile]::SecurityDescriptor($handle), 0)
    if ($null -eq $descriptor.Owner -or $null -eq $descriptor.DiscretionaryAcl) { throw [RioAuthRejectedException]::new() }
    $owner = $descriptor.Owner.Value
    if ($file -and $owner -ne $currentSid) { throw [RioAuthRejectedException]::new() }
    if ($owner -notin $trusted) { throw [RioAuthRejectedException]::new() }
    # Delete, write-DACL/owner, delete-child, write attributes/EA and
    # unmapped generic mutation. Directories may grant listing or creation.
    $danger = 0x500D0150
    if ($file) { $danger = $danger -bor 0x80000007L }
    foreach ($ace in $descriptor.DiscretionaryAcl) {
      if (([int]$ace.AceFlags) -band ([int][Security.AccessControl.AceFlags]::InheritOnly)) { continue }
      if ($ace -isnot [Security.AccessControl.CommonAce] -or $ace.IsCallback) { throw [RioAuthRejectedException]::new() }
      if ($ace.AceQualifier -eq [Security.AccessControl.AceQualifier]::AccessDenied) { continue }
      if ($ace.AceQualifier -ne [Security.AccessControl.AceQualifier]::AccessAllowed) { throw [RioAuthRejectedException]::new() }
      if ($ace.SecurityIdentifier.Value -notin $trusted -and ($ace.AccessMask -band $danger)) { throw [RioAuthRejectedException]::new('access') }
    }
  }

  $parts = $path.Substring($root.Length).Split('\')
  $parent = $root
  $handles = [Collections.Generic.List[Microsoft.Win32.SafeHandles.SafeFileHandle]]::new()
  try {
    foreach ($part in $parts) {
      $handle = [RioPrivateFile]::Open($parent, $true)
      $handles.Add($handle)
      Assert-PrivateAcl $handle $false
      $parent = [IO.Path]::Combine($parent, $part)
    }
    $handle = [RioPrivateFile]::Open($path, $false)
    $handles.Add($handle)
    Assert-PrivateAcl $handle $true
    $stream = [IO.FileStream]::new($handle, [IO.FileAccess]::Read)
    $limit = 65536
    if ($stream.Length -gt $limit) { throw [RioAuthRejectedException]::new('size') }
    $bytes = [byte[]]::new($limit + 1)
    $used = 0
    while ($used -le $limit) {
      $count = $stream.Read($bytes, $used, $bytes.Length - $used)
      if ($count -eq 0) { break }
      $used += $count
    }
    if ($used -gt $limit) { throw [RioAuthRejectedException]::new('size') }
    $encoding = [Text.UTF8Encoding]::new($false, $true)
    $text = $encoding.GetString($bytes, 0, $used)
    [RioStrictJson]::Verify($text)
    $source = ConvertFrom-Json -InputObject $text
    $tokens = @($source.PSObject.Properties | Where-Object { $_.Name -ceq 'tokens' })
    if ($tokens.Length -ne 1) { throw [RioAuthRejectedException]::new('tokens') }
    $access = @($tokens[0].Value.PSObject.Properties | Where-Object { $_.Name -ceq 'access_token' })
    if ($access.Length -ne 1) { throw [RioAuthRejectedException]::new('token') }
    $token = $access[0].Value
    if ($token -isnot [string] -or $token.Length -gt 8192 -or $token -cnotmatch '\A[A-Za-z0-9._~+/-]+=*\z') { throw [RioAuthRejectedException]::new('token') }
    [Console]::Write($token)
  } finally {
    if ($null -ne $stream) { $stream.Dispose() }
    foreach ($handle in $handles) { $handle.Dispose() }
  }
} catch {
  if ($inspectingSource) {
    for ($failure = $_.Exception; $null -ne $failure; $failure = $failure.InnerException) {
      if ($failure -is [RioAuthRejectedException] -or $failure -is [FormatException] -or $failure -is [Text.DecoderFallbackException]) { exit 3 }
      if ($failure -is [ComponentModel.Win32Exception] -and $failure.NativeErrorCode -in @(2, 3, 5)) { exit 3 }
    }
  }
  exit 1
}
`

var getSystemDirectory = syscall.NewLazyDLL("kernel32.dll").NewProc("GetSystemDirectoryW")

func windowsSystemDirectory() (string, error) {
	var path [syscall.MAX_PATH]uint16
	n, _, _ := getSystemDirectory.Call(uintptr(unsafe.Pointer(&path[0])), uintptr(len(path)))
	if n == 0 || n >= uintptr(len(path)) {
		return "", errPersonalSource
	}
	return syscall.UTF16ToString(path[:n]), nil
}

func safeWindowsSourcePath(path string) bool {
	if len(path) < 4 || !((path[0] >= 'A' && path[0] <= 'Z') || (path[0] >= 'a' && path[0] <= 'z')) ||
		path[1] != ':' || path[2] != '\\' || filepath.Clean(path) != path {
		return false
	}
	for _, component := range strings.Split(path[3:], "\\") {
		if component == "" || strings.ContainsAny(component, `:<>"/|?*`) ||
			strings.HasSuffix(component, ".") || strings.HasSuffix(component, " ") {
			return false
		}
		for _, ch := range component {
			if ch < 32 {
				return false
			}
		}
		stem, _, _ := strings.Cut(strings.ToUpper(component), ".")
		stem = strings.TrimRight(stem, " ")
		switch stem {
		case "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$":
			return false
		}
		if tag := []rune(stem); len(tag) == 4 &&
			(string(tag[:3]) == "COM" || string(tag[:3]) == "LPT") &&
			strings.ContainsRune("0123456789¹²³", tag[3]) {
			return false
		}
	}
	return true
}

func readPlatformPersonalSource(ctx context.Context, path string) (string, error) {
	return readWindowsPersonalSource(ctx, path, inspectWindowsPersonalSource)
}

func readWindowsPersonalSource(ctx context.Context, path, inspection string) (string, error) {
	if !safeWindowsSourcePath(path) {
		return "", errOpenAIAuthRequired
	}
	system, err := windowsSystemDirectory()
	if err != nil {
		return "", errPersonalSource
	}
	command := utf16.Encode([]rune(inspection))
	raw := make([]byte, len(command)*2)
	for i, ch := range command {
		raw[2*i], raw[2*i+1] = byte(ch), byte(ch>>8)
	}
	executable := filepath.Join(system, "WindowsPowerShell", "v1.0", "powershell.exe")
	cmd := exec.CommandContext(ctx, executable, "-NoLogo", "-NoProfile", "-NonInteractive",
		"-EncodedCommand", base64.StdEncoding.EncodeToString(raw))
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
	cmd.WaitDelay = 250 * time.Millisecond
	cmd.Env = []string{
		"SystemRoot=" + filepath.Dir(system),
		"TEMP=" + os.TempDir(),
		"TMP=" + os.TempDir(),
		"KIKI_RIO_AUTH_FILE=" + path,
	}
	var output sourceOutput
	output.limit = maxPersonalTokenBytes
	cmd.Stdout, cmd.Stderr = &output, io.Discard
	if err := cmd.Run(); err != nil {
		// The private inspection reports rejection separately from helper
		// startup failure or cancellation. Never return process output here.
		var rejected *exec.ExitError
		if ctx.Err() == nil && errors.As(err, &rejected) && rejected.ExitCode() == 3 {
			return "", errOpenAIAuthRequired
		}
		return "", errPersonalSource
	}
	if !validPersonalToken(output.buf.String()) {
		return "", errPersonalSource
	}
	return output.buf.String(), nil
}
