$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
try {
    $dest = Join-Path $env:LOCALAPPDATA 'FichaTecnica\sensores'
    $tmp = Join-Path $env:TEMP ('fichatecnica-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Force -Path $dest, $tmp | Out-Null
    # LibreHardwareMonitor (open source, MPL-2.0): the .NET Framework build loads in Windows PowerShell.
    $rel = Invoke-RestMethod -UseBasicParsing -Headers @{ 'User-Agent' = 'FichaTecnica' } 'https://api.github.com/repos/LibreHardwareMonitor/LibreHardwareMonitor/releases/latest'
    $zips = @($rel.assets | Where-Object { $_.name -like '*.zip' })
    $asset = $zips | Where-Object { $_.name -match 'net4' } | Select-Object -First 1
    if (-not $asset) { $asset = $zips | Where-Object { $_.name -notmatch 'net[5-9]|net1\d' } | Select-Object -First 1 }
    if (-not $asset) { $asset = $zips | Select-Object -First 1 }
    $zip = Join-Path $tmp 'lhm.zip'
    Invoke-WebRequest -UseBasicParsing -Headers @{ 'User-Agent' = 'FichaTecnica' } $asset.browser_download_url -OutFile $zip
    Unblock-File -Path $zip
    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    $lib = Get-ChildItem -Path $tmp -Recurse -Filter 'LibreHardwareMonitorLib.dll' | Select-Object -First 1
    if (-not $lib) { throw 'O pacote baixado não contém a biblioteca de sensores.' }
    Copy-Item -Path (Join-Path $lib.DirectoryName '*') -Destination $dest -Recurse -Force
    Get-ChildItem -Path $dest -Recurse -File | Unblock-File
    Remove-Item -Recurse -Force $tmp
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
}
