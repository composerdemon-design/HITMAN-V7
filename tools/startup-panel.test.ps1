<#
  Tests tools\startup-panel.ps1 with mocked progress, no game needed:
  cached, zero-work, partial (quiet hand-over), failed pipelines, the game ending
  early, another run's file, and a game that never starts.
  A short-lived PowerShell process stands in for the game. Each case checks the
  panel's exit code and what it showed (its -Trace lines), and keeps one picture
  per change of what it showed in -Out\<case>\.

    powershell -NoProfile -ExecutionPolicy Bypass -File tools\startup-panel.test.ps1 [-Out <folder>] [-Only <case>]
#>
param([string]$Out = (Join-Path $env:TEMP 'startup-panel-test'), [string]$Only = '')
$ErrorActionPreference = 'Stop'
$panel = Join-Path $PSScriptRoot 'startup-panel.ps1'
$failures = 0

function Start-FakeGame([int]$seconds) {
    Start-Process powershell -ArgumentList '-NoProfile', '-Command', "Start-Sleep -Seconds $seconds" -WindowStyle Hidden -PassThru
}

function Write-Progress-Line([string]$file, [int]$gamePid, $total, [int]$started, [int]$ready, [int]$failed, [int]$frames, [int]$idle) {
    $line = "v=1 pid=$gamePid total=$total started=$started ready=$ready failed=$failed frames=$frames idle_ms=$idle ms=0"
    [IO.File]::WriteAllText("$file.tmp", "$line`n")
    Move-Item -LiteralPath "$file.tmp" -Destination $file -Force
}

function Invoke-Case([string]$name, [int]$expectExit, [string[]]$mustShow, [string[]]$mustNotShow, [scriptblock]$drive, [int]$gameSeconds = 30, [int]$gamePid = 0, [int]$startTimeoutMs = 60000) {
    if ($Only -and $Only -ne $name) { return }
    $dir = Join-Path $Out $name
    if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
    New-Item -ItemType Directory -Force $dir | Out-Null
    $file = Join-Path $dir 'progress.txt'; $trace = Join-Path $dir 'trace.txt'
    $game = if ($gamePid -eq 0) { Start-FakeGame $gameSeconds } else { $null }
    $watch = if ($game) { $game.Id } else { $gamePid }
    $p = Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$panel`"", '-Progress', "`"$file`"", '-GamePid', $watch,
        '-SettleMs', 1500, '-MaxMs', 6000, '-StartTimeoutMs', $startTimeoutMs, '-Trace', "`"$trace`"", '-SnapshotDir', "`"$dir`"", '-NoTopMost')
    Start-Sleep -Milliseconds 1500   # the window is up and has drawn its first state
    if ($drive) { & $drive $file $watch $game }
    if (-not $p.WaitForExit(30000)) { $p.Kill(); $code = 'timeout' } else { $code = $p.ExitCode }
    if ($game -and -not $game.HasExited) { $game.Kill() }
    $shown = if (Test-Path $trace) { Get-Content $trace -Raw } else { '' }
    $problems = @()
    if ("$code" -ne "$expectExit") { $problems += "exit $code, expected $expectExit" }
    foreach ($m in $mustShow) { if ($shown -notlike "*$m*") { $problems += "never showed '$m'" } }
    foreach ($m in $mustNotShow) { if ($shown -like "*$m*") { $problems += "showed '$m'" } }
    if (Test-Path $file) { $problems += 'progress file left behind' }
    if ($problems) { $script:failures++; Write-Output "FAIL $name : $($problems -join '; ')"; Write-Output $shown }
    else { Write-Output "ok   $name (exit $code, $((Get-ChildItem $dir -Filter *.png).Count) pictures)" }
}

# Cached: the list is read, then everything is ready at once (cache hits).
Invoke-Case 'cached' 0 @('Preparing shaders...', 'Waiting for the game', 'Shader warm-up complete', '100%', '1,966 / 1,966') @('failed', 'Handing over') {
    param($f, $id) Start-Sleep -Milliseconds 400
    Write-Progress-Line $f $id '-' 0 0 0 1 0; Start-Sleep -Milliseconds 600
    Write-Progress-Line $f $id 1966 1966 1966 0 3 0
}

# Zero work: no list, so the panel moves on at once.
Invoke-Case 'zero-work' 0 @('No shader warm-up needed') @('%', 'complete') {
    param($f, $id) Write-Progress-Line $f $id 0 0 0 0 1 0
}

# Partial: waves of starts; one listed key is never created; the warm-up goes quiet with frames shown.
Invoke-Case 'partial' 0 @('Preparing shaders', '37%', '1,965 / 1,966', 'Handing over to the game', 'the rest are made in the game', '99%') @('complete', 'finished') {
    param($f, $id)
    Write-Progress-Line $f $id 1966 752 0 0 5 0; Start-Sleep -Milliseconds 500
    Write-Progress-Line $f $id 1966 752 735 0 40 100; Start-Sleep -Milliseconds 500
    Write-Progress-Line $f $id 1966 1965 1500 0 300 100; Start-Sleep -Milliseconds 500
    Write-Progress-Line $f $id 1966 1965 1965 0 400 200; Start-Sleep -Milliseconds 500
    Write-Progress-Line $f $id 1966 1965 1965 0 500 1700
}

# Failed: some listed pipelines are refused; ready alone counts toward the percentage.
Invoke-Case 'failed' 0 @('Shader warm-up finished', '96%', '1,900 / 1,966', '66 failed') @('complete', '100%') {
    param($f, $id)
    Write-Progress-Line $f $id 1966 1000 900 10 20 0; Start-Sleep -Milliseconds 500
    Write-Progress-Line $f $id 1966 1966 1900 66 90 0
}

# The game ends early: never a finished warm-up; the exit code is named.
Invoke-Case 'early-exit' 2 @('40%', 'The game closed before its shaders were ready', 'exit code') @('complete', 'Handing over') {
    param($f, $id, $game)
    Write-Progress-Line $f $id 1966 900 800 0 10 0; Start-Sleep -Milliseconds 500
    $game.Kill()
}

# Another run's file (other pid) is not read: the bar stays indeterminate.
Invoke-Case 'stale-file' 2 @('Preparing shaders...', 'Warm-up not started') @('%', 'complete') {
    param($f, $id, $game)
    Write-Progress-Line $f 4 1966 1966 1966 0 3 0; Start-Sleep -Milliseconds 1200
    $game.Kill()
}

# No listed pipeline is created (keys from other settings): quiet with nothing started.
Invoke-Case 'none-matched' 0 @('0%', '0 / 1,966', 'Handing over to the game') @('complete', 'finished') {
    param($f, $id)
    Write-Progress-Line $f $id 1966 0 0 0 30 200; Start-Sleep -Milliseconds 500
    Write-Progress-Line $f $id 1966 0 0 0 90 1700
}

# A started pipeline never finishes: handed over after MaxMs (6 s here), never "complete".
Invoke-Case 'stuck' 0 @('50%', 'Handing over to the game') @('complete', 'finished') {
    param($f, $id)
    Write-Progress-Line $f $id 1966 1000 983 0 30 0
}

# The game never starts.
Invoke-Case 'not-started' 3 @('The game did not start') @('%') -gamePid 999999 -startTimeoutMs 1500 -drive $null

if ($failures) { Write-Output "$failures case(s) failed"; exit 1 }
Write-Output 'all cases passed'
