
param([string]$InFile, [string]$OutFile)
$ErrorActionPreference = 'Stop'
$req = Get-Content -Raw -Encoding UTF8 $InFile | ConvertFrom-Json
$result = @{ ok = $false }
try {
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class CrewroomWin {
  [DllImport("kernel32.dll")] public static extern bool FreeConsole();
  [DllImport("kernel32.dll")] public static extern bool AttachConsole(uint pid);
  [DllImport("kernel32.dll")] public static extern IntPtr GetConsoleWindow();
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint flags);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool attach);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  public static IntPtr ConsoleHost(uint pid) {
    FreeConsole();
    if (!AttachConsole(pid)) return IntPtr.Zero;
    IntPtr h = GetConsoleWindow();
    FreeConsole();
    if (h == IntPtr.Zero) return h;
    IntPtr root = GetAncestor(h, 3);
    if (root != IntPtr.Zero && root != h && IsWindowVisible(root)) return root;
    return IsWindowVisible(h) ? h : IntPtr.Zero;
  }
  public static uint Owner(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
  public static bool Front(IntPtr h) {
    if (IsIconic(h)) ShowWindow(h, 9);
    if (SetForegroundWindow(h)) return true;
    // Windows only lets the foreground app hand over focus; borrow its input queue for a moment.
    uint p;
    uint fg = GetWindowThreadProcessId(GetForegroundWindow(), out p);
    uint me = GetCurrentThreadId();
    AttachThreadInput(me, fg, true);
    BringWindowToTop(h);
    bool ok = SetForegroundWindow(h);
    AttachThreadInput(me, fg, false);
    return ok || GetForegroundWindow() == h;
  }
}
"@

$procs = @{}
foreach ($p in Get-CimInstance Win32_Process) { $procs[[int]$p.ProcessId] = $p }
$windows = @{}
foreach ($p in Get-Process | Where-Object { $_.MainWindowHandle -ne 0 }) { $windows[$p.Id] = $p }
$stop = @('explorer.exe', 'svchost.exe', 'services.exe', 'wininit.exe', 'winlogon.exe', 'sihost.exe', 'RuntimeBroker.exe')

function WindowFor([int]$id) {
  $n = 0
  while ($procs.ContainsKey($id) -and $n -lt 15) {
    $p = $procs[$id]
    if ($stop -contains $p.Name) { break }
    if ($windows.ContainsKey($id)) { return [IntPtr]$windows[$id].MainWindowHandle }
    $id = [int]$p.ParentProcessId; $n++
  }
  return [IntPtr]::Zero
}

function TitleScore($proc, $hints) {
  $t = [string]$proc.MainWindowTitle
  $s = 0
  foreach ($h in $hints) { if ($h -and $t -like "*$h*") { $s++ } }
  return $s
}

$hwnd = [IntPtr]::Zero
$how = ''
# 1. Known processes (live Claude Code pid) and processes started with this session's id.
$cands = @()
foreach ($p in $req.pids) { $cands += [int]$p }
if ($req.sessionId) {
  foreach ($p in $procs.Values) {
    if ($p.ProcessId -ne $PID -and $p.CommandLine -and $p.CommandLine.Contains($req.sessionId)) { $cands += [int]$p.ProcessId }
  }
}
# 2. A command-line tool running once, when nothing names the session.
# A process that is known to run a different conversation is never a guess for this one.
$others = @(); foreach ($p in $req.otherPids) { $others += [int]$p }
$guesses = @()
foreach ($name in $req.cliNames) {
  $running = @($procs.Values | Where-Object { $_.Name -ieq $name })
  if ($running.Count -eq 1 -and ($others -notcontains [int]$running[0].ProcessId)) { $guesses += [int]$running[0].ProcessId }
}
# A guessed process may be some other conversation (or this very one): only trust its window
# when the window title, or a Windows Terminal tab, names this session.
function NamesSession([IntPtr]$h) {
  $owner = [int][CrewroomWin]::Owner($h)
  $title = if ($windows.ContainsKey($owner)) { [string]$windows[$owner].MainWindowTitle } else { '' }
  foreach ($x in @($req.titleHints) + @($req.tabHints)) { if ($x -and $title -like "*$x*") { return $true } }
  $ownerName = if ($procs.ContainsKey($owner)) { $procs[$owner].Name } else { '' }
  if ($ownerName -ieq 'WindowsTerminal.exe' -and $req.tabHints) {
    try {
      $root = [System.Windows.Automation.AutomationElement]::FromHandle($h)
      $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)
      foreach ($t in $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)) {
        foreach ($hint in $req.tabHints) { if ($hint -and $t.Current.Name -like "*$hint*") { return $true } }
      }
    } catch {}
  }
  return $false
}
foreach ($c in $cands) {
  $hwnd = WindowFor $c
  if ($hwnd -ne [IntPtr]::Zero) { $how = 'process'; break }
  $hwnd = [CrewroomWin]::ConsoleHost([uint32]$c)
  if ($hwnd -ne [IntPtr]::Zero) { $how = 'console'; break }
}
if ($hwnd -eq [IntPtr]::Zero) {
  foreach ($c in $guesses) {
    $h = WindowFor $c
    if ($h -ne [IntPtr]::Zero) { $how = 'process' } else { $h = [CrewroomWin]::ConsoleHost([uint32]$c); $how = 'console' }
    if ($h -ne [IntPtr]::Zero -and (NamesSession $h)) { $hwnd = $h; break }
  }
  if ($hwnd -eq [IntPtr]::Zero) { $how = '' }
}
# 3. The app the session was started in, preferring a window whose title names the project.
if ($hwnd -eq [IntPtr]::Zero) {
  $best = $null; $bestScore = -1
  foreach ($name in $req.appNames) {
    foreach ($p in Get-Process -Name $name -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 }) {
      $s = TitleScore $p $req.titleHints
      if ($s -gt $bestScore) { $best = $p; $bestScore = $s }
    }
  }
  if ($best) { $hwnd = [IntPtr]$best.MainWindowHandle; $how = 'app' }
}

if ($hwnd -ne [IntPtr]::Zero) {
  $ownerPid = [int][CrewroomWin]::Owner($hwnd)
  $ownerName = if ($procs.ContainsKey($ownerPid)) { $procs[$ownerPid].Name } else { '' }
  $result.ok = $true
  $result.front = [CrewroomWin]::Front($hwnd)
  $result.how = $how
  $result.app = $ownerName
  # Windows Terminal keeps several sessions as tabs; pick the one titled after the session.
  if ($ownerName -ieq 'WindowsTerminal.exe' -and $req.tabHints) {
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    $cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)
    foreach ($hint in $req.tabHints) {
      if (-not $hint) { continue }
      $tab = $null
      foreach ($t in $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)) { if ($t.Current.Name -like "*$hint*") { $tab = $t; break } }
      if ($tab) {
        $tab.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
        $result.tab = $tab.Current.Name
        break
      }
    }
  }
}
} catch {
  $result.error = $_.Exception.Message
}
$result | ConvertTo-Json -Compress | Out-File -Encoding utf8 $OutFile
