@echo off
chcp 65001 >nul
title Compilar Ficha Tecnica
cd /d "%~dp0"
echo ============================================
echo   Gerando o programa Ficha Tecnica (.exe)
echo ============================================
echo.

echo Conferindo o compilador (o que faltar e instalado sozinho)...
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0preparar-compilador.ps1"
if errorlevel 1 goto erro_rust
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

echo Compilando... (a primeira vez demora alguns minutos)
cargo build --release
if errorlevel 1 goto erro_build

copy /y "target\release\ficha-tecnica.exe" "Ficha Tecnica.exe" >nul
echo.
echo PRONTO! O programa foi criado nesta pasta: "Ficha Tecnica.exe"
echo Ele funciona sozinho: pode copiar para um pendrive e abrir em qualquer PC com Windows 10/11.
explorer /select,"%~dp0Ficha Tecnica.exe"
pause
exit /b 0

:erro_rust
echo Nao foi possivel instalar o compilador automaticamente (veja o motivo acima).
echo Instale manualmente em https://rustup.rs e rode este arquivo de novo.
pause
exit /b 1

:erro_build
echo A compilacao falhou. Feche esta janela, abra de novo e tente outra vez.
echo Se o erro continuar, reinicie o computador (a instalacao do compilador pode exigir isso).
pause
exit /b 1
