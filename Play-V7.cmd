@echo off
rem HITMAN-V7 launcher for testers: V7.1's own settings (Series X profile, borderless 4K,
rem DLSS Quality), with the port running under the process name GTAVI.exe, the name
rem PortWatch's Lab records this build's game by.
rem   Play-V7.cmd              DLSS Quality, no frame generation (how V7.1's figures were measured)
rem   Play-V7.cmd fg           DLSS Quality and frame generation 2x with Reflex
rem   Play-V7.cmd nodlss       no DLSS and no frame generation (no Streamline needed)
rem   Play-V7.cmd precompile   translate every shader into the cache ahead of time, then exit
rem   Play-V7.cmd nowarmup     without the pipeline warm-up list (early-keys.txt), as V7.1 before
rem   Play-V7.cmd nopanel      without the startup panel (tools\startup-panel.ps1)
rem A VICTORY_... setting you set yourself before starting wins over the ones below.
setlocal EnableExtensions DisableDelayedExpansion
cd /d "%~dp0"
set "mode=dlss"
set "precompile="
set "warmup=1"
set "panel=1"
:args
if "%~1"=="" goto args_done
if /i "%~1"=="fg" (
  set "mode=fg"
) else if /i "%~1"=="nodlss" (
  set "mode=nodlss"
) else if /i "%~1"=="precompile" (
  set "precompile=1"
) else if /i "%~1"=="nowarmup" (
  set "warmup="
) else if /i "%~1"=="nopanel" (
  set "panel="
) else (
  echo Usage: Play-V7.cmd [fg ^| nodlss] [precompile] [nowarmup] [nopanel] 1>&2
  goto fail
)
shift
goto args
:args_done

rem The title: your own dump, outside this folder (GTAVI.exe if you renamed the program).
if not defined VICTORY_GAME_DIR set "VICTORY_GAME_DIR=%~dp0..\game-dump"
set "title="
if exist "%VICTORY_GAME_DIR%\GTAVI.exe" set "title=%VICTORY_GAME_DIR%\GTAVI.exe"
if not defined title if exist "%VICTORY_GAME_DIR%\game_scarlett_master.exe" set "title=%VICTORY_GAME_DIR%\game_scarlett_master.exe"
if not defined title (
  echo No game program in "%VICTORY_GAME_DIR%". 1>&2
  echo Set VICTORY_GAME_DIR to your own dump folder, the one holding game_scarlett_master.exe or GTAVI.exe. 1>&2
  goto fail
)

rem The port runs as GTAVI.exe: a copy of the built victory.exe, refreshed at every start.
set "built=%~dp0target\release\victory.exe"
set "runner=%~dp0target\release\GTAVI.exe"
if not exist "%built%" (
  echo No "%built%". Download victory.exe from the Releases page and put it there, 1>&2
  echo or build it: cargo build --release --locked -p victory 1>&2
  goto fail
)
tasklist /fi "imagename eq GTAVI.exe" 2>nul | find /i "GTAVI.exe" >nul && (
  echo The game runs already. Close it first. 1>&2
  goto fail
)
copy /y "%built%" "%runner%" >nul || (
  echo Could not copy victory.exe to "%runner%". 1>&2
  goto fail
)

rem Translated shaders stay in the cache (cache-v7\shaders). A compiled pipeline library is
rem never kept between starts: a kept one corrupted the picture in our tests (black
rem staircase tiles in shadows), so its folder is cleared at every start.
if not defined VICTORY_CACHE_DIR set "VICTORY_CACHE_DIR=%LOCALAPPDATA%\VIctory\cache-v7"
if exist "%VICTORY_CACHE_DIR%\pipelines" rd /s /q "%VICTORY_CACHE_DIR%\pipelines"
if not defined VICTORY_LIBRARY_SAVE set "VICTORY_LIBRARY_SAVE=0"

rem V7's settings, as its own launcher sets them.
if not defined VICTORY_AMBIENT_AIR set "VICTORY_AMBIENT_AIR=1.5"
if not defined VICTORY_TEXTURE_NO_WAIT set "VICTORY_TEXTURE_NO_WAIT=1"
if not defined VICTORY_RELAY set "VICTORY_RELAY=2"
if not defined VICTORY_WIDE_BACK set "VICTORY_WIDE_BACK=1"
if not defined VICTORY_CARD_REHASH_RUNS set "VICTORY_CARD_REHASH_RUNS=1"
if not defined VICTORY_JOIN_COPIES set "VICTORY_JOIN_COPIES=1"
if not defined VICTORY_INDIRECT_WINDOW set "VICTORY_INDIRECT_WINDOW=1"
if not defined VICTORY_RELAY_COPY set "VICTORY_RELAY_COPY=1"
if not defined VICTORY_CARD_STEPS set "VICTORY_CARD_STEPS=2"
if not defined VICTORY_INDIRECT_BATCH set "VICTORY_INDIRECT_BATCH=2"
if not defined VICTORY_MAP_THREADS set "VICTORY_MAP_THREADS=1"
if not defined VICTORY_CARD_AWAKE set "VICTORY_CARD_AWAKE=1"
if not defined VICTORY_SHOW_AFTER set "VICTORY_SHOW_AFTER=1"
if not defined VICTORY_AMBIENT set "VICTORY_AMBIENT=1.25"
if not defined VICTORY_THIN set "VICTORY_THIN=1"
if not defined VICTORY_JOIN_PARTS set "VICTORY_JOIN_PARTS=8"
if not defined VICTORY_UPLOAD_AHEAD set "VICTORY_UPLOAD_AHEAD=1"
if not defined VICTORY_CARD_BUFFERS_MIN_KB set "VICTORY_CARD_BUFFERS_MIN_KB=64"
if not defined VICTORY_WINDOW set "VICTORY_WINDOW=borderless"
if not defined VICTORY_MERGE_SUBMISSIONS set "VICTORY_MERGE_SUBMISSIONS=1"
if not defined VICTORY_PLACED_ORDER set "VICTORY_PLACED_ORDER=1"
if not defined VICTORY_AMBIENT_CHROMA set "VICTORY_AMBIENT_CHROMA=1"
if not defined VICTORY_PORT_GUARD set "VICTORY_PORT_GUARD=1"
if not defined VICTORY_PIPELINE_WAIT_MS set "VICTORY_PIPELINE_WAIT_MS=20000"
if not defined VICTORY_BURY_ASIDE set "VICTORY_BURY_ASIDE=1"
if not defined VICTORY_LAND_ASIDE set "VICTORY_LAND_ASIDE=1"
if not defined VICTORY_ACTIVATE_RAYS set "VICTORY_ACTIVATE_RAYS=1"
if not defined VICTORY_AMBIENT_FLOOR set "VICTORY_AMBIENT_FLOOR=0.05"
if not defined VICTORY_AMBIENT_REFLECT set "VICTORY_AMBIENT_REFLECT=2"
if not defined VICTORY_FILL_TITLE set "VICTORY_FILL_TITLE=2"
if not defined VICTORY_AMBIENT_MAGENTA set "VICTORY_AMBIENT_MAGENTA=1"
if not defined VICTORY_WAVE_PAIRS_FP32 set "VICTORY_WAVE_PAIRS_FP32=non-ieee-rne-ftz"
if not defined VICTORY_F16_NEAREST set "VICTORY_F16_NEAREST=0"
if not defined VICTORY_DYNAMIC_SLOTS set "VICTORY_DYNAMIC_SLOTS=500000"
if not defined VICTORY_FETCH_CHECK set "VICTORY_FETCH_CHECK=1"
if not defined VICTORY_INDIRECT_WIDE set "VICTORY_INDIRECT_WIDE=nvidia"
if not defined VICTORY_SEND_OWN_COPIED set "VICTORY_SEND_OWN_COPIED=1"
rem The Hitman-X HUD in its Play view; F3 steps through off, play, benchmark and diagnostics.
rem (VICTORY_HUD=panel brings back the older panel.)
if not defined VICTORY_HUD set "VICTORY_HUD=play"
if not defined VICTORY_PANEL set "VICTORY_PANEL=1"
if not defined VICTORY_LOG if not defined RUST_LOG set "VICTORY_LOG=warn"
rem V7.1 warm-up: the pipelines named in early-keys.txt (1,965 keys, recorded on a walk through
rem the first map) are made while the title starts instead of at their first draw. Keys only:
rem no compiled pipeline is kept between starts. In our A/B it cut loading by 10 s and the
rem freezes over 1 s from 2.9-4.6 s to 0-3.5 s a session. "nowarmup" turns it off.
if defined warmup if not defined VICTORY_EARLY_LIST if exist "%~dp0early-keys.txt" set "VICTORY_EARLY_LIST=%~dp0early-keys.txt"

rem The shaders are translated with exactly these settings, so the game finds them.
if defined precompile (
  echo Translating every shader of "%VICTORY_GAME_DIR%" into "%VICTORY_CACHE_DIR%\shaders".
  echo This takes from a few minutes to half an hour, once per change of the translator.
  "%runner%" shaders "%VICTORY_GAME_DIR%"
  exit /b
)

rem DLSS through NVIDIA's Streamline SDK 2.14.16 (not part of this repository).
if /i "%mode%"=="nodlss" goto dlss_done
if not defined VICTORY_STREAMLINE_DIR set "VICTORY_STREAMLINE_DIR=C:\dev\sdk\streamline-sdk-v2.14.16\bin\x64"
if not exist "%VICTORY_STREAMLINE_DIR%\sl.interposer.dll" (
  echo No sl.interposer.dll in "%VICTORY_STREAMLINE_DIR%": starting without DLSS. 1>&2
  echo For DLSS, download NVIDIA's Streamline SDK 2.14.16 and set VICTORY_STREAMLINE_DIR to its bin\x64 folder. 1>&2
  set "mode=nodlss"
  goto dlss_done
)
if not defined VICTORY_DLSS set "VICTORY_DLSS=1"
if not defined VICTORY_DLSS_MODE set "VICTORY_DLSS_MODE=quality"
if not defined VICTORY_REFLEX_REPORT set "VICTORY_REFLEX_REPORT=1"
if /i "%mode%"=="fg" if not defined VICTORY_FRAMEGEN set "VICTORY_FRAMEGEN=1"
if /i "%mode%"=="fg" if not defined VICTORY_FRAMEGEN_X set "VICTORY_FRAMEGEN_X=2"
:dlss_done

rem The startup panel (tools\startup-panel.ps1): its own window, started just before the game,
rem shows the warm-up from the progress line the game keeps in VICTORY_STARTUP_PROGRESS
rem (one file per start). The game never waits for it; Hide or Esc closes it.
if not defined panel goto panel_done
if not exist "%~dp0tools\startup-panel.ps1" goto panel_done
if not exist "%TEMP%\HITMAN-V7" mkdir "%TEMP%\HITMAN-V7"
del /q "%TEMP%\HITMAN-V7\startup-*.txt" "%TEMP%\HITMAN-V7\startup-*.tmp" 2>nul
set "VICTORY_STARTUP_PROGRESS=%TEMP%\HITMAN-V7\startup-%RANDOM%%RANDOM%.txt"
start "" powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0tools\startup-panel.ps1" -Progress "%VICTORY_STARTUP_PROGRESS%"
:panel_done

echo Starting "%title%" as GTAVI.exe: V7.1 + warm-up, Series X, %mode%.
"%runner%" run "%title%" --console series-x --execute
set "code=%errorlevel%"
if "%code%"=="0" exit /b 0
echo The game ended with code %code%. Send the lines above with your report. 1>&2
goto fail_code

rem An error stays on screen: a double-clicked window would otherwise close at once and
rem take the message with it. HITMAN_NO_PAUSE=1 skips the pause.
:fail
set "code=2"
:fail_code
if not defined HITMAN_NO_PAUSE pause
exit /b %code%
