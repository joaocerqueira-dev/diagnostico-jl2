$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
try {
    $dest = Join-Path $env:LOCALAPPDATA 'FichaTecnica\sensores'
    $tmp = Join-Path $env:TEMP ('fichatecnica-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    # LibreHardwareMonitor (open source, MPL-2.0): the .NET Framework build loads in Windows PowerShell.
    $rel = Invoke-RestMethod -UseBasicParsing -Headers @{ 'User-Agent' = 'FichaTecnica' } 'https://api.github.com/repos/LibreHardwareMonitor/LibreHardwareMonitor/releases/latest'
    $zips = @($rel.assets | Where-Object { $_.name -like '*.zip' })
    $asset = $zips | Where-Object { $_.name -match 'net\.?4' } | Select-Object -First 1
    # Today it is the one with no mark, next to "LibreHardwareMonitor.NET.10.zip", which only loads in PowerShell 7.
    if (-not $asset) { $asset = $zips | Where-Object { $_.name -notmatch 'net\.?[5-9]|net\.?[1-3]\d' } | Select-Object -First 1 }
    if (-not $asset) { throw 'a versão atual do LibreHardwareMonitor não tem um pacote que funcione no PowerShell do Windows.' }
    $zip = Join-Path $tmp 'lhm.zip'
    Invoke-WebRequest -UseBasicParsing -Headers @{ 'User-Agent' = 'FichaTecnica' } $asset.browser_download_url -OutFile $zip
    Unblock-File -Path $zip
    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    $lib = Get-ChildItem -Path $tmp -Recurse -Filter 'LibreHardwareMonitorLib.dll' | Select-Object -First 1
    if (-not $lib) { throw 'O pacote baixado não contém a biblioteca de sensores.' }
    # Never mix the files of two versions: the old folder goes away whole, or stays whole when one of its files is in use.
    $velho = "$dest.velho"
    try {
        if (Test-Path $velho) { Remove-Item -Recurse -Force $velho }
        if (Test-Path $dest) { Move-Item -Path $dest -Destination $velho }
    } catch { throw 'o leitor antigo está em uso. Reinicie o computador e tente de novo.' }
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    Copy-Item -Path (Join-Path $lib.DirectoryName '*') -Destination $dest -Recurse -Force
    Get-ChildItem -Path $dest -Recurse -File | Unblock-File
    Remove-Item -Recurse -Force $velho -ErrorAction SilentlyContinue
    # Open it here the way temperatura.ps1 does. This locks the installed files, not the temporary ones, until this process ends.
    $dll = Join-Path $dest 'LibreHardwareMonitorLib.dll'
    try {
        # The app's .config accepts other versions of its dependencies; PowerShell has no such file, so find them by name.
        [AppDomain]::CurrentDomain.add_AssemblyResolve([ResolveEventHandler]{
            param($o, $e)
            $f = [IO.Path]::Combine($dest, $e.Name.Split(',')[0] + '.dll')
            if ([IO.File]::Exists($f)) { [Reflection.Assembly]::LoadFrom($f) } else { $null }
        })
        [void][Reflection.Assembly]::LoadFrom($dll)
        $lhm = New-Object LibreHardwareMonitor.Hardware.Computer
        $lhm.IsCpuEnabled = $true
        $lhm.IsMotherboardEnabled = $true
        $lhm.Open()
        $lhm.Close()
    } catch { throw "a biblioteca foi baixada, mas não abriu neste Windows ($($_.Exception.Message))" }
    # Newer versions read the processor through the PawnIO driver; install it when winget exists.
    $pawn = ''
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        $ErrorActionPreference = 'SilentlyContinue'
        winget install --id namazso.PawnIO -e --silent --accept-source-agreements --accept-package-agreements | Out-Null
        $pawn = ' e driver PawnIO'
    }
    [Console]::Out.WriteLine("OK|Leitor de temperatura instalado ($($asset.name)$pawn). Rode o teste novamente.")
} catch {
    [Console]::Out.WriteLine("ERRO|Não foi possível instalar o leitor: $($_.Exception.Message)")
} finally {
    if ($tmp) { Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue }
}
