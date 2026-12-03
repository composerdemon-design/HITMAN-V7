<#
  HITMAN-X local launcher (2026-12-03, the user: "i want this added as the local launcher i dont want it to be
  enforced"). A window in the startup panel's style with two choices, then Play:
    - Preload shaders: the warm-up list (early-keys.txt) is made while the title starts. Off = play.ps1 -NoWarmup.
    - Frame generation 2x. Off = play.ps1 -NoFG.
  Play runs THIS folder's play.ps1 (its settings, cache, save copy and logs unchanged) with those two switches only.
  In the tester kit (this file in tools\, no play.ps1 beside it) Play runs ..\Play-V7.cmd [fg] [nowarmup nopanel]
  in its own console window instead; Play-V7.cmd starts the panel itself.
  With preload on, the progress panel (startup-panel.ps1) follows the start: from the progress line when the exe
  writes one (VICTORY_STARTUP_PROGRESS), else from the run's log. Nothing here is forced: play.ps1 alone starts as before.
  The choices are remembered in %APPDATA%\HITMAN-X\launcher.json.
    -DryRun          show the window, print what Play would run, start nothing
    -Snapshot <png>  save a picture of the window and exit (tests)
    -Play <ps1>      run this script instead of play.ps1 (tests: a stand-in that starts no game)
    -AutoPlay        press Play as soon as the window shows (tests)
  Every step and any error goes to %TEMP%\HITMAN-X\launcher.log; an error also shows in the window.
#>
param([switch]$DryRun, [string]$Snapshot = '', [string]$Play = '', [switch]$AutoPlay)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$here = $PSScriptRoot
# Two homes: a build folder with play.ps1 (this PC's master), or the tester kit's tools\ folder, where Play-V7.cmd
# one level up starts the game and its own panel (fg / nowarmup / nopanel are passed to it).
$kitCmd = Join-Path (Split-Path $here) 'Play-V7.cmd'
$kit = (-not $Play) -and -not (Test-Path (Join-Path $here 'play.ps1')) -and (Test-Path $kitCmd)
$root = if ($kit) { Split-Path $here } else { $here }
$play = if ($Play) { $Play } else { Join-Path $here 'play.ps1' }
$keysFile = Join-Path $root 'early-keys.txt'
$keyCount = if (Test-Path $keysFile) { @(Get-Content $keysFile | Where-Object { $_.Trim() -and -not $_.StartsWith('#') }).Count } else { 0 }
$logFile = Join-Path $env:TEMP 'HITMAN-X\launcher.log'
function Write-Log([string]$text) {
    try { New-Item -ItemType Directory -Force (Split-Path $logFile) | Out-Null; Add-Content -LiteralPath $logFile ("{0:yyyy-MM-dd HH:mm:ss.fff} [{1}] {2}" -f (Get-Date), $PID, $text) } catch { }
}
Write-Log "launcher open (play: $play)"
$exe = if ($kit) { Join-Path $root 'target\release\victory.exe' } else { Join-Path $here 'victory-fg.exe' }
$preloadHint = if ($keyCount) { '({0:N0} pipelines while the title starts)' -f $keyCount } else { '(no early-keys.txt here: nothing to preload)' }
$footer = if ($kit) { 'Play-V7.cmd in this kit: its settings and cache as always' } else { 'play.ps1 in this folder: settings, cache and save copy as always' }
$prefsFile = Join-Path $env:APPDATA 'HITMAN-X\launcher.json'
$prefs = @{ preload = $true; fg = $true }
if (Test-Path $prefsFile) { try { $j = Get-Content $prefsFile -Raw | ConvertFrom-Json; $prefs.preload = [bool]$j.preload; $prefs.fg = [bool]$j.fg } catch { } }
# Does this exe report startup progress? (the name of its switch is in the program)
$reports = (Test-Path $exe) -and [bool](Select-String -LiteralPath $exe -Pattern 'VICTORY_STARTUP_PROGRESS' -SimpleMatch -Quiet -Encoding Default)

function Get-Colour([string]$hex) { [System.Drawing.ColorTranslator]::FromHtml($hex) }
$c = @{
    page = Get-Colour '#181b19'; edge = Get-Colour '#434742'; bar = Get-Colour '#121513'; barText = Get-Colour '#c8ccc5'
    red = Get-Colour '#ff6156'; white = Get-Colour '#f6f3eb'; heroA = Get-Colour '#242924'; heroB = Get-Colour '#161917'
    heroLine = Get-Colour '#40443d'; edition = Get-Colour '#c6cdc0'; dim = Get-Colour '#bfc5bc'; button = Get-Colour '#9a9f95'
}
$fonts = @{
    mono = New-Object System.Drawing.Font('Consolas', 9.0); monoBold = New-Object System.Drawing.Font('Consolas', 9.0, [System.Drawing.FontStyle]::Bold)
    hero = New-Object System.Drawing.Font('Arial Black', 60.0); edition = New-Object System.Drawing.Font('Consolas', 10.5, [System.Drawing.FontStyle]::Bold)
    option = New-Object System.Drawing.Font('Segoe UI', 15.0); note = New-Object System.Drawing.Font('Consolas', 9.5)
    play = New-Object System.Drawing.Font('Segoe UI', 15.0, [System.Drawing.FontStyle]::Bold)
}
$status = if ($reports) { 'Preload progress is shown while the game starts' } else { 'Preload progress is read from the game log (this exe writes no progress line)' }
$optPreload = New-Object System.Drawing.Rectangle(56, 262, 420, 34)
$optFg = New-Object System.Drawing.Rectangle(56, 312, 420, 34)
$playRect = New-Object System.Drawing.Rectangle(620, 268, 154, 62)
$closeRect = New-Object System.Drawing.Rectangle(724, 428, 78, 30)

$form = New-Object System.Windows.Forms.Form
$form.Text = 'HITMAN-X Launcher'; $form.FormBorderStyle = 'None'; $form.StartPosition = 'CenterScreen'
$form.ClientSize = New-Object System.Drawing.Size(830, 470); $form.BackColor = $c.page; $form.KeyPreview = $true
$form.GetType().GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance').SetValue($form, $true)

function Draw-Spaced($g, [string]$text, $font, $brush, [float]$x, [float]$y, [float]$gap) {
    foreach ($ch in $text.ToCharArray()) {
        $s = [string]$ch
        $g.DrawString($s, $font, $brush, $x, $y, [System.Drawing.StringFormat]::GenericTypographic)
        $x += $g.MeasureString($s, $font, 1000, [System.Drawing.StringFormat]::GenericTypographic).Width + $gap
    }
}
function Draw-Option($g, $rect, [string]$label, [string]$hint, [bool]$on) {
    $box = New-Object System.Drawing.Rectangle($rect.X, ($rect.Y + 6), 20, 20)
    $g.DrawRectangle((New-Object System.Drawing.Pen($c.button, 1.5)), $box)
    if ($on) { $g.FillRectangle((New-Object System.Drawing.SolidBrush($c.red)), ($box.X + 4), ($box.Y + 4), 13, 13) }
    $g.DrawString($label, $fonts.option, (New-Object System.Drawing.SolidBrush($c.white)), ($rect.X + 32), $rect.Y)
    $lw = $g.MeasureString($label, $fonts.option).Width
    $g.DrawString($hint, $fonts.note, (New-Object System.Drawing.SolidBrush($c.dim)), ($rect.X + 40 + $lw), ($rect.Y + 9))
}

$form.Add_Paint({
    param($s, $e)
    $g = $e.Graphics; $g.SmoothingMode = 'AntiAlias'; $g.TextRenderingHint = 'AntiAliasGridFit'
    $w = $form.ClientSize.Width; $h = $form.ClientSize.Height
    $b = { param($col) New-Object System.Drawing.SolidBrush($col) }
    $g.FillRectangle((& $b $c.bar), 0, 0, $w, 46)
    Draw-Spaced $g 'HITMAN-X' $fonts.monoBold (& $b $c.red) 28 15 2.5
    $t = 'LOCAL LAUNCHER'; $g.DrawString($t, $fonts.mono, (& $b $c.barText), $w - 28 - $g.MeasureString($t, $fonts.mono).Width, 15)
    $hero = New-Object System.Drawing.Rectangle(0, 46, $w, 190)
    $g.FillRectangle((New-Object System.Drawing.Drawing2D.LinearGradientBrush($hero, $c.heroA, $c.heroB, 25.0)), $hero)
    $stripe = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(36, 129, 139, 125), 1)
    for ($x = $w - 230; $x -lt $w + 120; $x += 8) { $g.DrawLine($stripe, $x, 46, $x - 55, 236) }
    $g.DrawLine((New-Object System.Drawing.Pen($c.heroLine)), 0, 236, $w, 236)
    $g.DrawString('HITMAN', $fonts.hero, (& $b $c.white), 52, 70)
    $hw = $g.MeasureString('HITMAN', $fonts.hero).Width
    $g.DrawString('-X', $fonts.hero, (& $b $c.red), 52 + $hw - 28, 70)
    Draw-Spaced $g 'ENHANCED / V7.1' $fonts.edition (& $b $c.edition) 60 186 6
    Draw-Option $g $optPreload 'Preload shaders' $preloadHint $prefs.preload
    Draw-Option $g $optFg 'Frame generation 2x' '(DLSS Quality either way)' $prefs.fg
    $g.FillRectangle((& $b $c.red), $playRect)
    $pt = 'PLAY'; $ps = $g.MeasureString($pt, $fonts.play)
    $g.DrawString($pt, $fonts.play, (& $b $c.white), $playRect.X + ($playRect.Width - $ps.Width) / 2, $playRect.Y + ($playRect.Height - $ps.Height) / 2)
    $g.DrawString($script:status, $fonts.note, (& $b $c.dim), 56, 372)
    $g.FillRectangle((& $b $c.bar), 0, $h - 58, $w, 58)
    $g.DrawString($footer, $fonts.mono, (& $b $c.barText), 28, $h - 36)
    $g.DrawRectangle((New-Object System.Drawing.Pen($c.button)), $closeRect)
    $g.DrawString('Close', $fonts.note, (& $b $c.white), $closeRect.X + 16, $closeRect.Y + 7)
    $g.DrawRectangle((New-Object System.Drawing.Pen($c.edge)), 0, 0, $w - 1, $h - 1)
})

$busy = $false
function Start-Game {
    if ($script:busy) { return }
    $script:busy = $true
    try { Invoke-Start }
    catch {
        Write-Log "ERROR: $($_.Exception.Message) $($_.InvocationInfo.PositionMessage)"
        $script:status = "Error: $($_.Exception.Message)  (see $logFile)"
        $form.Invalidate()
    }
    finally { $script:busy = $false }
}
function Invoke-Start {
    Write-Log "play pressed (preload=$($prefs.preload) fg=$($prefs.fg) reports=$reports)"
    New-Item -ItemType Directory -Force (Split-Path $prefsFile) | Out-Null
    @{ preload = $prefs.preload; fg = $prefs.fg } | ConvertTo-Json | Set-Content -LiteralPath $prefsFile -Encoding UTF8
    if ($kit) {
        # The kit: Play-V7.cmd in its own console window (it stays there while the game runs and starts the panel itself).
        $kitArgs = @(); if ($prefs.fg) { $kitArgs += 'fg' }; if (-not $prefs.preload) { $kitArgs += @('nowarmup', 'nopanel') }
        $what = ('Play-V7.cmd ' + ($kitArgs -join ' ')).Trim()
        if ($DryRun) { Write-Output "would run: $what"; Write-Log "dry run, would run: $what"; $form.Close(); return }
        Write-Log "running $what"
        $p = Start-Process cmd.exe -WorkingDirectory $root -PassThru -ArgumentList ('/c ""' + $kitCmd + '" ' + ($kitArgs -join ' ') + ' || pause"')
        Write-Log "Play-V7.cmd started, cmd pid $($p.Id)"
        Write-Log 'launcher closes'
        $form.Close(); return
    }
    $more = @{}
    $progress = $null
    if ($prefs.preload -and $reports) {
        $dir = Join-Path $env:TEMP 'HITMAN-X'
        New-Item -ItemType Directory -Force $dir | Out-Null
        Get-ChildItem $dir -Filter 'startup-*' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
        $progress = Join-Path $dir ("startup-{0:MMdd-HHmmss}.txt" -f (Get-Date))
        $more.VICTORY_STARTUP_PROGRESS = $progress
    }
    $what = "play.ps1$(if (-not $prefs.preload) { ' -NoWarmup' })$(if (-not $prefs.fg) { ' -NoFG' })$(if ($progress) { " -More @{VICTORY_STARTUP_PROGRESS=$progress}" })"
    if ($DryRun) { Write-Output "would run: $what"; Write-Log "dry run, would run: $what"; $form.Close(); return }
    $script:status = 'Starting the game...'; $form.Invalidate(); $form.Update()
    Write-Log "running $what"
    # play.ps1 runs as it does on its own: its small errors (an old folder still locked) do not stop the start.
    $ErrorActionPreference = 'Continue'
    $out =& $play -NoWarmup:(-not $prefs.preload) -NoFG:(-not $prefs.fg) -More $more 6>&1 | Out-String
    Write-Log ("play.ps1 said: " + (($out -split "`r?`n" | Where-Object { $_.Trim() }) -join ' | '))
    $gamePid = if ($out -match 'pid (\d+)') { [int]$Matches[1] } else { 0 }
    if ($gamePid -eq 0) {
        $script:status = 'Not started: ' + (($out -split "`n" | Where-Object { $_.Trim() }) | Select-Object -Last 1)
        $form.Invalidate(); return
    }
    if ($prefs.preload) {
        # The progress line when the exe writes one, else the game's log (play.ps1 prints "pid N  logs <run folder>").
        $runDir = if ($out -match 'logs (.+?)\s*(\r?\n|$)') { $Matches[1].Trim() } else { '' }
        $file = if ($progress) { $progress } else { Join-Path $env:TEMP 'HITMAN-X\no-progress-line.txt' }
        # The panel's trace (window visible, every state it showed, its exit) goes to %TEMP%\HITMAN-X\panel-trace.txt.
        $panelArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$here\startup-panel.ps1`"", '-Progress', "`"$file`"",
            '-GamePid', $gamePid, '-ProcessName', 'victory-fg')
        if ($runDir) { $panelArgs += @('-Log', "`"$runDir\victory-err.log`"") }
        Write-Log "panel: powershell $($panelArgs -join ' ')"
        $panelArgs += @('-Trace', "`"$env:TEMP\HITMAN-X\panel-trace.txt`"")
        Remove-Item "$env:TEMP\HITMAN-X\panel-trace.txt" -Force -ErrorAction SilentlyContinue
        $panel = Start-Process powershell -WindowStyle Hidden -ArgumentList $panelArgs -PassThru
        Write-Log "panel started, pid $($panel.Id)"
    }
    Write-Log 'launcher closes'
    $form.Close()
}

$form.Add_MouseClick({
    param($s, $e)
    if ($optPreload.Contains($e.Location)) { $prefs.preload = -not $prefs.preload; $form.Invalidate() }
    elseif ($optFg.Contains($e.Location)) { $prefs.fg = -not $prefs.fg; $form.Invalidate() }
    elseif ($playRect.Contains($e.Location)) { Start-Game }
    elseif ($closeRect.Contains($e.Location)) { $form.Close() }
})
$form.Add_KeyDown({ param($s, $e) if ($e.KeyCode -eq 'Escape') { $form.Close() } elseif ($e.KeyCode -eq 'Enter') { Start-Game } })
$drag = $null
$form.Add_MouseDown({ param($s, $e) if ($e.Y -lt 46) { $script:drag = $e.Location } })
$form.Add_MouseMove({ param($s, $e) if ($script:drag) { $form.Location = New-Object System.Drawing.Point(($form.Left + $e.X - $script:drag.X), ($form.Top + $e.Y - $script:drag.Y)) } })
$form.Add_MouseUp({ $script:drag = $null })

$form.Add_Shown({
    # Started from a shortcut or beside another window, the launcher may open behind it: bring it to the front once.
    $form.TopMost = $true; $form.Activate(); $form.TopMost = $false
    Write-Log 'window shown'
    if ($AutoPlay) { Start-Game }
})
$form.Add_FormClosed({ Write-Log 'window closed' })
if ($Snapshot) {
    $form.Add_Shown({
        $bmp = New-Object System.Drawing.Bitmap($form.ClientSize.Width, $form.ClientSize.Height)
        $form.DrawToBitmap($bmp, (New-Object System.Drawing.Rectangle(0, 0, $bmp.Width, $bmp.Height)))
        $bmp.Save($Snapshot, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose(); $form.Close()
    })
}
[void]$form.ShowDialog()
