@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0" || exit /b 1
set "RC=2"
set "PY=python.exe"
where py.exe >nul 2>&1
if not errorlevel 1 set "PY=py -3"
%PY% -I -B -c "import sys; sys.exit(0 if sys.version_info[:2] >= (3,9) else 1)" || goto missing
if not "%~1"=="" goto audit
echo Running both acceleration backends on disposable clones. No manual input required.
%PY% -I -B -u audit\hardware.py
set "RC=%ERRORLEVEL%"
goto done
:audit
%PY% -I -B -u audit\hardware.py --audit "%~f1"
set "RC=%ERRORLEVEL%"
goto done
:missing
echo Python 3.9 or later is required. No pip packages are needed.
:done
popd
if not defined CI pause
exit /b %RC%
