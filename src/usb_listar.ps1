$ErrorActionPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
# Only USB disks that don't hold the running Windows (boot/system) are offered.
if (-not (Get-Command Get-Disk -ErrorAction SilentlyContinue)) {
    # Windows 7 has no Storage cmdlets: WMI gives the same answer.
    $out = @(foreach ($d in @(Get-WmiObject Win32_DiskDrive | Where-Object { $_.InterfaceType -eq 'USB' } | Sort-Object Index)) {
        $lds = @(foreach ($p in $d.GetRelated('Win32_DiskPartition')) { $p.GetRelated('Win32_LogicalDisk') })
        if ($lds | Where-Object { $_.DeviceID -eq $env:SystemDrive }) { continue }
        [pscustomobject]@{
            n       = [int]$d.Index
            name    = [string]$d.Model
            size    = [int64]$d.Size
            letters = (($lds | ForEach-Object { $_.DeviceID }) -join ' ')
            labels  = (($lds | ForEach-Object { $_.VolumeName } | Where-Object { $_ }) -join ', ')
        }
    })
    ConvertTo-Json -InputObject $out -Compress
    exit 0
}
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
