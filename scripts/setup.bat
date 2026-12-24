@echo off
REM Setup script for SimplerEconomy visualizer.
REM Checks for Rust, installs if needed, builds, tests, and runs the visualizer.

echo === SimplerEconomy Setup ===

where cargo >nul 2>&1
if %errorlevel% neq 0 (
    echo Rust not found. Installing via rustup...
    curl --proto "=https" --tlsv1.2 -sSf https://win.rustup.rs/x86_64 -o rustup-init.exe
    rustup-init.exe -y
    del rustup-init.exe
    call "%USERPROFILE%\.cargo\env.bat"
) else (
    echo Rust found.
    rustc --version
)

where cargo >nul 2>&1
if %errorlevel% neq 0 (
    echo Failed to find cargo after install. Please restart your terminal.
    exit /b 1
)

echo.
echo === Building ===
cargo build --release --example visualizer
if %errorlevel% neq 0 exit /b 1

echo.
echo === Testing ===
cargo test --release -- --nocapture
if %errorlevel% neq 0 (
    echo.
    echo Tests had failures. Continuing to visualizer...
)

echo.
echo === Starting Visualizer ===
cargo run --release --example visualizer
