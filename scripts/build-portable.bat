@echo off
REM Build a portable release of the visualizer.
REM Creates a dist\ folder with the binary and data files.

echo === Building Portable Release ===

cargo build --release --example visualizer
if errorlevel 1 exit /b 1

if not exist dist mkdir dist
copy /Y target\release\examples\visualizer.exe dist\
xcopy /E /I /Y data dist\data >nul

echo.
echo Portable build ready in dist\
echo Run: dist\visualizer.exe
