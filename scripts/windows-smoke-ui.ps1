# Windows PowerShell 5.1. This driver only operates on windows owned by the test copy.
param([string]$Step, [string]$Root)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class SmokeDesktop {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, IntPtr extra);
}
"@
[void][SmokeDesktop]::SetProcessDPIAware()
$desktop = [Windows.Automation.AutomationElement]::RootElement
$all = [Windows.Automation.Condition]::TrueCondition
$descendants = [Windows.Automation.TreeScope]::Descendants
$exe = Join-Path $Root 'AskHuman.exe'
$project = Join-Path $Root '目录 Project'

function Get-TestProcess {
  Get-Process AskHuman -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
}

# Each expectation has a deadline. Never click a control that has not been located.
function Wait-For($label, [scriptblock]$query) {
  $clock = [Diagnostics.Stopwatch]::StartNew()
  do {
    $result = & $query
    if ($result) { return $result }
    Start-Sleep -Milliseconds 150
  } while ($clock.Elapsed.TotalSeconds -lt 12)
  throw "Timed out waiting for $label"
}

function Get-TestWindow($title) {
  Wait-For $title {
    $ids = @(Get-TestProcess | ForEach-Object { $_.Id })
    $desktop.FindAll([Windows.Automation.TreeScope]::Children, $all) |
      Where-Object { $_.Current.ProcessId -in $ids -and $_.Current.Name -eq $title } |
      Select-Object -First 1
  }
}

function Find-Control($pattern) {
  Wait-For $pattern {
    $window.FindAll($descendants, $all) |
      Where-Object { $_.Current.Name -match $pattern -and !$_.Current.IsOffscreen } |
      Select-Object -First 1
  }
}

function Focus-Window {
  $handle = $window.Current.NativeWindowHandle
  [void][SmokeDesktop]::SetForegroundWindow($handle)
  if ([SmokeDesktop]::GetForegroundWindow().ToInt32() -ne $handle) {
    throw 'The test window lost focus. Run in an unlocked interactive session.'
  }
}

function Click-Control($control) {
  $bounds = $control.Current.BoundingRectangle
  if ($bounds.IsEmpty) { throw 'Control is not visible' }
  [void][SmokeDesktop]::SetCursorPos($bounds.X + $bounds.Width / 2, $bounds.Y + $bounds.Height / 2)
  [SmokeDesktop]::mouse_event(2, 0, 0, 0, 0)
  [SmokeDesktop]::mouse_event(4, 0, 0, 0, 0)
}

function Press-Control($pattern) {
  Focus-Window
  $control = Find-Control $pattern
  Focus-Window
  Click-Control $control
}

function Test-CopyPath {
  $clipboard = [Windows.Forms.Clipboard]
  $original = $clipboard::GetDataObject()
  $backup = New-Object Windows.Forms.DataObject
  if ($original) {
    foreach ($format in $original.GetFormats($false)) {
      $data = $original.GetData($format, $false)
      if ($null -ne $data) { $backup.SetData($format, $false, $data) }
    }
  }
  try {
    Press-Control '^项目操作$'
    Press-Control '^复制路径$'
    Wait-For 'copied drive path' { $clipboard::GetText() -ceq $project } | Out-Null
  } finally {
    if ($clipboard::GetText().Contains((Split-Path $Root -Leaf))) {
      if ($original) { $clipboard::SetDataObject($backup, $true) } else { $clipboard::Clear() }
    }
  }
}

function Test-Tray {
  if (Get-Process AskHuman -ErrorAction SilentlyContinue | Where-Object { $_.Path -ne $exe }) {
    Write-Output 'SKIP tray identity (another AskHuman instance is running)'
    return
  }
  $explorer = @(Get-Process explorer | ForEach-Object { $_.Id })
  function Get-TrayButtons {
    foreach ($pane in $desktop.FindAll([Windows.Automation.TreeScope]::Children, $all)) {
      if ($pane.Current.ProcessId -notin $explorer) { continue }
      $pane.FindAll($descendants, $all) | Where-Object {
        !$_.Current.IsOffscreen -and $_.Current.Name -match '显示隐藏的图标|Show hidden icons|AskHuman —'
      }
    }
  }
  $buttons = Get-TrayButtons
  $expand = $buttons | Where-Object { $_.Current.Name -match '显示隐藏的图标|Show hidden icons' } | Select-Object -First 1
  if (!($buttons.Current.Name -match 'AskHuman —') -and $expand) {
    Click-Control $expand
    try {
      Wait-For 'AskHuman tray icon' { (Get-TrayButtons).Current.Name -match 'AskHuman —' } | Out-Null
    } finally {
      Click-Control $expand
    }
  } elseif (!($buttons.Current.Name -match 'AskHuman —')) {
    throw 'No AskHuman tray icon'
  }
  Write-Output 'PASS system tray icon'
}

try {
  switch ($Step) {
    'Preview' {
      $window = Get-TestWindow 'AskHuman'
      Press-Control '^中文 附件\.md$'
      Find-Control '^Windows 预览$' | Out-Null
      Press-Control '^正常收到$'
      Focus-Window
      [Windows.Forms.SendKeys]::SendWait('^{ENTER}')
    }
    'Text' {
      $window = Get-TestWindow 'AskHuman'
      Find-Control '^请填写测试文本$' | Out-Null
      Press-Control '^输入你的回复'
      [Windows.Forms.SendKeys]::SendWait('123456^{ENTER}')
    }
    'Mcp' {
      $window = Get-TestWindow 'AskHuman'
      Press-Control '^收到并确认$'
      Press-Control '^发送'
    }
    'Settings' {
      $window = Get-TestWindow 'AskHuman 设置'
      Find-Control '^概览$' | Out-Null
    }
    'History' {
      $window = Get-TestWindow 'AskHuman 历史记录'
      Find-Control '^Windows MCP smoke$' | Out-Null
      Find-Control '^请选择测试结果$' | Out-Null
    }
    { $_ -in @('Single', 'Merged') } {
      $window = Get-TestWindow 'AskHuman Agent 状态'
      $sessions = if ($Step -eq 'Single') { 1 } else { 2 }
      Find-Control '^目录 Project\s+项目待办$' | Out-Null
      # The sessions are the rows under the project head; a second spelling of the path would bring a second head.
      $sidebar = Find-Control '^Agent 状态$'
      Wait-For "$sessions sessions in the sidebar" {
        @($sidebar.FindAll($descendants, $all) |
          Where-Object { $_.Current.ControlType.ProgrammaticName -eq 'ControlType.ListItem' }).Count -eq $sessions
      } | Out-Null
      $names = $sidebar.FindAll($descendants, $all).Current.Name
      if (@($names -match '^目录 Project').Count -ne 1 -or $names -match '最近项目') {
        throw 'Duplicate project in sidebar'
      }
    }
    'Todos' {
      $window = Get-TestWindow 'AskHuman 待办'
      $displayPath = $project.Replace($env:USERPROFILE + '\', '~\')
      Find-Control ('^' + [regex]::Escape($displayPath) + '$') | Out-Null
      Test-CopyPath
      Press-Control '^标记完成$'
      Find-Control '本项目暂无待办' | Out-Null
    }
    'Tray' { Test-Tray }
    'Cleanup' {
      Wait-For 'isolated processes to exit' { !(Get-TestProcess) } | Out-Null
    }
    default { throw "Unknown smoke step $Step" }
  }
} catch {
  if ($window) {
    $window.FindAll($descendants, $all) | ForEach-Object {
      "$($_.Current.ControlType.ProgrammaticName) $($_.Current.Name)"
    } | Out-File (Join-Path $Root "$Step-ui.txt") -Encoding utf8
  }
  throw
}
