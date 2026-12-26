$ErrorActionPreference = 'SilentlyContinue'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$S = New-Object System.Collections.ArrayList
function GB($b) { if ($b) { '{0:N1} GB' -f ($b / 1GB) } else { '-' } }
function KV($k, $v) { [ordered]@{ k = [string]$k; v = [string]$v } }
function Sec($t, $items) { $it = @($items | Where-Object { $_ -and $_.v -and $_.v.Trim() -ne '' }); if ($it.Count) { [void]$S.Add([ordered]@{ t = $t; i = $it }) } }

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

# SMART data (SATA/IDE) is keyed by the drive's PNP id; NVMe uses the reliability counters instead.
$smart = @(Get-CimInstance -Namespace root\wmi MSStorageDriver_FailurePredictData)
$pred = @(Get-CimInstance -Namespace root\wmi MSStorageDriver_FailurePredictStatus)
$lims = @(Get-CimInstance -Namespace root\wmi MSStorageDriver_FailurePredictThresholds)
$pdisks = @{}
foreach ($p in @(Get-PhysicalDisk)) { $pdisks[[string]$p.DeviceId] = $p }

function SmartAttrs($bytes) {
    $a = @{}
    if (-not $bytes) { return $a }
    # 30 entries of 12 bytes; what comes after them (test times, vendor data) isn't an attribute.
    for ($o = 2; $o + 12 -le 362; $o += 12) {
        $id = [int]$bytes[$o]
        if ($id -eq 0) { continue }
        [uint64]$raw = 0
        for ($b = 5; $b -ge 0; $b--) { $raw = $raw * 256 + [uint64]$bytes[$o + 5 + $b] }
        $a[$id] = $raw
        $a["n$id"] = [int]$bytes[$o + 3]  # normalized
    }
    $a
}
# A sector counter: its low 16 bits (some makers pack other data above them). All ones is "not supported".
function Conta($r) { if ($null -ne $r -and $r % 4294967296 -ne 4294967295) { $r % 65536 } }
# Attributes whose normalized value (byte 3 of the entry) fell below the maker's limit (byte 1 of the entry with the same number
# in the other table). A limit of 0 never fails; 190 and 194 are temperatures. Some bridges answer both reads with the same block.
function Abaixo($v, $t) {
    if (-not $v -or -not $t -or "$v" -eq "$t") { return }
    $lim = @{}
    for ($o = 2; $o + 12 -le 362; $o += 12) { $lim[[int]$t[$o]] = [int]$t[$o + 1] }
    for ($o = 2; $o + 12 -le 362; $o += 12) {
        $id = [int]$v[$o]; $val = [int]$v[$o + 3]
        if ($id -eq 0 -or $id -eq 190 -or $id -eq 194 -or ($id -eq 1 -and $val -eq 0)) { continue }  # SandForce: 1 at 0 is "no errors"
        if ($val -lt [int]$lim[$id]) { $id }
    }
}

$i = 0
foreach ($dd in @(Get-CimInstance Win32_DiskDrive | Sort-Object Index)) {
    $i++
    try {
        $pnp = "$($dd.PNPDeviceID)".ToLower()
        $d = $pdisks[[string]$dd.Index]
        $sm = $smart | Where-Object { $pnp -and "$($_.InstanceName)".ToLower().StartsWith($pnp) } | Select-Object -First 1
        $pf = $pred | Where-Object { $pnp -and "$($_.InstanceName)".ToLower().StartsWith($pnp) } | Select-Object -First 1
        $lm = $lims | Where-Object { $pnp -and "$($_.InstanceName)".ToLower().StartsWith($pnp) } | Select-Object -First 1
        $at = SmartAttrs $sm.VendorSpecific
        $rc = if ($d) { $d | Get-StorageReliabilityCounter } else { $null }

        $tipo = switch -Regex ("$($d.MediaType) $($d.BusType)") { 'NVMe|17' { 'SSD NVMe'; break } 'SSD|\b4\b' { 'SSD'; break } 'HDD|\b3\b' { 'HD'; break } default { '' } }
        # The drive's own health log (NVMe), read by the program (nvme.rs). Without it these are all empty.
        # An adapter may answer for another of its disks: never believed for a hard disk, nor for one that has a SMART table.
        $crit, $tLog, $reserva, $limite, $uso, $grav, $vezes, $hLog, $quedas, $erros = if ($tipo -eq 'SSD NVMe' -or ($tipo -ne 'HD' -and -not $at.Count)) { $Nvme[[int]$dd.Index] }
        if ($null -ne $crit) { $tipo = 'SSD NVMe' }
        # SSD makers give 187, 197 and 198 other meanings (reads done, a flag that comes and goes). An unknown type counts as a hard disk.
        $hd = $tipo -notlike 'SSD*'
        $realoc = Conta $at[5]
        $pend = if ($hd) { Conta $at[197] }
        # Both may count the same errors, and a drive may keep only one of them up to date: the greater, not the sum.
        $incorr = if ($hd) { @((Conta $at[198]), (Conta $at[187]) | Where-Object { $null -ne $_ } | Sort-Object -Descending)[0] }
        $crc = if ($hd -or $dd.Model -notmatch 'OCZ') { $at[199] }  # there it's the data written
        # The drive's own count (24 bits) first: the one of Windows stops at 65535. More than 23 years, as old as SATA, isn't in hours.
        $horas = if ($hLog) { $hLog } elseif ($at[9] % 16777216) { $at[9] % 16777216 } else { $rc.PowerOnHours }
        if ($horas -gt 201480) { $horas = $null }
        $temp = @($tLog, $rc.Temperature, ($at[194] % 256), ($at[190] % 256) | Where-Object { $_ -ge 1 -and $_ -le 99 })[0]
        $errLeit = $rc.ReadErrorsUncorrected
        $errEscr = $rc.WriteErrorsUncorrected
        $wear = if ($tipo -ne 'HD') { $rc.Wear } else { $null }  # hard disks always report 0
        # Windows often doesn't know it for SATA. Each maker keeps it in its own attribute, so only in the models checked.
        $vida = if ($tipo -eq 'SSD' -and -not $wear) {
            switch -Regex ("$($dd.Model)") {
                '^Samsung' { $at['n177']; break }
                '^(Crucial|Micron|MTFD|CT\d.*SSD)' { $at['n202']; break }
                '^INTEL SSD' { $at['n233']; break }
                '^KINGSTON +SA400' { if ($dd.FirmwareRevision -like '03070009*') { $at['n231'] } elseif ($null -ne $at[231]) { $at[231] % 256 }; break }
                '^WDC? |^SanDisk (SDSSD[AH]|SSD PLUS)' { if ($null -ne $at[230]) { [Math]::Max(0, 100 - [int](($at[230] -shr 8) % 256)) } }
            }
        }
        if ($vida -gt 100) { $vida = $null }
        if ($null -ne $vida) { $wear = 100 - $vida }
        if ($null -ne $uso) { $wear = $uso }
        if ($wear -gt 100) { $wear = 100 }  # it goes on counting after the promised life
        $falta = if ($limite -ge 1 -and $limite -le 100) { $limite - $reserva }
        $estado = [string]$d.HealthStatus
        $nomes = @{ 5 = 'setores realocados' }
        if ($hd) { $nomes += @{ 1 = 'erros de leitura'; 3 = 'tempo de partida'; 7 = 'erros de posicionamento'; 10 = 'falhas ao girar'; 187 = 'erros não corrigidos'; 197 = 'setores pendentes'; 198 = 'setores incorrigíveis' } }
        $abaixo = @(Abaixo $sm.VendorSpecific $lm.VendorSpecific | ForEach-Object { if ($nomes[$_]) { $nomes[$_] } else { "atributo $_" } }) -join ', '

        $sabe = ($null -ne $realoc) -or ($null -ne $pend) -or ($null -ne $incorr) -or ($null -ne $errLeit) -or ($null -ne $errEscr) -or ($null -ne $erros)
        # Did the disk itself say anything about its health? Zero hours, degrees or wear is what a silent disk reports.
        $leu = ($sabe -or $null -ne $pf -or $horas -gt 0 -or $temp -gt 0 -or $wear -gt 0)

        $sit = 'Não informado'
        $motivos = @()
        if ($pf.PredictFailure -or $dd.Status -eq 'Pred Fail') { $sit = 'Ruim'; $motivos += 'o próprio disco prevê falha (SMART)' }
        if ($abaixo) { $sit = 'Ruim'; $motivos += 'passou do limite do fabricante: ' + $abaixo }
        if ($dd.Status -eq 'Error') { $sit = 'Ruim'; $motivos += 'o Windows informa erro no disco' }
        if ($estado -eq 'Unhealthy') { $sit = 'Ruim'; $motivos += 'o Windows marca o disco como com defeito' }
        if ($vida -eq 0) { $sit = 'Ruim'; $motivos += 'a vida útil do SSD acabou' }
        if ($crit -band 1 -or $falta -gt 0) { $sit = 'Ruim'; $motivos += 'a reserva de blocos bons do SSD está no fim' }
        if ($crit -band 4) { $sit = 'Ruim'; $motivos += 'o SSD avisa que não está mais confiável' }
        if ($crit -band 8) { $sit = 'Ruim'; $motivos += 'o SSD travou a gravação e só aceita leitura' }
        if ($crit -band 16) { $sit = 'Ruim'; $motivos += 'falhou a proteção do SSD contra queda de energia' }
        if ($sit -ne 'Ruim') {
            if ($pend -gt 0) { $sit = 'Atenção'; $motivos += 'há setores que o disco não consegue ler' }
            if ($incorr -gt 0 -or $errLeit -gt 0 -or $errEscr -gt 0 -or $erros -gt 0) { $sit = 'Atenção'; $motivos += 'houve erros que o disco não conseguiu corrigir' }
            if ($hd -and $realoc -gt 0) { $sit = 'Atenção'; $motivos += 'o disco já substituiu setores defeituosos' }
            if ($falta -eq 0 -and $limite -ne 100) { $sit = 'Atenção'; $motivos += 'a reserva de blocos bons do SSD chegou ao limite' }
            if ($motivos.Count) { $motivos += 'faça backup agora' }
            if ($crit -band 2) { $sit = 'Atenção'; $motivos += 'o SSD está fora da temperatura segura (veja a ventilação)' }
            if ($wear -ge 90) { $sit = 'Atenção'; $motivos += 'o SSD está perto do fim da vida útil' }
            if ($estado -eq 'Warning') { $sit = 'Atenção'; $motivos += 'o Windows emitiu um alerta para o disco' }
            if ($dd.Status -eq 'Degraded' -or $dd.Status -eq 'Stressed') { $sit = 'Atenção'; $motivos += 'o Windows informa que o disco não está funcionando normalmente' }
        } else { $motivos += 'faça backup agora' }
        if (-not $motivos.Count) {
            if ($leu) { $sit = 'Boa'; $motivos = @('nenhum problema encontrado') }
            else {
                $motivos = @('o disco não informou seus contadores de saúde, então não dá para garantir que ele está bom')
                if ($estado -eq 'Healthy' -or $dd.Status -eq 'OK') { $motivos = @('o Windows não acusa defeito, mas ' + $motivos[0]) }
                if (-not $admin) { $motivos += 'abra o programa como administrador para tentar ler' }
            }
        }

        $estadoPt = switch ($estado) { 'Healthy' { 'Saudável' } 'Warning' { 'Alerta' } 'Unhealthy' { 'Com defeito' } default { [string]$dd.Status } }

        Sec ('Disco {0} - {1}' -f $i, $dd.Model) @(
            KV 'Situação' $sit
            KV 'Motivo' ($motivos -join '; ')
            KV 'Tipo' $tipo
            KV 'Setores com defeito' $(if (-not $sabe) { 'não informado pelo disco' })
            KV 'Setores realocados' $(if ($realoc -gt 0 -and -not $hd) { "$realoc (em SSD, só informativo)" } else { $realoc })
            KV 'Setores pendentes (instáveis)' $pend
            KV 'Setores incorrigíveis' $incorr
            KV 'Erros de leitura não corrigidos' $errLeit
            KV 'Erros de escrita não corrigidos' $errEscr
            KV 'Erros de cabo / comunicação' $(if ($crc -gt 0) { "$crc (nunca zera: troque o cabo e veja se o número sobe)" } else { $crc })
            KV 'Vida útil restante (SSD)' $(if ($wear -gt 0 -or ($null -ne $wear -and $tipo -and $leu)) { '{0}%' -f (100 - $wear) })
            KV 'Temperatura do disco' $(if ($temp) { '{0} °C' -f $temp })
            KV 'Horas ligado' $(if ($horas) { '{0:N0} h' -f $horas })
            if ($null -ne $crit) {
                KV 'Vezes ligado' ('{0:N0}' -f $vezes)
                KV 'Total gravado' ('{0:N2} TB' -f ([double]$grav * 5.12e-7))
                KV 'Reserva do SSD' $(if ($null -ne $falta) { "$reserva% (limite $limite%)" } else { "$reserva%" })
                KV 'Erros de mídia' $erros
                KV 'Desligamentos inesperados' ('{0:N0}' -f $quedas)
            }
            KV 'Capacidade' (GB $dd.Size)
            KV 'Unidades' (($dd | Get-CimAssociatedInstance -ResultClassName Win32_DiskPartition | Get-CimAssociatedInstance -ResultClassName Win32_LogicalDisk).DeviceID -join ' ')
            KV 'Estado no Windows' $estadoPt
        )
    } catch {
        Sec ('Disco {0} - {1}' -f $i, $dd.Model) @(KV 'Situação' 'Não informado'; KV 'Erro' $_.Exception.Message)
    }
}
if ($i -eq 0) { Sec 'Discos' @(KV 'Situação' 'Não informado'; KV 'Erro' 'O Windows não listou nenhum disco.') }

# File system scan (read-only, online) per lettered volume, each capped at 2 minutes.
$vol = @()
foreach ($v in @(Get-Volume | Where-Object { $_.DriveLetter -and $_.FileSystem -in 'NTFS', 'ReFS' } | Sort-Object DriveLetter)) {
    $r = ''
    if ($admin) {
        $job = Start-Job -ScriptBlock { param($l) [string](Repair-Volume -DriveLetter $l -Scan -ErrorAction Stop) } -ArgumentList $v.DriveLetter
        if (Wait-Job $job -Timeout 120) { $r = [string](Receive-Job $job) } else { Stop-Job $job; $r = 'Timeout' }
        Remove-Job $job -Force
    }
    $txt = switch ($r) {
        'NoErrorsFound' { 'Boa - nenhum erro encontrado' }
        'ScanNeeded' { 'Atenção - precisa de verificação completa (chkdsk)' }
        'SpotFixNeeded' { 'Ruim - há arquivos/estruturas corrompidos, rode "chkdsk /spotfix"' }
        'FullRepairNeeded' { 'Ruim - corrupção grave, rode "chkdsk /f /r"' }
        'Timeout' { 'Não concluída (demorou mais de 2 minutos) - rode "chkdsk /scan"' }
        '' { if ($admin) { 'Não foi possível verificar' } else { 'Requer administrador' } }
        default { $r }
    }
    $vol += KV ('Unidade {0}:' -f $v.DriveLetter) $txt
}
if (-not (Get-Command Get-Volume -ErrorAction SilentlyContinue)) {
    # Windows 7 has no online scan (Repair-Volume): report the "needs chkdsk" flag Windows keeps per volume.
    foreach ($v in @(Get-CimInstance Win32_Volume -Filter 'DriveType=3' | Where-Object { $_.DriveLetter -and $_.FileSystem -eq 'NTFS' } | Sort-Object DriveLetter)) {
        $vol += KV ('Unidade {0}' -f $v.DriveLetter) $(if ($v.DirtyBitSet) { 'Atenção - o Windows marcou para verificação, rode "chkdsk /f"' } else { 'Boa - nenhum problema marcado pelo Windows' })
    }
}
Sec 'Verificação do sistema de arquivos' $vol

ConvertTo-Json -InputObject ([ordered]@{ admin = $admin; s = @($S) }) -Depth 7 -Compress
