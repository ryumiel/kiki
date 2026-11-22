param([Parameter(Mandatory)][string]$OutDir, [ValidateSet("None","Neutral","Paint")][string]$Pulse="None", [switch]$LifecycleOnly)
$ErrorActionPreference='Stop'
$src='D:/actions-runner/_work/kiki/kiki'
$exe="$src/target/shared/debug/deps/kiki_desktop-93d03276162beeb6.exe"
if ((git -c "safe.directory=$src" -C $src rev-parse HEAD) -ne '575b7e78e8e2eda93eb7e2e5b91dc8bae0f78b4d' -or (Get-FileHash $exe).Hash -ne '5118F0DF681B62EDD52F364EF8FDFAE893875FAFE67AF8B167B18DD6D123F1E0') {throw 'Unexpected checkout or harness'}
New-Item -ItemType Directory -Force $OutDir | Out-Null
$env:KIKI_DATA_DIR=(New-TemporaryFile).FullName+'.data'
New-Item -ItemType Directory $env:KIKI_DATA_DIR | Out-Null
$env:PATH="$src/third_party/vosk-win64-0.3.45;$src/target/shared/debug/deps;$env:PATH"
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public class OwnedWindowProbe {
  delegate bool Visitor(IntPtr hwnd, IntPtr data);
  [DllImport("user32.dll")] static extern bool EnumThreadWindows(uint tid, Visitor visit, IntPtr data);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h,StringBuilder name,int max);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h,StringBuilder name,int max);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsHungAppWindow(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h,uint msg,IntPtr wp,IntPtr lp);
  public static bool NotifyOwnedTao(uint tid,uint expectedPid,bool paint) {
    bool sent=false;
    EnumThreadWindows(tid,delegate(IntPtr h,IntPtr unused) {
      var c=new StringBuilder(100);GetClassName(h,c,100);
      uint pid;uint ownerThread=GetWindowThreadProcessId(h,out pid);
      if(c.ToString()=="Tao Thread Event Target" && ownerThread==tid && pid==expectedPid) {
        sent=PostMessage(h,paint?0x000Fu:0u,IntPtr.Zero,IntPtr.Zero);
        return false;
      }
      return true;
    },IntPtr.Zero);
    return sent;
  }
  [DllImport("user32.dll",EntryPoint="GetWindowLongW")] static extern int GetWindowLong(IntPtr h,int idx);
  [DllImport("user32.dll")] static extern IntPtr GetDesktopWindow();
  [DllImport("user32.dll")] static extern IntPtr GetProcessWindowStation();
  [DllImport("user32.dll",EntryPoint="GetUserObjectInformationW")] static extern bool GetInfo(IntPtr obj,int type,[Out] uint[] data,int length,out int needed);
  public static string Station() {
    var flags=new uint[3];int needed;bool ok=GetInfo(GetProcessWindowStation(),1,flags,12,out needed);
    return "stationVisible="+(ok?((flags[2]&1)!=0).ToString():"unknown")+" desktopVisible="+IsWindowVisible(GetDesktopWindow());
  }
  public static string[] Read(uint tid) {
    var rows=new List<string>();
    EnumThreadWindows(tid,delegate(IntPtr h,IntPtr unused) {
      var c=new StringBuilder(160);var t=new StringBuilder(160);
      GetClassName(h,c,160);GetWindowText(h,t,160);
      rows.Add(c+"|"+t+"|visible="+IsWindowVisible(h)+"|styleVisible="+((GetWindowLong(h,-16)&0x10000000)!=0)+"|hung="+IsHungAppWindow(h));return true;
    },IntPtr.Zero);
    return rows.ToArray();
  }
}
"@
Write-Output "account=$(whoami) session=$((Get-Process -Id $PID).SessionId) interactive=$([Environment]::UserInteractive)"
Write-Output ([OwnedWindowProbe]::Station())
foreach ($pair in @(@('setup','tests::actual_setup_failures_exit_and_rebind'),@('lifecycle','tests::lifecycle::actual_lifecycle_faults_retain_custody'))) {
  $tag,$filter=$pair
  if($LifecycleOnly -and $tag -ne "lifecycle"){continue}
  if($Pulse -ne "None" -and $tag -ne "setup"){continue}
  $notified=@{}
  $proc=Start-Process -FilePath $exe -ArgumentList @('--exact',$filter,'--nocapture') -WorkingDirectory "$src/crates/kiki-desktop" -PassThru -NoNewWindow -RedirectStandardOutput "$OutDir/$tag.out" -RedirectStandardError "$OutDir/$tag.err"
  $seen=@{}; $timer=[Diagnostics.Stopwatch]::StartNew()
  while (!$proc.HasExited -and $timer.Elapsed.TotalSeconds -lt 90) {
    foreach ($child in @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id)" | Where-Object Name -eq (Split-Path $exe -Leaf))) {
      $cp=Get-Process -Id $child.ProcessId -EA SilentlyContinue
      if (!$cp) {continue}
      $wins=@(foreach ($th in $cp.Threads) { [OwnedWindowProbe]::Read($th.Id) }) | Sort-Object
      if($Pulse -ne "None" -and !$notified.ContainsKey($cp.Id) -and ((Get-Date)-$cp.StartTime).TotalSeconds -gt 3) {
        foreach($th in $cp.Threads) {
          if([OwnedWindowProbe]::NotifyOwnedTao($th.Id,$cp.Id,$Pulse -eq "Paint")) {
            $notified[$cp.Id]=$true
            Write-Output "sent=$Pulse elapsed=$($timer.Elapsed.TotalSeconds) child=$($cp.Id)"
            break
          }
        }
      }
      $state=$wins -join '; '
      if (!$seen.ContainsKey($cp.Id) -or $seen[$cp.Id] -ne $state) {
        Write-Output "$tag $([math]::Round($timer.Elapsed.TotalSeconds,2))s child=$($cp.Id) $state"
        $seen[$cp.Id]=$state
      }
    }
    Start-Sleep -Milliseconds 160
  }
  if (!$proc.HasExited) {throw "Harness exceeded observation deadline"}
  $proc.WaitForExit()
  Write-Output "$tag exit=$($proc.ExitCode)"
  Get-Content "$OutDir/$tag.out","$OutDir/$tag.err" | Select-String 'test result:|stage=|panicked at|did not exit|status was not revealed' | ForEach-Object Line
}
