@echo off
setlocal
REM Build a portable Bevy client (release by default). Pass --debug for a debug build.
REM Creates dist-bevy-client with the executable, data, assets, and LICENSE.
cd /d "%~dp0.."
if errorlevel 1 exit /b 1

set "PROFILE=release"
if "%~1"=="" goto build
if not "%~1"=="--debug" goto usage
if not "%~2"=="" goto usage
set "PROFILE=debug"
goto build

:usage
echo Usage: %~nx0 [--debug]
exit /b 1

:build
echo === Building Portable Bevy Client ===
if "%PROFILE%"=="debug" (
    cargo build -p bevy_client --bin bevy_client
) else (
    cargo build --release -p bevy_client --bin bevy_client
)
if errorlevel 1 exit /b 1

REM Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to target.
set "TARGET_DIR=target"
if defined CARGO_TARGET_DIR set "TARGET_DIR=%CARGO_TARGET_DIR%"
set "EXE=%TARGET_DIR%\%PROFILE%\bevy_client.exe"
if not exist "%EXE%" (
    echo Bevy client not found at %EXE%.
    exit /b 1
)

set "OUT=dist-bevy-client"
if not exist "%OUT%" mkdir "%OUT%"
if not exist "%OUT%" exit /b 1
REM Replace packaged folders so stale data and assets do not remain.
if exist "%OUT%\data" rmdir /S /Q "%OUT%\data"
if exist "%OUT%\assets" rmdir /S /Q "%OUT%\assets"
copy /Y "%EXE%" "%OUT%\bevy_client.exe" >nul
if errorlevel 1 exit /b 1
xcopy /E /I /Y data "%OUT%\data" >nul
if errorlevel 1 exit /b 1
xcopy /E /I /Y crates\bevy_client\assets "%OUT%\assets" >nul
if errorlevel 1 exit /b 1
copy /Y LICENSE "%OUT%\LICENSE" >nul
if errorlevel 1 exit /b 1

echo.
echo Portable build ready in %OUT%\
echo Run: %OUT%\bevy_client.exe
exit /b 0
