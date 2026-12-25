@echo off
REM Run the visualizer (assumes already built).

if exist "target\release\examples\visualizer.exe" (
    target\release\examples\visualizer.exe %*
    exit /b 0
)
if exist "visualizer.exe" (
    visualizer.exe %*
    exit /b 0
)
echo Visualizer not found. Run setup.bat first.
exit /b 1
