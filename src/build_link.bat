@echo off
setlocal
cd /d "%~dp0"
if not exist build mkdir build

for /f %%i in ('git describe --tags "--dirty=*" "--abbrev=7"') do set "VERSION_STR=%%i"
if "%VERSION_STR%"=="" set "VERSION_STR=link-dev"

wsl /mnt/c/Users/masoo/Documents/TIPokemonMods/work/spasm-ng/spasm -E -A -L -DLINK_EXPERIMENTAL -DVERSION=\"%VERSION_STR%-lnk\" tiboyce.asm build/TIBoyLnk.8xv || goto :fail
wsl /mnt/c/Users/masoo/Documents/TIPokemonMods/work/spasm-ng/spasm -E -A -DLINK_EXPERIMENTAL launcher.asm build/TIBOYLNK.8xp || goto :fail
echo Built build/TIBOYLNK.8xp and build/TIBoyLnk.8xv cleanly.
pause
exit /b 0

:fail
echo Build failed!
pause
exit /b 1