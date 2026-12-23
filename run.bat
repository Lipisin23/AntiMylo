@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

if exist "AntiMylo.exe" (
    start "" "AntiMylo.exe"
    exit /b 0
)

echo [АнтиМыло] Сборка release-версии...
if exist "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat" (
    call "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat" >nul
)

cargo build --release --bin antimylo
if errorlevel 1 (
    echo Ошибка сборки!
    pause
    exit /b 1
)

copy /Y "target\release\antimylo.exe" "AntiMylo.exe" >nul
start "" "AntiMylo.exe"
