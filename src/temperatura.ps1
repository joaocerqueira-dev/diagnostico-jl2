$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$inv = [Globalization.CultureInfo]::InvariantCulture

# The program that started this one ($DonoId comes from teste.rs). Closed in the middle of a test, it can't stop this script,
# and writing to nobody gives no error here. The open handle keeps the id from being reused.
try { $dono = [Diagnostics.Process]::GetProcessById($DonoId) } catch { exit }
if (-not $dono.Handle) { exit }

# The driver the library reads the processor through.
[Console]::Out.WriteLine("pawnio|$((Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO').DisplayVersion)")

# Source 1: the temperature reader downloaded by the program (LibreHardwareMonitor library).
$lhm = $null
$dll = Join-Path $env:ProgramFiles 'FichaTecnica\sensores\LibreHardwareMonitorLib.dll'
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
        $lhm.Open()
        [Console]::Out.WriteLine("lib|$((Get-Item $dll).VersionInfo.FileVersion)")
    } catch {
        $lhm = $null
        # On one line, and without the folders: they have the person's name.
        $m = $_.Exception.GetBaseException().Message -replace '\s+', ' ' -replace '(file:///)?[a-z]:[\\/][^''"<>|]*[\\/]', ''
        [Console]::Out.WriteLine("liberro|$m")
    }
}

# One line for each temperature (t) and power (p) sensor of the processor. teste.rs chooses among them, by name.
function Show($type, $name, $value) {
    $mark = if ([string]$type -eq 'Temperature') { 't' } elseif ([string]$type -eq 'Power') { 'p' } else { return }
    $v = if ($null -eq $value) { '' } else { ([double]$value).ToString('0.0', $inv) }
    [Console]::Out.WriteLine("$mark|$name|$v")
}

$zones = $false
do {
    $read = $false
    if ($lhm) {
        foreach ($h in $lhm.Hardware) {
            $h.Update()
            foreach ($s in $h.Sensors) {
                Show $s.SensorType $s.Name $s.Value
                if ([string]$s.SensorType -eq 'Temperature' -and $s.Value -gt 0) { $read = $true }
            }
        }
    }
    # Source 2: LibreHardwareMonitor / OpenHardwareMonitor running as an app (they publish WMI).
    if (-not $read) {
        foreach ($ns in 'root/LibreHardwareMonitor', 'root/OpenHardwareMonitor') {
            Get-CimInstance -Namespace $ns -ClassName Sensor | Where-Object { $_.Identifier -match 'cpu' } | ForEach-Object {
                Show $_.SensorType $_.Name $_.Value
                if ($_.SensorType -eq 'Temperature' -and $_.Value -gt 0) { $read = $true }
            }
        }
    }
    [Console]::Out.WriteLine('.')
    # Windows' thermal zones (tenths of Kelvin) only go to the diagnosis of a missing temperature: the board may give any
    # number, even a fixed one. Once, and not for long: some boards take a while, and the next round waits.
    if (-not $read -and -not $zones) {
        $zones = $true
        Get-CimInstance -Namespace root/wmi MSAcpi_ThermalZoneTemperature -OperationTimeoutSec 3 | ForEach-Object { [Console]::Out.WriteLine("z|$($_.InstanceName)|$($_.CurrentTemperature)") }
    }
} while (-not $dono.WaitForExit(900))
if ($lhm) { $lhm.Close() }
