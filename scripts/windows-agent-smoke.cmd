@echo off
rem Windows agent CLI smoke test, run from cmd so it exercises the shell's
rem wait + exit-code handling of the release binary (the case a GUI-subsystem
rem executable used to fail: cmd returned before the command finished).
rem
rem Usage: scripts\windows-agent-smoke.cmd <path-to-typst-writer.exe>
setlocal EnableExtensions

set "EXE=%~1"
if "%EXE%"=="" (
  echo usage: windows-agent-smoke.cmd ^<path-to-typst-writer.exe^>
  exit /b 2
)
if not exist "%EXE%" (
  echo missing executable: %EXE%
  exit /b 2
)

set "SMOKE_DIR=%TEMP%\tw-agent-smoke-%RANDOM%-%RANDOM%"
mkdir "%SMOKE_DIR%" >nul 2>nul
if errorlevel 1 (
  echo could not create %SMOKE_DIR%
  exit /b 2
)

rem 1) help must be visible and exit 0.
"%EXE%" agent help > "%SMOKE_DIR%\help.txt" 2>&1
if errorlevel 1 (
  echo FAIL: agent help exited non-zero
  type "%SMOKE_DIR%\help.txt"
  exit /b 1
)
findstr /C:"compile" "%SMOKE_DIR%\help.txt" >nul
if errorlevel 1 (
  echo FAIL: agent help output is missing the headless compile row
  type "%SMOKE_DIR%\help.txt"
  exit /b 1
)

rem 2) status without a running instance must exit non-zero with a JSON error.
"%EXE%" agent status > "%SMOKE_DIR%\status.txt" 2>&1
if not errorlevel 1 (
  echo FAIL: agent status without an instance unexpectedly exited 0
  exit /b 1
)
findstr /C:"ok" "%SMOKE_DIR%\status.txt" >nul
if errorlevel 1 (
  echo FAIL: agent status error output is not JSON
  type "%SMOKE_DIR%\status.txt"
  exit /b 1
)

rem 3) compile must wait for completion, write the PDF and exit 0.
> "%SMOKE_DIR%\doc.typ" echo = Agent smoke
"%EXE%" agent compile "%SMOKE_DIR%\doc.typ" --out "%SMOKE_DIR%\doc.pdf" > "%SMOKE_DIR%\compile.txt" 2>&1
if errorlevel 1 (
  echo FAIL: agent compile exited non-zero
  type "%SMOKE_DIR%\compile.txt"
  exit /b 1
)
if not exist "%SMOKE_DIR%\doc.pdf" (
  echo FAIL: agent compile did not write the PDF
  type "%SMOKE_DIR%\compile.txt"
  exit /b 1
)

echo Windows agent CLI smoke passed.
rmdir /s /q "%SMOKE_DIR%" >nul 2>nul
exit /b 0
