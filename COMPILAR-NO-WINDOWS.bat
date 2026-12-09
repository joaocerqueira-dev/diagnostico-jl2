@echo off
chcp 65001 >nul
title Compilar Ficha Tecnica
cd /d "%~dp0"
echo ============================================
echo   Gerando o programa Ficha Tecnica (.exe)
echo ============================================
echo.

where cargo >nul 2>nul
if errorlevel 1 (
    echo O compilador Rust nao esta instalado. Instalando agora...
    echo (pode pedir confirmacao e levar alguns minutos)
    winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
    if errorlevel 1 goto erro_rust
    winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-source-agreements --accept-package-agreements --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
    set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
    rustup default stable
)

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
echo Nao foi possivel instalar o Rust automaticamente.
echo Instale manualmente em https://rustup.rs e rode este arquivo de novo.
pause
exit /b 1

:erro_build
echo A compilacao falhou. Feche esta janela, abra de novo e tente outra vez.
echo Se o erro continuar, reinicie o computador (a instalacao do compilador pode exigir isso).
pause
exit /b 1
