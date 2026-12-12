@echo off
setlocal
cd /d "%~dp0"

rem Prefer the Python launcher (py). A bare "python" can be the Microsoft Store stub,
rem which exits with an error instead of running the script.
py -3 -c "import sys" >nul 2>nul
if errorlevel 1 goto try_python

if "%~1"=="" goto help_py
py -3 meta_link_hz_unlocker.py %*
exit /b %errorlevel%

:help_py
py -3 meta_link_hz_unlocker.py --help
pause
exit /b 0

:try_python
python -c "import sys" >nul 2>nul
if errorlevel 1 goto no_python

if "%~1"=="" goto help_python
python meta_link_hz_unlocker.py %*
exit /b %errorlevel%

:help_python
python meta_link_hz_unlocker.py --help
pause
exit /b 0

:no_python
echo Python 3 was not found on this PC.
echo Install it from https://www.python.org/downloads/ and keep "Add python.exe to PATH" on.
pause
exit /b 1
