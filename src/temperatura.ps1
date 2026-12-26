$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$inv = [Globalization.CultureInfo]::InvariantCulture

# The program that started this one ($DonoId comes from teste.rs). Closed in the middle of a test, it can't stop this script,
# and writing to nobody gives no error here. The open handle keeps the id from being reused.
try { $dono = [Diagnostics.Process]::GetProcessById($DonoId) } catch { exit }
if (-not $dono.Handle) { exit }

# Source 1: the temperature reader downloaded by the program (LibreHardwareMonitor library).
$lhm = $null
$dll = Join-Path $env:LOCALAPPDATA 'FichaTecnica\sensores\LibreHardwareMonitorLib.dll'
if (Test-Path $dll) {
    try {
        # The app's .config accepts other versions of its dependencies; PowerShell has no such file, so find them by name.
        $pasta = Split-Path $dll
        [AppDomain]::CurrentDomain.add_AssemblyResolve([ResolveEventHandler]{
            param($o, $e)
            $f = [IO.Path]::Combine($pasta, $e.Name.Split(',')[0] + '.dll')
            if ([IO.File]::Exists($f)) { [Reflection.Assembly]::LoadFrom($f) } else { $null }
        })
        [void][Reflection.Assembly]::LoadFrom($dll)
        $lhm = New-Object LibreHardwareMonitor.Hardware.Computer
        $lhm.IsCpuEnabled = $true
        $lhm.IsMotherboardEnabled = $true
        $lhm.Open()
    } catch { $lhm = $null }
}

function FromLhm {
    if (-not $lhm) { return $null }
    $cpu = $null; $board = $null
    foreach ($h in $lhm.Hardware) {
        $h.Update()
        foreach ($x in $h.SubHardware) { $x.Update() }
        foreach ($hh in @($h) + @($h.SubHardware)) {
            foreach ($s in $hh.Sensors) {
                if ([string]$s.SensorType -ne 'Temperature' -or -not $s.Value) { continue }
                $v = [double]$s.Value
                if ([string]$h.HardwareType -eq 'Cpu') { if ($null -eq $cpu -or $v -gt $cpu) { $cpu = $v } }
                elseif ($null -eq $board -or $v -gt $board) { $board = $v }
            }
        }
    }
    if ($null -ne $cpu) { return @($cpu, 'sensor do processador') }
    if ($null -ne $board) { return @($board, 'sensor da placa-mãe') }
    $null
}

# Source 2: LibreHardwareMonitor / OpenHardwareMonitor running as an app (they publish WMI).
function FromWmiApp {
    foreach ($ns in 'root/LibreHardwareMonitor', 'root/OpenHardwareMonitor') {
        $m = (Get-CimInstance -Namespace $ns -ClassName Sensor | Where-Object { $_.SensorType -eq 'Temperature' -and $_.Identifier -match 'cpu' } | Measure-Object Value -Maximum).Maximum
        if ($m) { return @([double]$m, 'sensor do processador') }
    }
    $null
}

# Source 3: Windows thermal zones (tenths of Kelvin). Many desktops don't have one.
function FromAcpi {
    $v = (Get-CimInstance -Namespace root/wmi MSAcpi_ThermalZoneTemperature | Measure-Object CurrentTemperature -Maximum).Maximum
    if (-not $v) { $v = (Get-CimInstance Win32_PerfFormattedData_Counters_ThermalZoneInformation | Measure-Object HighPrecisionTemperature -Maximum).Maximum }
    if ($v) { return @(([double]$v / 10 - 273.15), 'zona térmica do Windows') }
    $null
}

do {
    $r = FromLhm
    if (-not $r) { $r = FromWmiApp }
    if (-not $r) { $r = FromAcpi }
    if ($r) { [Console]::Out.WriteLine(([double]$r[0]).ToString('0.0', $inv) + '|' + $r[1]) } else { [Console]::Out.WriteLine('x') }
} while (-not $dono.WaitForExit(900))
if ($lhm) { $lhm.Close() }
