@echo off
REM Run the visualizer (assumes already built).

if exist "target\release\examples\visualizer.exe" (
    target\release\examples\visualizer.exe %*
) else if exist "visualizer.exe" (
    visualizer.exe %*
) else (
    echo Visualizer not found. Run setup.bat first.
    exit /b 1
)
