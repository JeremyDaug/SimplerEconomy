@echo off
setlocal
REM Run the built Bevy client (release by default). Pass --debug to run a debug build.
cd /d "%~dp0.."
if errorlevel 1 exit /b 1

set "PROFILE=release"
if "%~1"=="--debug" set "PROFILE=debug"

REM Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to target.
set "TARGET_DIR=target"
if defined CARGO_TARGET_DIR set "TARGET_DIR=%CARGO_TARGET_DIR%"
set "EXE=%TARGET_DIR%\%PROFILE%\bevy_client.exe"

if not exist "%EXE%" (
    echo Bevy client not found at "%EXE%". Build it with:
    if "%PROFILE%"=="debug" (
        echo   cargo build -p bevy_client --bin bevy_client
    ) else (
        echo   cargo build --release -p bevy_client --bin bevy_client
    )
    exit /b 1
)

"%EXE%"
exit /b %errorlevel%
