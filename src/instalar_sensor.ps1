$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

# Only the exact file we tested: what comes from here runs as administrator.
function Download($url, $file, $sha) {
    Invoke-WebRequest -UseBasicParsing -Headers @{ 'User-Agent' = 'FichaTecnica' } $url -OutFile $file
    if ((Get-FileHash -Algorithm SHA256 -Path $file).Hash -ne $sha) { throw "o arquivo $(Split-Path $url -Leaf) veio diferente do original e não foi usado. Tente de novo em outra rede." }
}

try {
    # The library is 64-bit; the driver doesn't open before Windows 10 1809 (build 17763).
    $build = [int](Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').CurrentBuildNumber
    if (-not [Environment]::Is64BitProcess -or $build -lt 17763) { throw 'ele precisa do Windows 10 (versão 1809) ou mais novo, de 64 bits.' }

    # In Program Files, where only administrators can write: nothing can swap a file between the check and its use.
    $tmp = Join-Path $env:ProgramFiles ('FichaTecnica-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null

    # LibreHardwareMonitor (open source, MPL-2.0): this package is the .NET Framework one, which loads in Windows PowerShell.
    $zip = Join-Path $tmp 'lhm.zip'
    Download 'https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip' $zip '086d9f1b5a99e643edc2cfaaac16051685b551e4c5ac0b32a57c58c0e529c001'
    Expand-Archive -Path $zip -DestinationPath "$tmp\lhm"
    $lib = Get-ChildItem -Path "$tmp\lhm" -Recurse -Filter 'LibreHardwareMonitorLib.dll' | Select-Object -First 1
    if (-not $lib) { throw 'o pacote baixado não contém a biblioteca de sensores.' }

    # PawnIO: the signed driver the library reads the processor through. Never the 2.1.0 that comes inside LibreHardwareMonitor
    # 0.9.6: it gives a blue screen at every start of Windows 10 1809 to 1909.
    $tem = $null
    try { $tem = [version](Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO').DisplayVersion } catch { }
    $setup = $null
    if (-not $tem -or $tem -lt [version]'2.2.0') {
        $setup = Join-Path $tmp 'PawnIO_setup.exe'
        Download 'https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe' $setup '1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032'
        $sig = (Get-AuthenticodeSignature -FilePath $setup).Status
        if ("$sig" -ne 'Valid') { throw "o Windows não aceitou a assinatura do driver PawnIO ($sig)." }
    }

    # Never mix the files of two versions: the old folder goes away whole, or stays whole when one of its files is in use.
    $dest = Join-Path $env:ProgramFiles 'FichaTecnica\sensores'
    $velho = "$dest.velho"
    try {
        if (Test-Path $velho) { Remove-Item -Recurse -Force $velho }
        if (Test-Path $dest) { Move-Item -Path $dest -Destination $velho }
    } catch { throw 'o leitor antigo está em uso. Reinicie o computador e tente de novo.' }
    try {
        New-Item -ItemType Directory -Force -Path $dest | Out-Null
        Copy-Item -Path (Join-Path $lib.DirectoryName '*') -Destination $dest -Recurse -Force
        Get-ChildItem -Path $dest -Recurse -File | Unblock-File
    } catch {
        $erro = $_
        Remove-Item -Recurse -Force $dest -ErrorAction SilentlyContinue
        if (Test-Path $velho) { Move-Item -Path $velho -Destination $dest }
        throw $erro
    }
    Remove-Item -Recurse -Force $velho -ErrorAction SilentlyContinue
    # Where it used to be: any program of the person could change it. This way of deleting doesn't follow links.
    try { [IO.Directory]::Delete((Join-Path $env:LOCALAPPDATA 'FichaTecnica\sensores'), $true) } catch { }

    $reiniciar = ''
    if ($setup) {
        $p = Start-Process -FilePath $setup -ArgumentList '-install', '-silent' -PassThru
        $null = $p.Handle # without it, ExitCode comes back empty
        # Never killed: a driver installed by half is worse than waiting.
        if (-not $p.WaitForExit(180000)) { throw 'o driver PawnIO está demorando demais para instalar. Reinicie o computador e tente de novo.' }
        if ($p.ExitCode -eq 3010) { $reiniciar = 'REINICIAR' }
        elseif ($p.ExitCode -eq 1072) { throw 'uma versão antiga do driver PawnIO está em uso. Feche outros programas de temperatura, reinicie o computador e tente de novo.' }
        elseif ($p.ExitCode -ne 0) { throw "o driver PawnIO não foi instalado (erro $($p.ExitCode))." }
    }
    # Whether it reads the processor, teste.rs finds out: with temperatura.ps1, in a new process.
    [Console]::Out.WriteLine("OK|$reiniciar")
} catch {
    [Console]::Out.WriteLine("ERRO|Não foi possível instalar o leitor: $($_.Exception.Message -replace '\s+', ' ')")
} finally {
    if ($tmp) { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}
