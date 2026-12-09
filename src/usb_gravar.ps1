# Parameters are prepended by the program: $Disk, $Size, $Iso, $Style ('MBR' or 'GPT').
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
function Say($s) { [Console]::Out.WriteLine($s); [Console]::Out.Flush() }
try {
    # Re-check right before erasing: same disk, still USB, never the Windows disk.
    $d = Get-Disk -Number $Disk
    if ($d.BusType -ne 'USB' -or $d.IsBoot -or $d.IsSystem -or [int64]$d.Size -ne $Size) {
        throw 'O pendrive selecionado mudou ou não é removível. Atualize a lista e tente de novo.'
    }
    Say 'Abrindo a imagem ISO...'
    $img = Mount-DiskImage -ImagePath $Iso -StorageType ISO -PassThru
    $src = ($img | Get-Volume).DriveLetter + ':\'
    $wim = Join-Path $src 'sources\install.wim'
    $esd = Join-Path $src 'sources\install.esd'
    $windows = (Test-Path $wim) -or (Test-Path $esd)
    if ((Test-Path $esd) -and (Get-Item $esd).Length -ge 4GB) {
        throw 'Esta ISO usa install.esd maior que 4 GB, que não cabe em FAT32. Use a ISO do site da Microsoft (com install.wim).'
    }
    Say 'STEP|1'
    Say 'Apagando o pendrive...'
    if ($d.PartitionStyle -ne 'RAW') { Clear-Disk -Number $Disk -RemoveData -RemoveOEM -Confirm:$false }
    if (-not $windows) {
        # Linux and other hybrid ISOs are written byte by byte by the program.
        Dismount-DiskImage -ImagePath $Iso | Out-Null
        Say 'MODE|DD'
        exit 0
    }
    Initialize-Disk -Number $Disk -PartitionStyle $Style
    # FAT32 (needed for UEFI) is limited to 32 GB by Windows' formatter.
    $part = [int64][Math]::Floor([Math]::Min($d.Size - 16MB, 32GB) / 1MB) * 1MB
    if ($Style -eq 'MBR') { $p = New-Partition -DiskNumber $Disk -Size $part -IsActive -AssignDriveLetter }
    else { $p = New-Partition -DiskNumber $Disk -Size $part -GptType '{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}' -AssignDriveLetter }
    Say 'Formatando em FAT32...'
    Format-Volume -Partition $p -FileSystem FAT32 -NewFileSystemLabel 'JL2BOOT' -Confirm:$false -Force | Out-Null
    $p = Get-Partition -DiskNumber $Disk -PartitionNumber $p.PartitionNumber
    $dst = "$($p.DriveLetter):\"
    if (-not $p.DriveLetter) { throw 'O Windows não deu uma letra ao pendrive formatado.' }
    Say 'STEP|2'
    Say "Copiando os arquivos de instalação para $dst ..."
    robocopy $src $dst /E /R:1 /W:1 /NFL /NDL /NJH /NJS /NP /XF install.wim | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "A cópia dos arquivos falhou (robocopy $LASTEXITCODE)." }
    if (Test-Path $wim) {
        if ((Get-Item $wim).Length -ge 4GB) {
            Say 'Dividindo install.wim em partes menores que 4 GB (alguns minutos)...'
            dism /Split-Image /ImageFile:"$wim" /SWMFile:"$($dst)sources\install.swm" /FileSize:3800 | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "O DISM não conseguiu dividir a imagem ($LASTEXITCODE)." }
        } else {
            Say 'Copiando install.wim...'
            Copy-Item $wim (Join-Path $dst 'sources\') -Force
        }
    }
    $bs = Join-Path $src 'boot\bootsect.exe'
    if ($Style -eq 'MBR' -and (Test-Path $bs)) {
        Say 'Gravando o setor de inicialização (BIOS/Legacy)...'
        & $bs /nt60 "$($p.DriveLetter):" /force /mbr | Out-Null
    }
    Dismount-DiskImage -ImagePath $Iso | Out-Null
    Say 'OK|Pendrive pronto.'
} catch {
    try { Dismount-DiskImage -ImagePath $Iso -ErrorAction SilentlyContinue | Out-Null } catch {}
    Say ('ERRO|' + $_.Exception.Message)
}
