@echo off
cd /d "%~dp0"
if "%~1"=="" (
    python meta_link_hz_unlocker.py --help
    pause
) else (
    python meta_link_hz_unlocker.py %*
)
