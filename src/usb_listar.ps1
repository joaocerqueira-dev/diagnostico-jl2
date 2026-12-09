$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
# Only USB disks that don't hold the running Windows (boot/system) are offered.
$out = @(foreach ($d in Get-Disk | Where-Object { $_.BusType -eq 'USB' -and -not $_.IsBoot -and -not $_.IsSystem } | Sort-Object Number) {
    $vols = @(Get-Partition -DiskNumber $d.Number | Get-Volume | Where-Object DriveLetter)
    [pscustomobject]@{
        n       = [int]$d.Number
        name    = [string]$d.FriendlyName
        size    = [int64]$d.Size
        letters = (($vols | ForEach-Object { "$($_.DriveLetter):" }) -join ' ')
        labels  = (($vols | ForEach-Object { $_.FileSystemLabel } | Where-Object { $_ }) -join ', ')
    }
})
ConvertTo-Json -InputObject $out -Compress
