@echo off
REM Compatibility entry point for the portable Bevy client build.
call "%~dp0build-portable-bevy.bat" %*
exit /b %errorlevel%
