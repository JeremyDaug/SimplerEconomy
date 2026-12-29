@echo off
setlocal
REM Build a portable release of the Bevy client.
REM Creates a dist-bevy-client\ folder with the binary, the Bevy assets, and data files.

cd /d "%~dp0.."

echo === Building Portable Bevy Client ===

cargo build --release -p bevy_client
if errorlevel 1 exit /b 1

REM Cargo writes to CARGO_TARGET_DIR when it is set, otherwise to target\.
set "TARGET_DIR=target"
if defined CARGO_TARGET_DIR set "TARGET_DIR=%CARGO_TARGET_DIR%"

set "OUT=dist-bevy-client"
if exist "%OUT%" rmdir /S /Q "%OUT%"
mkdir "%OUT%"
if errorlevel 1 exit /b 1
copy /Y "%TARGET_DIR%\release\bevy_client.exe" "%OUT%" >nul
if errorlevel 1 exit /b 1
xcopy /E /I /Y crates\bevy_client\assets "%OUT%\assets" >nul
if errorlevel 1 exit /b 1
xcopy /E /I /Y data "%OUT%\data" >nul
if errorlevel 1 exit /b 1

echo.
echo Portable build ready in %OUT%\
echo Run: %OUT%\bevy_client.exe
endlocal
