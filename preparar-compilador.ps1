# Instala o que faltar para compilar o programa no Windows. Os arquivos COMPILAR-*.bat chamam este script.
# Baixa direto dos sites oficiais, sem o winget, que muitos Windows 10 nao tem.
# Sem acentos de proposito: o PowerShell 5.1 le arquivos sem BOM como ANSI.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Test-Rust {
    [bool](Get-Command cargo -ErrorAction SilentlyContinue) -or (Test-Path "$env:USERPROFILE\.cargo\bin\cargo.exe")
}

function Test-BuildTools {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    (Test-Path $vswhere) -and [bool](& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
}

# Cada arquivo so e usado depois de conferido: assinatura da Microsoft ou SHA-256 publicado pelo Rust.
function Get-BuildTools($pasta) {
    $exe = Join-Path $pasta 'vs_BuildTools.exe'
    Invoke-WebRequest -UseBasicParsing 'https://aka.ms/vs/17/release/vs_BuildTools.exe' -OutFile $exe
    $s = Get-AuthenticodeSignature -FilePath $exe
    if ("$($s.Status)" -ne 'Valid' -or $s.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') { throw 'o instalador da Microsoft veio sem assinatura valida. Tente de novo em outra rede.' }
    $exe
}

function Get-Rustup($pasta) {
    $url = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
    $exe = Join-Path $pasta 'rustup-init.exe'
    Invoke-WebRequest -UseBasicParsing $url -OutFile $exe
    Invoke-WebRequest -UseBasicParsing "$url.sha256" -OutFile "$exe.sha256"
    $certo = ((Get-Content "$exe.sha256" -Raw).Trim() -split '\s+')[0]
    if ((Get-FileHash -Algorithm SHA256 -Path $exe).Hash -ne $certo) { throw 'o instalador do Rust veio diferente do original. Tente de novo em outra rede.' }
    $exe
}

$pasta = $null
try {
    $faltaVs = -not (Test-BuildTools)
    $faltaRust = -not (Test-Rust)
    if (-not $faltaVs -and -not $faltaRust) { exit 0 }

    $pasta = Join-Path $env:TEMP ('jl2-compilador-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $pasta | Out-Null

    if ($faltaVs) {
        Write-Host 'Instalando o Build Tools da Microsoft (alguns GB, pode levar varios minutos).'
        Write-Host 'O Windows vai pedir permissao de administrador: clique em "Sim".'
        $p = Start-Process -FilePath (Get-BuildTools $pasta) -Verb RunAs -PassThru -Wait -ArgumentList '--quiet', '--wait', '--norestart', '--nocache', '--add', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '--add', 'Microsoft.VisualStudio.Component.Windows11SDK.22621'
        if ($p.ExitCode -eq 3010) { Write-Host 'Aviso: se a compilacao falhar, reinicie o computador e tente de novo.' }
        elseif ($p.ExitCode -ne 0) { throw "o Build Tools nao foi instalado (erro $($p.ExitCode))." }
    }
    if ($faltaRust) {
        Write-Host 'Instalando o Rust...'
        $p = Start-Process -FilePath (Get-Rustup $pasta) -PassThru -Wait -NoNewWindow -ArgumentList '-y', '--profile', 'minimal', '--default-toolchain', 'stable'
        if ($p.ExitCode -ne 0) { throw "o Rust nao foi instalado (erro $($p.ExitCode))." }
    }
    exit 0
} catch {
    Write-Host "ERRO: $($_.Exception.Message)"
    exit 1
} finally {
    if ($pasta) { Remove-Item -Recurse -Force $pasta -ErrorAction SilentlyContinue }
}
