import { execFile } from "node:child_process";
import { win32 } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);

// Open each component without following reparse points, with no write or delete
// sharing. Hold the ancestor handles until the credential read completes.
const READ_PRIVATE_TOKEN = String.raw`
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try {
  Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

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
      handle.Dispose();
      throw new Win32Exception();
    }
    const uint reparseAttribute = 0x400, deviceAttribute = 0x40, directoryAttribute = 0x10;
    FileInformation info;
    if (GetFileType(handle) != 1 || !GetFileInformationByHandle(handle, out info)
        || (info.Attributes & (reparseAttribute | deviceAttribute)) != 0
        || ((info.Attributes & directoryAttribute) != 0) != directory) {
      handle.Dispose();
      throw new InvalidOperationException();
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
'@
  $path = $env:KIKI_RIO_AUTH_FILE
  $root = [IO.Path]::GetPathRoot($path)
  $drive = [IO.DriveInfo]::new($root)
  if ($drive.DriveType -ne [IO.DriveType]::Fixed -or $drive.DriveFormat -ne 'NTFS') { throw 'volume' }
  $currentSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  # The local account and Windows administrative principals can control NTFS.
  $trusted = @($currentSid, 'S-1-5-18', 'S-1-5-32-544',
    'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')

  function Assert-PrivateAcl($handle, [bool] $file) {
    $descriptor = [Security.AccessControl.RawSecurityDescriptor]::new(
      [RioPrivateFile]::SecurityDescriptor($handle), 0)
    if ($null -eq $descriptor.Owner -or $null -eq $descriptor.DiscretionaryAcl) { throw 'ACL' }
    $owner = $descriptor.Owner.Value
    if ($file -and $owner -ne $currentSid) { throw 'owner' }
    if ($owner -notin $trusted) { throw 'ancestor owner' }
    # Delete, write-DACL/owner, delete-child, write attributes/EA and
    # unmapped generic mutation. Directories may grant listing or creation.
    $danger = 0x500D0150
    if ($file) { $danger = $danger -bor 0x80000007L }
    foreach ($ace in $descriptor.DiscretionaryAcl) {
      if (([int]$ace.AceFlags) -band ([int][Security.AccessControl.AceFlags]::InheritOnly)) { continue }
      if ($ace -isnot [Security.AccessControl.CommonAce] -or $ace.IsCallback) { throw 'ACE' }
      if ($ace.AceQualifier -eq [Security.AccessControl.AceQualifier]::AccessDenied) { continue }
      if ($ace.AceQualifier -ne [Security.AccessControl.AceQualifier]::AccessAllowed) { throw 'ACE' }
      if ($ace.SecurityIdentifier.Value -notin $trusted -and ($ace.AccessMask -band $danger)) { throw 'access' }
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
    if ($stream.Length -gt $limit) { throw 'size' }
    $bytes = [byte[]]::new($limit + 1)
    $used = 0
    while ($used -le $limit) {
      $count = $stream.Read($bytes, $used, $bytes.Length - $used)
      if ($count -eq 0) { break }
      $used += $count
    }
    if ($used -gt $limit) { throw 'size' }
    $encoding = [Text.UTF8Encoding]::new($false, $true)
    $source = ConvertFrom-Json -InputObject $encoding.GetString($bytes, 0, $used)
    $token = $source.tokens.access_token
    if ($token -isnot [string] -or $token.Length -gt 8192 -or $token -cnotmatch '\A[A-Za-z0-9._~+/-]+=*\z') { throw 'token' }
    [Console]::Write($token)
  } finally {
    if ($null -ne $stream) { $stream.Dispose() }
    foreach ($handle in $handles) { $handle.Dispose() }
  }
} catch {
  exit 1
}
`;

export async function readWindowsAccessToken(path: string): Promise<string> {
  const systemRoot = process.env.SystemRoot;
  if (
    !systemRoot ||
    !/^[A-Za-z]:\\/.test(path) ||
    win32.resolve(path) !== path ||
    path
      .slice(3)
      .split("\\")
      .some(
        (part) =>
          !part ||
          /[:<>"/|?*]|[. ]$/.test(part) ||
          Array.from(part).some((character) => character.charCodeAt(0) < 32) ||
          /^(?:con|prn|aux|nul|com[0-9¹²³]|lpt[0-9¹²³])(?:\.|$)/i.test(part),
      )
  )
    throw new Error("OPENAI_SOURCE_UNSAFE");
  const { stdout } = await run(
    win32.join(
      systemRoot,
      "System32",
      "WindowsPowerShell",
      "v1.0",
      "powershell.exe",
    ),
    [
      "-NoLogo",
      "-NoProfile",
      "-NonInteractive",
      "-EncodedCommand",
      Buffer.from(READ_PRIVATE_TOKEN, "utf16le").toString("base64"),
    ],
    {
      env: {
        SystemRoot: systemRoot,
        TEMP: process.env.TEMP,
        TMP: process.env.TMP,
        KIKI_RIO_AUTH_FILE: path,
      },
      maxBuffer: 8192,
      timeout: 3000,
      windowsHide: true,
    },
  );
  return stdout;
}
