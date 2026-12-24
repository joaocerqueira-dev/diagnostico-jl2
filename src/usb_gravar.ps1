# Parameters are prepended by the program: $Disk, $Size, $Removable ($false only if the person was shown an
# external HD/SSD), $Iso, $Style ('MBR' or 'GPT').
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
function Say($s) { [Console]::Out.WriteLine($s); [Console]::Out.Flush() }
# Same disk, still USB, never the Windows disk, and still a pendrive if it was shown as one.
function Get-CheckedDisk {
    $d = Get-Disk -Number $Disk
    if ($d.BusType -ne 'USB' -or $d.IsBoot -or $d.IsSystem -or [int64]$d.Size -ne $Size -or
        ($Removable -ne $false -and (Get-WmiObject Win32_DiskDrive -Filter "Index=$Disk").MediaType -ne 'Removable Media')) {
        throw 'O pendrive selecionado mudou ou não é removível. Atualize a lista e tente de novo.'
    }
    $d
}
try {
    if (-not (Get-Command Get-Disk -ErrorAction SilentlyContinue)) {
        # Windows 7: no Storage cmdlets and no ISO mounting, so only hybrid (Linux) ISOs are written,
        # byte by byte by the program, after diskpart erases the drive.
        $d = Get-WmiObject Win32_DiskDrive -Filter "Index=$Disk"
        $sys = @(foreach ($p in $d.GetRelated('Win32_DiskPartition')) { $p.GetRelated('Win32_LogicalDisk') }) | Where-Object { $_.DeviceID -eq $env:SystemDrive }
        if (-not $d -or $d.InterfaceType -ne 'USB' -or $sys -or [int64]$d.Size -ne $Size -or
            ($Removable -ne $false -and $d.MediaType -ne 'Removable Media')) {
            throw 'O pendrive selecionado mudou ou não é removível. Atualize a lista e tente de novo.'
        }
        Say 'STEP|1'
        Say 'Apagando o pendrive...'
        $dp = Join-Path $env:TEMP 'jl2-diskpart.txt'
        Set-Content -Path $dp -Value "select disk $Disk`r`nclean`r`nrescan`r`nexit" -Encoding ASCII
        $o = & { $ErrorActionPreference = "Continue"; diskpart /s $dp 2>&1 }
        Remove-Item $dp -ErrorAction SilentlyContinue
        if ($LASTEXITCODE -ne 0) { throw "O diskpart não conseguiu apagar o pendrive ($LASTEXITCODE): $(($o | Select-Object -Last 3) -join ' ')" }
        Say 'MODE|DD'
        exit 0
    }
    $d = Get-CheckedDisk
    Say 'Abrindo a imagem ISO...'
    if (-not (Test-Path -LiteralPath $Iso)) { throw "Arquivo ISO não encontrado: $Iso" }
    $img = Mount-DiskImage -ImagePath $Iso -StorageType ISO -PassThru
    # The drive letter can take a moment to appear after mounting.
    $letter = $null
    for ($t = 0; $t -lt 20 -and -not $letter; $t++) { $letter = ($img | Get-Volume).DriveLetter; if (-not $letter) { Start-Sleep -Milliseconds 500 } }
    if (-not $letter) { throw 'O Windows abriu a ISO mas não deu uma letra de unidade a ela.' }
    $src = "$($letter):\"
    $wim = Join-Path $src 'sources\install.wim'
    $esd = Join-Path $src 'sources\install.esd'
    $windows = (Test-Path $wim) -or (Test-Path $esd)
    if ((Test-Path $esd) -and (Get-Item $esd).Length -ge 4GB) {
        throw 'Esta ISO usa install.esd maior que 4 GB, que não cabe em FAT32. Use a ISO do site da Microsoft (com install.wim).'
    }
    # Again right before erasing: opening the ISO takes a while and the drive may have been swapped.
    $d = Get-CheckedDisk
    Say 'STEP|1'
    Say 'Apagando o pendrive...'
    if ($d.PartitionStyle -ne 'RAW') { Clear-Disk -Number $Disk -RemoveData -RemoveOEM -Confirm:$false }
    if (-not $windows) {
        # Linux and other hybrid ISOs are written byte by byte by the program.
        Dismount-DiskImage -ImagePath $Iso | Out-Null
        Say 'MODE|DD'
        exit 0
    }
    Say "Preparando a tabela de partições ($Style)..."
    # Initialize-Disk only takes a RAW disk, and an erased pendrive may keep an empty MBR/GPT table.
    try { Update-Disk -Number $Disk } catch {}
    $after = Get-CheckedDisk; $now = $after.PartitionStyle
    if ($now -eq 'RAW') {
        try { Initialize-Disk -Number $Disk -PartitionStyle $Style; $now = $Style }
        catch {
            # The RAW may have been stale: only a disk that is still RAW really failed.
            $failed = $_
            try { Update-Disk -Number $Disk } catch {}
            $after = Get-CheckedDisk; $now = $after.PartitionStyle
            if ($now -eq 'RAW') { throw $failed }
        }
    }
    # Partitions still there: the erase was skipped (stale RAW) or this is another drive. Never write beside them.
    # $after is not read again after a good Initialize-Disk, which may add a reserved partition of its own.
    if ($after.PartitionStyle -ne 'RAW' -and $after.NumberOfPartitions -ne 0) {
        throw "O pendrive ainda tem partições (quantidade: $($after.NumberOfPartitions)) e a gravação parou. Atualize a lista e tente de novo."
    }
    if ($now -ne $Style) { Set-Disk -Number $Disk -PartitionStyle $Style }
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
    $o = & { $ErrorActionPreference = "Continue"; robocopy $src $dst /E /R:1 /W:1 /NFL /NDL /NJH /NJS /NP /XF install.wim 2>&1 }
    if ($LASTEXITCODE -ge 8) { throw "A cópia dos arquivos falhou (robocopy $LASTEXITCODE): $(($o | Select-Object -Last 5) -join ' ')" }
    if (Test-Path $wim) {
        if ((Get-Item $wim).Length -ge 4GB) {
            Say 'Dividindo install.wim em partes menores que 4 GB (alguns minutos)...'
            $o = & { $ErrorActionPreference = "Continue"; dism /Split-Image /ImageFile:"$wim" /SWMFile:"$($dst)sources\install.swm" /FileSize:3800 2>&1 }
            if ($LASTEXITCODE -ne 0) { throw "O DISM não conseguiu dividir a imagem ($LASTEXITCODE): $(($o | Select-Object -Last 4) -join ' ')" }
        } else {
            Say 'Copiando install.wim...'
            Copy-Item $wim (Join-Path $dst 'sources\') -Force
        }
    }
    $bs = Join-Path $src 'boot\bootsect.exe'
    if ($Style -eq 'MBR' -and (Test-Path $bs)) {
        Say 'Gravando o setor de inicialização (BIOS/Legacy)...'
        $o = & { $ErrorActionPreference = "Continue"; & $bs /nt60 "$($p.DriveLetter):" /force /mbr 2>&1 }
        if ($LASTEXITCODE -ne 0) { Say "Aviso: bootsect retornou $LASTEXITCODE (o boot UEFI continua funcionando): $(($o | Select-Object -Last 2) -join ' ')" }
    }
    Dismount-DiskImage -ImagePath $Iso | Out-Null
    Say 'OK|Pendrive pronto.'
} catch {
    try { Dismount-DiskImage -ImagePath $Iso -ErrorAction SilentlyContinue | Out-Null } catch {}
    Say ('ERRO|' + $_.Exception.Message)
}
