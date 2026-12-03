<#
.SYNOPSIS
  HITMAN-X startup panel: shows the pipeline warm-up while the game starts.

.DESCRIPTION
  Play-V7.cmd starts this window just before the game and gives the game the
  same -Progress file through VICTORY_STARTUP_PROGRESS. The game writes one line
  there (crates/victory-gpu/src/startup.rs):

    v=1 pid=<pid> total=<n|-> started=<n> ready=<n> failed=<n> frames=<n> idle_ms=<n> ms=<n>

  The window never holds the game up: the game starts at once and runs under it.
  What it shows:
  - "Preparing shaders..." and a moving bar until the game has read its list (total).
  - Then the percentage and "ready / total pipelines ready" (integer percent,
    ready only: a started pipeline is not a ready one; cache hits count as ready).
  - It closes when every listed pipeline is ready or failed, or when the warm-up
    has gone quiet with the game showing frames for QuietMs (45 s; the rest are
    made in the game as they are first drawn), after MaxMs at the latest, right
    away when there is no list, or with Hide/Esc. QuietMs is long on purpose: the
    title pauses while it loads (22 s with 1,244 of 1,966 started and all made, in
    the 2026-12-03 03:36 start), and a 10 s rule closed the panel there at 63%.
  - If the game ends first, it says so with the exit code; it never shows a
    finished warm-up that did not finish.

  Exit codes: 0 finished, quiet or nothing to do; 2 the game ended first;
  3 the game did not start; 4 hidden by the user.
#>
param(
    [Parameter(Mandatory)] [string]$Progress,
    [string]$ProcessName = 'GTAVI',
    [int]$GamePid = 0,
    [int]$SettleMs = 10000,
    [int]$QuietMs = 45000,
    [int]$StartTimeoutMs = 60000,
    [int]$MaxMs = 180000,
    [string]$Log = '',
    [string]$Trace = '',
    [string]$SnapshotDir = '',
    [switch]$NoTopMost
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

function Get-Colour([string]$hex) { [System.Drawing.ColorTranslator]::FromHtml($hex) }
$c = @{
    page = Get-Colour '#181b19'; edge = Get-Colour '#434742'; bar = Get-Colour '#121513'; barText = Get-Colour '#c8ccc5'
    red = Get-Colour '#ff6156'; redSoft = Get-Colour '#ff8378'; white = Get-Colour '#f6f3eb'; heroA = Get-Colour '#242924'
    heroB = Get-Colour '#161917'; heroLine = Get-Colour '#40443d'; edition = Get-Colour '#c6cdc0'; track = Get-Colour '#363c36'
    count = Get-Colour '#bfc5bc'; button = Get-Colour '#9a9f95'
}

# What the window shows; Update-Panel changes it, Paint draws it.
$state = [ordered]@{
    stage = 'Preparing shaders...'; percent = ''; count = 'Starting the game'; fraction = -1.0
    footer = "Starting $ProcessName.exe"; closeAt = $null; exitCode = 0; spin = 0.0
}
$started = Get-Date
$game = $null
$lastTraced = ''

function Write-Trace([string]$what) {
    if ($Trace) { Add-Content -LiteralPath $Trace -Value ('{0:N0} {1}' -f ((Get-Date) - $started).TotalMilliseconds, $what) -Encoding UTF8 }
}

function Read-Progress {
    if (-not (Test-Path -LiteralPath $Progress)) { return $null }
    try { $text = [IO.File]::ReadAllText($Progress).Trim() } catch { return $null }
    $p = @{}
    foreach ($pair in $text -split '\s+') {
        $k, $v = $pair -split '=', 2
        if ($k) { $p[$k] = $v }
    }
    if ($p['v'] -ne '1') { return $null }
    return $p
}

# The game's log (-Log, its stderr file): read on from where the last call stopped.
#   "title pipelines to start early pipelines=N"            -> the list's size
#   "host pipelines all made ... started_early=N"           -> N early pipelines started, all made at that moment
#   "frame presented"                                        -> the game shows frames
$logInfo = @{ total = $null; made = 0; frames = 0; changed = (Get-Date); pos = 0L; rest = '' }
function Read-LogProgress {
    if (-not (Test-Path -LiteralPath $Log)) { return }
    try {
        $fs = [IO.File]::Open($Log, 'Open', 'Read', 'ReadWrite,Delete')
        try {
            if ($fs.Length -lt $logInfo.pos) { $logInfo.pos = 0L; $logInfo.rest = '' }
            $fs.Position = $logInfo.pos
            $buf = New-Object byte[] ([Math]::Min(4MB, $fs.Length - $logInfo.pos))
            $n = $fs.Read($buf, 0, $buf.Length)
            $logInfo.pos += $n
            $text = $logInfo.rest + [Text.Encoding]::UTF8.GetString($buf, 0, $n)
        } finally { $fs.Dispose() }
    } catch { return }
    $lines = $text -split "`n"
    $logInfo.rest = $lines[-1]
    if ($lines.Count -lt 2) { return }
    foreach ($line in $lines[0..($lines.Count - 2)]) {
        if ($line -match 'title pipelines to start early pipelines=(\d+)') { $logInfo.total = [int]$Matches[1]; $logInfo.changed = Get-Date }
        elseif ($line -match 'host pipelines all made .*started_early=(\d+)') {
            if ([int]$Matches[1] -ne $logInfo.made) { $logInfo.made = [int]$Matches[1]; $logInfo.changed = Get-Date }
        } elseif ($logInfo.frames -eq 0 -and $line -match 'frame presented') { $logInfo.frames = 1 }
    }
}

function Find-Game {
    if ($GamePid -gt 0) {
        try { return [System.Diagnostics.Process]::GetProcessById($GamePid) } catch { return $null }
    }
    foreach ($p in [System.Diagnostics.Process]::GetProcessesByName($ProcessName)) {
        try { if ($p.StartTime -ge $started.AddSeconds(-5)) { return $p } } catch { }
    }
    return $null
}

function Set-Closing([int]$code, [int]$afterMs) {
    if ($null -eq $state.closeAt) {
        $state.exitCode = $code
        $state.closeAt = (Get-Date).AddMilliseconds($afterMs)
    }
}

function Update-Panel {
    if ($null -ne $state.closeAt) { return }
    if ($null -eq $game) {
        $game = Find-Game
        if ($null -ne $game) {
            $script:game = $game
            $null = $game.Handle   # keeps a handle, so the exit code can be read later
            $state.footer = "$ProcessName.exe started (pid $($game.Id))"
        } elseif (((Get-Date) - $started).TotalMilliseconds -gt $StartTimeoutMs) {
            $state.stage = 'The game did not start'; $state.count = 'See the launcher window for the reason'
            $state.fraction = 0; $state.percent = ''
            Set-Closing 3 8000; return
        } else { return }
    }
    $p = Read-Progress
    if ($null -ne $p -and [int]$p['pid'] -ne $game.Id) { $p = $null }   # another run's file
    if ($game.HasExited) {
        $done = $null -ne $p -and $p['total'] -ne '-' -and ([int]$p['ready'] + [int]$p['failed']) -ge [int]$p['total']
        if (-not $done) {
            $code = try { $game.ExitCode } catch { '?' }
            $state.stage = 'The game closed before its shaders were ready'
            $state.count = if ($null -ne $p -and $p['total'] -ne '-') { '{0:N0} / {1:N0} pipelines ready' -f [int]$p['ready'], [int]$p['total'] } else { 'Warm-up not started' }
            $state.footer = "$ProcessName.exe ended, exit code $code"
            $state.percent = ''
            Set-Closing 2 10000; return
        }
    }
    $long = ((Get-Date) - $started).TotalMilliseconds -ge $MaxMs
    if ($null -eq $p -or $p['total'] -eq '-') {
        # No progress line (an exe without VICTORY_STARTUP_PROGRESS): the game's own log, if given.
        if ($Log) { Read-LogProgress }
        $state.percent = ''; $state.fraction = -1.0
        if ($null -eq $logInfo.total) {
            $state.stage = 'Preparing shaders...'
            $state.count = 'Waiting for the game to read its warm-up list'
            if ($logInfo.frames -gt 0 -and ((Get-Date) - $started).TotalMilliseconds -ge $SettleMs + 20000) {
                $state.stage = 'Handing over to the game'; $state.count = 'The game started without a warm-up list'
                Set-Closing 0 1500
            } elseif ($long) {
                $state.stage = 'Handing over to the game'; $state.count = 'This game build reports no warm-up progress'
                Set-Closing 0 1500
            }
            return
        }
        # From the log: the early pipelines started so far, all made at the moment of the line
        # (they include a few character and scene pipelines, so this is not a count of the list).
        $state.stage = 'Preparing shaders'
        $state.count = if ($logInfo.made -gt 0) { '{0:N0} early pipelines made (list of {1:N0}; from the game log)' -f $logInfo.made, $logInfo.total } else { 'Making the {0:N0} listed pipelines' -f $logInfo.total }
        # Quiet: SettleMs once the whole list has started, else QuietMs (the title pauses while it loads).
        $need = if ($logInfo.made -ge $logInfo.total) { $SettleMs } else { $QuietMs }
        $quietLog = $logInfo.frames -gt 0 -and $logInfo.made -gt 0 -and ((Get-Date) - $logInfo.changed).TotalMilliseconds -ge $need
        if ($quietLog -or $long) {
            $state.stage = 'Handing over to the game'
            $state.count += ' - the rest are made in the game'
            Set-Closing 0 1500
        }
        return
    }
    $total = [int]$p['total']; $ready = [int]$p['ready']; $failed = [int]$p['failed']
    $startedN = [int]$p['started']; $frames = [int]$p['frames']; $idle = [int]$p['idle_ms']
    if ($total -eq 0) {
        $state.stage = 'No shader warm-up needed'; $state.percent = ''; $state.fraction = 0
        $state.count = 'No warm-up list for this start'
        Set-Closing 0 600; return
    }
    $pct = [math]::Floor(100.0 * $ready / $total)
    $state.percent = "$pct%"; $state.fraction = [double]$ready / $total
    $state.count = '{0:N0} / {1:N0} pipelines ready' -f $ready, $total
    if ($failed -gt 0) { $state.count += (' - {0:N0} failed' -f $failed) }
    if ($ready + $failed -ge $total) {
        $state.stage = if ($failed -eq 0) { 'Shader warm-up complete' } else { 'Shader warm-up finished' }
        Set-Closing 0 1200; return
    }
    $state.stage = 'Preparing shaders'
    # Quiet: the game shows frames, every pipeline started so far is ready or
    # failed, and nothing changed for QuietMs (also when no listed pipeline
    # was created at all). Not SettleMs: part of the list is still to start, and
    # the title's loading pauses are longer than that. Or the panel has been up for MaxMs.
    $quiet = $frames -gt 0 -and ($ready + $failed) -ge $startedN -and $idle -ge $QuietMs
    if ($quiet -or $long) {
        $state.stage = 'Handing over to the game'
        $state.count += ' - the rest are made in the game'
        Set-Closing 0 1500
    }
}

# ---- window ------------------------------------------------------------------
$form = New-Object System.Windows.Forms.Form
$form.Text = 'HITMAN-X'
$form.FormBorderStyle = 'None'
$form.StartPosition = 'CenterScreen'
$form.ClientSize = New-Object System.Drawing.Size(830, 470)
$form.BackColor = $c.page
$form.ShowInTaskbar = $true
$form.TopMost = -not $NoTopMost
$form.KeyPreview = $true
$form.GetType().GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance').SetValue($form, $true)

$fonts = @{
    mono12 = New-Object System.Drawing.Font('Consolas', 9.0)
    monoBold = New-Object System.Drawing.Font('Consolas', 9.0, [System.Drawing.FontStyle]::Bold)
    hero = New-Object System.Drawing.Font('Arial Black', 60.0)
    edition = New-Object System.Drawing.Font('Consolas', 10.5, [System.Drawing.FontStyle]::Bold)
    stage = New-Object System.Drawing.Font('Segoe UI', 21.0)
    percent = New-Object System.Drawing.Font('Consolas', 36.0, [System.Drawing.FontStyle]::Bold)
    count = New-Object System.Drawing.Font('Consolas', 10.5)
}
$hideRect = New-Object System.Drawing.Rectangle(724, 428, 78, 30)

function Draw-Spaced($g, [string]$text, $font, $brush, [float]$x, [float]$y, [float]$gap) {
    foreach ($ch in $text.ToCharArray()) {
        $s = [string]$ch
        $g.DrawString($s, $font, $brush, $x, $y, [System.Drawing.StringFormat]::GenericTypographic)
        $x += $g.MeasureString($s, $font, 1000, [System.Drawing.StringFormat]::GenericTypographic).Width + $gap
    }
}

$form.Add_Paint({
    param($sender, $e)
    $g = $e.Graphics
    $g.SmoothingMode = 'AntiAlias'; $g.TextRenderingHint = 'AntiAliasGridFit'
    $w = $form.ClientSize.Width; $h = $form.ClientSize.Height
    $b = { param($col) New-Object System.Drawing.SolidBrush($col) }
    # header
    $g.FillRectangle((& $b $c.bar), 0, 0, $w, 46)
    Draw-Spaced $g 'HITMAN-X' $fonts.monoBold (& $b $c.red) 28 15 2.5
    $right = 'LOCAL LAUNCHER'
    $g.DrawString($right, $fonts.mono12, (& $b $c.barText), $w - 28 - $g.MeasureString($right, $fonts.mono12).Width, 15)
    # hero
    $hero = New-Object System.Drawing.Rectangle(0, 46, $w, 190)
    $grad = New-Object System.Drawing.Drawing2D.LinearGradientBrush($hero, $c.heroA, $c.heroB, 25.0)
    $g.FillRectangle($grad, $hero)
    $stripe = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(36, 129, 139, 125), 1)
    for ($x = $w - 230; $x -lt $w + 120; $x += 8) { $g.DrawLine($stripe, $x, 46, $x - 55, 236) }
    $g.DrawLine((New-Object System.Drawing.Pen($c.heroLine)), 0, 236, $w, 236)
    $heroX = 52
    $g.DrawString('HITMAN', $fonts.hero, (& $b $c.white), $heroX, 70)
    $hw = $g.MeasureString('HITMAN', $fonts.hero).Width
    $g.DrawString('-X', $fonts.hero, (& $b $c.red), $heroX + $hw - 28, 70)
    Draw-Spaced $g 'ENHANCED / V7.1' $fonts.edition (& $b $c.edition) ($heroX + 8) 186 6
    # progress area
    $g.DrawString($state.stage, $fonts.stage, (& $b $c.white), 52, 262)
    if ($state.percent) {
        $pw = $g.MeasureString($state.percent, $fonts.percent).Width
        $g.DrawString($state.percent, $fonts.percent, (& $b $c.redSoft), $w - 52 - $pw, 252)
    }
    $barX = 58; $barY = 330; $barW = $w - 116
    $g.FillRectangle((& $b $c.track), $barX, $barY, $barW, 10)
    if ($state.fraction -ge 0) {
        $g.FillRectangle((& $b $c.red), $barX, $barY, [int]($barW * [math]::Min(1.0, $state.fraction)), 10)
    } else {
        $seg = [int]($barW * 0.22); $pos = [int](($barW + $seg) * $state.spin) - $seg
        $x0 = [math]::Max(0, $pos); $x1 = [math]::Min($barW, $pos + $seg)
        if ($x1 -gt $x0) { $g.FillRectangle((& $b $c.red), $barX + $x0, $barY, $x1 - $x0, 10) }
    }
    $g.DrawString($state.count, $fonts.count, (& $b $c.count), 56, 352)
    # footer
    $g.FillRectangle((& $b $c.bar), 0, $h - 58, $w, 58)
    $g.DrawString($state.footer, $fonts.mono12, (& $b $c.barText), 28, $h - 36)
    $g.DrawRectangle((New-Object System.Drawing.Pen($c.button)), $hideRect)
    $g.DrawString('Hide', $fonts.count, (& $b $c.white), $hideRect.X + 20, $hideRect.Y + 6)
    $g.DrawRectangle((New-Object System.Drawing.Pen($c.edge)), 0, 0, $w - 1, $h - 1)
})

$form.Add_MouseClick({ param($s, $e) if ($hideRect.Contains($e.Location)) { $state.exitCode = 4; Write-Trace 'hidden by the user'; $form.Close() } })
$form.Add_KeyDown({ param($s, $e) if ($e.KeyCode -eq 'Escape') { $state.exitCode = 4; Write-Trace 'hidden by the user'; $form.Close() } })
# Dragging by the header.
$drag = $null
$form.Add_MouseDown({ param($s, $e) if ($e.Y -lt 46) { $script:drag = $e.Location } })
$form.Add_MouseMove({ param($s, $e) if ($script:drag) { $form.Location = New-Object System.Drawing.Point(($form.Left + $e.X - $script:drag.X), ($form.Top + $e.Y - $script:drag.Y)) } })
$form.Add_MouseUp({ $script:drag = $null })

$snap = 0
$timer = New-Object System.Windows.Forms.Timer
$timer.Interval = 100
$timer.Add_Tick({
    try { Update-Panel } catch { Write-Trace "error: $($_.Exception.Message)" }
    $state.spin = ($state.spin + 0.035) % 1.0
    $now = "$($state.stage) | $($state.percent) | $($state.count) | $($state.footer)"
    if ($now -ne $script:lastTraced) {
        $script:lastTraced = $now
        Write-Trace $now
        if ($SnapshotDir) {
            $script:snap++
            $bmp = New-Object System.Drawing.Bitmap($form.ClientSize.Width, $form.ClientSize.Height)
            $form.DrawToBitmap($bmp, (New-Object System.Drawing.Rectangle(0, 0, $bmp.Width, $bmp.Height)))
            $bmp.Save((Join-Path $SnapshotDir ('{0:D2}.png' -f $script:snap)), [System.Drawing.Imaging.ImageFormat]::Png)
            $bmp.Dispose()
        }
    }
    $form.Invalidate()
    if ($null -ne $state.closeAt -and (Get-Date) -ge $state.closeAt) { Write-Trace "closed, exit $($state.exitCode)"; $form.Close() }
})
$form.Add_Shown({
    if ($Trace) {
        Add-Type -Namespace HitmanX -Name Win -MemberDefinition '[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);'
        Write-Trace "window visible: $([HitmanX.Win]::IsWindowVisible($form.Handle))"
    }
    $timer.Start()
})
[void]$form.ShowDialog()
$timer.Stop()
# The file belongs to this start only.
Remove-Item -LiteralPath $Progress -Force -ErrorAction SilentlyContinue
exit $state.exitCode
