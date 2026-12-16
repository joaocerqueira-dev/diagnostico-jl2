@echo off
chcp 65001 >nul
title Compilar Ficha Tecnica para Windows 7
cd /d "%~dp0"
echo ============================================================
echo   Gerando a versao para WINDOWS 7 (64 e 32 bits)
echo   Rode este arquivo num PC com Windows 10 ou 11.
echo   Os .exe gerados funcionam no Windows 7 SP1 e mais novos.
echo ============================================================
echo.

where cargo >nul 2>nul
if errorlevel 1 (
    echo O compilador Rust nao esta instalado. Instalando agora...
    winget install --id Rustlang.Rustup -e --accept-source-agreements --accept-package-agreements
    if errorlevel 1 goto erro_rust
    winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-source-agreements --accept-package-agreements --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
    set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
    rustup default stable
)

rem O suporte a Windows 7 so existe na versao "nightly" do Rust, que recompila a biblioteca padrao.
echo Preparando o compilador para Windows 7...
rustup toolchain install nightly --profile minimal --component rust-src
if errorlevel 1 goto erro_rust

rem Sem o renderizador DirectX 12 (wgpu), que nao existe no Windows 7: a tela usa OpenGL.
echo.
echo Compilando a versao 64 bits... (a primeira vez demora bastante)
cargo +nightly build --release --no-default-features -Z build-std --target x86_64-win7-windows-msvc
if errorlevel 1 goto erro_build
rem combase.dll so existe a partir do Windows 8: geramos uma compativel, que vai junto do .exe.
cargo +nightly build --release -Z build-std --target x86_64-win7-windows-msvc --manifest-path compat\combase\Cargo.toml --target-dir target\combase
if errorlevel 1 goto erro_build
if not exist "Windows 7 (64 bits)" mkdir "Windows 7 (64 bits)"
copy /y "target\x86_64-win7-windows-msvc\release\ficha-tecnica.exe" "Windows 7 (64 bits)\Ficha Tecnica.exe" >nul
copy /y "target\combase\x86_64-win7-windows-msvc\release\combase.dll" "Windows 7 (64 bits)\combase.dll" >nul

echo.
echo Compilando a versao 32 bits...
cargo +nightly build --release --no-default-features -Z build-std --target i686-win7-windows-msvc
if errorlevel 1 goto erro_build
cargo +nightly build --release -Z build-std --target i686-win7-windows-msvc --manifest-path compat\combase\Cargo.toml --target-dir target\combase
if errorlevel 1 goto erro_build
if not exist "Windows 7 (32 bits)" mkdir "Windows 7 (32 bits)"
copy /y "target\i686-win7-windows-msvc\release\ficha-tecnica.exe" "Windows 7 (32 bits)\Ficha Tecnica.exe" >nul
copy /y "target\combase\i686-win7-windows-msvc\release\combase.dll" "Windows 7 (32 bits)\combase.dll" >nul

echo.
echo PRONTO! Foram criadas nesta pasta:
echo   "Windows 7 (64 bits)"  e  "Windows 7 (32 bits)"
echo Copie a PASTA inteira para o Windows 7: o combase.dll precisa ficar junto do .exe.
echo.
echo No Windows 7 instale antes (gratuitos, da Microsoft):
echo   - Service Pack 1, .NET Framework 4.5.2 ou mais novo e o
echo     Windows Management Framework 5.1 (o programa mostra o link se faltar).
echo   - O driver de video do PC (a tela do programa usa OpenGL).
explorer "%~dp0"
pause
exit /b 0

:erro_rust
echo Nao foi possivel preparar o compilador Rust.
echo Instale manualmente em https://rustup.rs e rode este arquivo de novo.
pause
exit /b 1

:erro_build
echo A compilacao falhou. Feche esta janela, abra de novo e tente outra vez.
echo Se o erro continuar, reinicie o computador (a instalacao do compilador pode exigir isso).
pause
exit /b 1
