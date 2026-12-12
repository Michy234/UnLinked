@echo off
setlocal
cd /d "%~dp0"

rem Prefer the Python launcher (py). A bare "python" can be the Microsoft Store stub,
rem which exits with an error instead of running the script.
py -3 -c "import sys" >nul 2>nul
if errorlevel 1 goto try_python

where pyw.exe >nul 2>nul
if errorlevel 1 goto py_console

start "" pyw -3 "%~dp0meta_link_hz_unlocker.py" --gui
exit /b 0

:py_console
py -3 "%~dp0meta_link_hz_unlocker.py" --gui
if errorlevel 1 pause
exit /b 0

:try_python
python -c "import sys" >nul 2>nul
if errorlevel 1 goto no_python

start "" pythonw "%~dp0meta_link_hz_unlocker.py" --gui
exit /b 0

:no_python
echo Python 3 was not found on this PC.
echo Install it from https://www.python.org/downloads/ and keep "Add python.exe to PATH" on.
pause
exit /b 1
