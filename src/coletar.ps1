$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$S = New-Object System.Collections.ArrayList
function GB($b) { if ($b) { '{0:N1} GB' -f ($b / 1GB) } else { '-' } }
function KV($k, $v) { [ordered]@{ k = [string]$k; v = [string]$v } }
function Sec($t, $items) { $it = @($items | Where-Object { $_ -and $_.v -and $_.v.Trim() -ne '' }); if ($it.Count) { [void]$S.Add([ordered]@{ t = $t; i = $it }) } }
function D($d, $f) { if ($d) { $d.ToString($f) } }

$cs = Get-CimInstance Win32_ComputerSystem
$os = Get-CimInstance Win32_OperatingSystem
$reg = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'

Sec 'Sistema' @(
    KV 'Nome do computador' $env:COMPUTERNAME
    KV 'Fabricante' $cs.Manufacturer
    KV 'Modelo' $cs.Model
    KV 'Usuário' $env:USERNAME
    KV 'Domínio / Grupo' $cs.Domain
)

$ver = $reg.DisplayVersion; if (-not $ver) { $ver = $reg.ReleaseId }
$caption = $os.Caption
# Windows 11 still reports build 22000+ but some Captions say "Windows 10"
if ([int]$os.BuildNumber -ge 22000) { $caption = $caption -replace 'Windows 10', 'Windows 11' }
# Filtering by the Windows application id avoids enumerating every Office/licence product (that scan took seconds).
$lic = Get-CimInstance SoftwareLicensingProduct -Property LicenseStatus -Filter "ApplicationID='55c92734-d682-4d71-983e-d6ec3f16059f' AND PartialProductKey IS NOT NULL" | Select-Object -First 1
$ativ = switch ($lic.LicenseStatus) { 1 { 'Ativado' } $null { '' } default { 'Não ativado' } }
Sec 'Windows' @(
    KV 'Edição' $caption
    KV 'Versão' $ver
    KV 'Build' ('{0}.{1}' -f $os.BuildNumber, $reg.UBR)
    KV 'Arquitetura' $os.OSArchitecture
    KV 'Ativação' $ativ
    KV 'Instalado em' (D $os.InstallDate 'dd/MM/yyyy')
    KV 'Último boot' (D $os.LastBootUpTime 'dd/MM/yyyy HH:mm')
)

foreach ($c in Get-CimInstance Win32_Processor) {
    Sec 'Processador' @(
        KV 'Modelo' $c.Name.Trim()
        KV 'Fabricante' $c.Manufacturer
        KV 'Núcleos' $c.NumberOfCores
        KV 'Threads' $c.NumberOfLogicalProcessors
        KV 'Frequência base' ('{0:N2} GHz' -f ($c.MaxClockSpeed / 1000))
        KV 'Soquete' $c.SocketDesignation
        KV 'Cache L2' ('{0:N1} MB' -f ($c.L2CacheSize / 1024))
        KV 'Cache L3' ('{0:N1} MB' -f ($c.L3CacheSize / 1024))
    )
}

$arr = @(Get-CimInstance Win32_PhysicalMemoryArray | Where-Object { $_.Use -eq 3 })
$maxKB = ($arr | Measure-Object MaxCapacityEx -Sum).Sum
if (-not $maxKB) { $maxKB = ($arr | Measure-Object MaxCapacity -Sum).Sum }
$slots = ($arr | Measure-Object MemoryDevices -Sum).Sum
$mods = @(Get-CimInstance Win32_PhysicalMemory)
# The modules themselves: TotalPhysicalMemory leaves out what the video and the board keep (7.7 of 8 GB).
$ram = ($mods | Measure-Object Capacity -Sum).Sum; if (-not $ram) { $ram = $cs.TotalPhysicalMemory }
$tipos = @{ 20 = 'DDR'; 21 = 'DDR2'; 22 = 'DDR2'; 24 = 'DDR3'; 26 = 'DDR4'; 27 = 'LPDDR'; 28 = 'LPDDR2'; 29 = 'LPDDR3'; 30 = 'LPDDR4'; 34 = 'DDR5'; 35 = 'LPDDR5' }
$tipo = $tipos[[int]$mods[0].SMBIOSMemoryType]
$mem = @(
    KV 'Total instalada' (GB $ram)
    KV 'Tipo' $tipo
    KV 'Capacidade máxima suportada' $(if ($maxKB) { '{0:N0} GB' -f ($maxKB / 1MB) })
    KV 'Slots totais' $slots
    KV 'Slots em uso' $mods.Count
)
$n = 0
foreach ($m in $mods) {
    $n++
    $vel = $m.ConfiguredClockSpeed; if (-not $vel) { $vel = $m.Speed }
    # Some boards give the number of the maker instead of its name, which tells the client nothing.
    $fab = "$($m.Manufacturer)".Trim(); if ($fab -match '^(0x)?(?=.*\d)[0-9A-F]{4,}$') { $fab = '' }
    $mem += KV ('Pente {0} ({1})' -f $n, $m.DeviceLocator) ('{0} {1} {2} MHz - {3}' -f (GB $m.Capacity), $tipos[[int]$m.SMBIOSMemoryType], $vel, "$fab $($m.PartNumber)".Trim())
}
Sec 'Memória RAM' $mem

$bb = Get-CimInstance Win32_BaseBoard
$bios = Get-CimInstance Win32_BIOS
Sec 'Placa-mãe' @(
    KV 'Fabricante' $bb.Manufacturer
    KV 'Modelo' $bb.Product
    KV 'Versão' $bb.Version
    KV 'Nº de série' $bb.SerialNumber
    KV 'BIOS' ('{0} {1}' -f $bios.Manufacturer, $bios.SMBIOSBIOSVersion)
    KV 'Data da BIOS' (D $bios.ReleaseDate 'dd/MM/yyyy')
    KV 'Modo de inicialização' $env:firmware_type
)

$i = 0
# "Healthy"/"OK" only means that Windows has no complaint; the disk itself is read in saude.ps1, which takes longer.
$semAlerta = 'Sem alerta do Windows'
if (-not (Get-Command Get-PhysicalDisk -ErrorAction SilentlyContinue)) {
    # Windows 7: no Storage cmdlets; WMI has the model, size and connection (SSD vs HD only from the name).
    foreach ($d in @(Get-CimInstance Win32_DiskDrive | Sort-Object Index)) {
        $i++
        Sec ('Disco {0}' -f $i) @(
            KV 'Modelo' $d.Model
            KV 'Tipo' $(if ($d.Model -match 'SSD|NVMe|Solid') { 'SSD' } else { 'Não informado' })
            KV 'Capacidade' (GB $d.Size)
            KV 'Conexão' $d.InterfaceType
            KV 'Saúde' $(if ($d.Status -eq 'OK') { $semAlerta } elseif ($d.Status -eq 'Pred Fail') { 'Ruim' } else { $d.Status })
            KV 'Nº de série' "$($d.SerialNumber)".Trim()
        )
    }
}
foreach ($d in Get-PhysicalDisk | Sort-Object { [int]$_.DeviceId }) {
    $i++
    $bus = [string]$d.BusType
    $mt = [string]$d.MediaType
    $t = if ($mt -in 'SSD', '4') { 'SSD' } elseif ($mt -in 'HDD', '3') { 'HD' } else { 'Não informado' }
    if ($bus -in 'NVMe', '17') { $t = 'SSD NVMe'; $bus = 'NVMe' }
    $saude = switch ([string]$d.HealthStatus) { 'Healthy' { $semAlerta } 'Warning' { 'Atenção' } 'Unhealthy' { 'Ruim' } default { [string]$d.HealthStatus } }
    Sec ('Disco {0}' -f $i) @(
        KV 'Modelo' $d.FriendlyName
        KV 'Tipo' $t
        KV 'Capacidade' (GB $d.Size)
        KV 'Conexão' $bus
        KV 'Saúde' $saude
        KV 'Nº de série' "$($d.SerialNumber)".Trim()
    )
}

Sec 'Partições' @(foreach ($v in Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3') {
    KV $v.DeviceID ('{0} livres de {1} ({2})' -f (GB $v.FreeSpace), (GB $v.Size), $v.FileSystem)
})

$gpuReg = Get-ItemProperty 'HKLM:\SYSTEM\ControlSet001\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0*'
foreach ($g in Get-CimInstance Win32_VideoController) {
    $vram = ($gpuReg | Where-Object { $_.DriverDesc -eq $g.Name } | Select-Object -First 1).'HardwareInformation.qwMemorySize'
    if (-not $vram) { $vram = $g.AdapterRAM }
    Sec 'Placa de vídeo' @(
        KV 'Modelo' $g.Name
        KV 'Memória de vídeo' (GB $vram)
        KV 'Driver' $g.DriverVersion
        KV 'Resolução atual' $(if ($g.CurrentHorizontalResolution) { '{0} x {1} @ {2} Hz' -f $g.CurrentHorizontalResolution, $g.CurrentVerticalResolution, $g.CurrentRefreshRate })
    )
}

Sec 'Rede' @(foreach ($a in Get-CimInstance Win32_NetworkAdapter -Filter 'PhysicalAdapter=True') {
    KV $a.Name ('MAC {0}' -f $a.MACAddress)
})

ConvertTo-Json -InputObject @($S) -Depth 6 -Compress
