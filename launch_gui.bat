@echo off
cd /d "%~dp0"
where pythonw >nul 2>nul
if %errorlevel%==0 (
    start "" pythonw "%~dp0meta_link_hz_unlocker.py" --gui
) else (
    python "%~dp0meta_link_hz_unlocker.py" --gui
    if errorlevel 1 pause
)
