//! Disk health tab: SMART counters, bad sectors and a file-system scan.
use super::{Section, card, kv};
use eframe::egui;
use serde::Deserialize;
use std::sync::mpsc::{Receiver, channel};

#[derive(Deserialize, Default)]
pub struct Report {
    pub admin: bool,
    pub s: Vec<Section>,
}

/// `saude.ps1` with its parameter.
#[cfg(any(windows, test))]
fn script(nvme: &[(u32, super::nvme::Health)]) -> String {
    format!("{}\n{}", super::nvme::table(nvme), include_str!("saude.ps1"))
}

#[cfg(windows)]
fn analyse() -> Report {
    let out = super::ps_command(&script(&super::nvme::read_all())).output();
    let (stdout, stderr) = match &out {
        Ok(o) => (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => (String::new(), e.to_string()),
    };
    stdout
        .find('{')
        .and_then(|i| serde_json::from_str(stdout[i..].trim()).ok())
        .unwrap_or_else(|| {
            // Show what PowerShell said so the problem can be reported.
            let detail: String = format!("{stderr} {stdout}").trim().chars().take(400).collect();
            Report {
                admin: false,
                s: vec![Section {
                    t: "Erro".into(),
                    i: vec![kv("Situação", "Não foi possível ler os discos"), kv("Detalhe", if detail.is_empty() { "sem resposta do PowerShell".into() } else { detail })],
                }],
            }
        })
}

#[cfg(not(windows))]
fn analyse() -> Report {
    // macOS only exposes a pass/fail SMART verdict through diskutil.
    let out = std::process::Command::new("diskutil").args(["info", "disk0"]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let field = |name: &str| {
        text.lines().find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim_start_matches(':').trim().to_string()))
    };
    let smart = field("SMART Status").unwrap_or_default();
    let sit = match smart.as_str() {
        "Verified" => "Boa",
        "" => "Não informado",
        _ => "Ruim",
    };
    Report {
        admin: true,
        s: vec![Section {
            t: format!("Disco 1 - {}", field("Device / Media Name").unwrap_or("disco interno".into())),
            i: vec![
                kv("Situação", sit),
                kv("Estado SMART", if smart.is_empty() { "não informado".into() } else { smart }),
                kv("Setores com defeito", "contagem detalhada disponível apenas no Windows"),
            ],
        }],
    }
}

#[derive(Default)]
pub struct Saude {
    report: Option<Report>,
    rx: Option<Receiver<Report>>,
    pub(super) speed: super::velocidade::Velocidade,
}

impl Saude {
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        use super::tema;
        if let Some(r) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.report = Some(r);
            self.rx = None;
        }
        let running = self.rx.is_some();
        let mut start = false;
        tema::page_header(ui, "Saúde do disco", "Setores defeituosos, erros, desgaste e integridade de cada SSD/HD", |ui| {
            let (ic, label) = if self.report.is_some() { ("rotate-right", "Analisar novamente") } else { ("play", "Iniciar análise") };
            start = ui.add_enabled(!running && !self.speed.running(), tema::primary(ic, label)).clicked();
        });
        if start {
            let (tx, rx) = channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(analyse());
                ctx.request_repaint();
            });
            self.rx = Some(rx);
        }

        if running || self.report.is_none() {
            tema::card_frame().inner_margin(32).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    if running {
                        ui.add(egui::Spinner::new().size(40.0).color(tema::c().accent));
                        ui.add_space(14.0);
                        ui.label(egui::RichText::new("Analisando os discos...").size(18.0).family(tema::bold()));
                        ui.label(egui::RichText::new("A verificação do sistema de arquivos pode levar alguns minutos.").color(tema::c().muted));
                    } else {
                        tema::icon(ui, "hard-drive", tema::c().accent_text, 64.0);
                        ui.add_space(14.0);
                        ui.label(egui::RichText::new("Verifique a saúde dos seus discos").size(20.0).family(tema::bold()));
                        ui.label(egui::RichText::new("Clique em “Iniciar análise” para examinar cada SSD/HD deste computador.").color(tema::c().muted));
                        ui.add_space(16.0);
                        ui.horizontal_wrapped(|ui| {
                            for chip in ["Setores defeituosos", "Erros de leitura/escrita", "Vida útil do SSD", "Temperatura", "Sistema de arquivos"] {
                                tema::chip(ui, chip);
                            }
                        });
                    }
                });
            });
            if !running {
                ui.add_space(16.0);
                egui::ScrollArea::vertical().id_salt("velocidade").show(ui, |ui| self.speed.ui(ui, &[]));
            }
            return;
        }
        let Some(r) = &self.report else { return };
        if !r.admin {
            egui::Frame::new()
                .fill(tema::c().warning.gamma_multiply(0.12))
                .stroke(egui::Stroke::new(1.0, tema::c().warning.gamma_multiply(0.5)))
                .corner_radius(12)
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        tema::inline(ui, "triangle-warning", tema::c().warning);
                        ui.label("Sem permissão de administrador, o Windows esconde parte dos contadores de setores e não permite verificar o sistema de arquivos.");
                        #[cfg(windows)]
                        if ui.add(tema::secondary("shield-check", "Abrir como administrador")).clicked() {
                            super::relaunch_as_admin(ui.ctx(), 1);
                        }
                    });
                });
            ui.add_space(14.0);
        }
        egui::ScrollArea::vertical().id_salt("saude").show(ui, |ui| {
            self.speed.ui(ui, &r.s);
            let cols = if ui.available_width() > 820.0 { 2 } else { 1 };
            ui.columns(cols, |c| {
                for (n, sec) in r.s.iter().enumerate() {
                    card(&mut c[n % cols], sec, 1000 + n);
                }
            });
        });
    }
}

/// Evaluates a condition of the script (`-or` of `-and`s) with these values. A variable with no value is $null, unless
/// the script defines it as another condition in parentheses.
#[cfg(test)]
fn holds(script: &str, cond: &str, vars: &[(&str, &str)]) -> bool {
    let val = |n: &str| vars.iter().find(|v| v.0 == n).map(|v| v.1);
    let num = |n: &str| val(n).map_or(0.0, |v| v.parse::<f64>().unwrap());
    let term = |t: &str| {
        let t = t.trim().trim_matches(['(', ')']);
        if let Some(n) = t.strip_prefix("-not ") {
            num(n) == 0.0
        } else if let Some(n) = t.strip_prefix("$null -ne ") {
            val(n).is_some()
        } else if let Some((n, s)) = t.split_once(" -eq ") {
            val(n) == Some(s.trim_matches('\''))
        } else if let Some((n, x)) = t.split_once(" -gt ") {
            num(n) > x.parse().unwrap()
        } else if let Some((n, x)) = t.split_once(" -ge ") {
            num(n) >= x.parse().unwrap()
        } else if let Some((n, x)) = t.split_once(" -ne ") {
            match x.parse::<f64>() {
                Ok(x) => num(n) != x,
                Err(_) => val(n) != Some(x.trim_matches('\'')),
            }
        } else if let Some((n, x)) = t.split_once(" -band ") {
            num(n) as u64 & x.parse::<u64>().unwrap() != 0
        } else {
            assert!(t.starts_with('$') && !t.contains(' '), "the test can't read: {t}");
            let def = script.lines().find_map(|l| l.trim().strip_prefix(&format!("{t} = (")));
            val(t).is_some_and(|v| v != "0" && !v.is_empty()) || def.is_some_and(|d| holds(script, d, vars))
        }
    };
    let any: Vec<_> = cond.split(" -or ").collect();
    // PowerShell gives -and and -or the same precedence: mixed, the -and needs its parentheses.
    assert!(any.len() == 1 || any.iter().all(|c| !c.contains(" -and ") || c.starts_with('(')), "{cond}");
    any.into_iter().any(|c| c.split(" -and ").all(term))
}

/// Regression: USB, RAID and virtual disks, or any disk without administrator, were "Boa" with nothing read.
#[test]
fn a_disk_is_only_good_when_it_was_read() {
    let s = include_str!("saude.ps1");
    // The condition of the branch that finds nothing wrong.
    let before = s.split_once("'nenhum problema encontrado'").unwrap().0;
    let cond = before.rsplit_once("if (").unwrap().1.split_once(") {").unwrap().0;
    let good = |vars: &[(&str, &str)]| holds(s, cond, &[&[("$estado", "Healthy"), ("$dd.Status", "OK")], vars].concat());
    assert!(!good(&[]), "nothing read");
    assert!(!good(&[("$wear", "0")]), "a zero proves nothing");
    for read in ["$realoc", "$pend", "$incorr", "$errLeit", "$errEscr", "$erros", "$pf"] {
        assert!(good(&[(read, "0")]), "{read}");
    }
    for nvme in ["$horas", "$temp", "$wear"] {
        assert!(good(&[(nvme, "3")]), "{nvme}");
    }
    // No other place gives a "Boa".
    assert_eq!(s.matches("$sit = 'Boa'").count(), 1);
    assert!(before.ends_with("{ $sit = 'Boa'; $motivos = @("));
    let p = super::tema::c();
    assert!(super::tema::status_color("Não informado") == Some(p.muted) && p.muted != p.success);
}

/// Regression: hard disks report Wear 0, shown as "Vida útil restante (SSD): 100%".
#[test]
fn hard_disks_have_no_wear() {
    let s = include_str!("saude.ps1");
    // The only place that reads it already knows the type, and leaves out hard disks.
    let (before, after) = s.split_once("$rc.Wear").unwrap();
    assert!(before.contains("$tipo = switch") && before.ends_with("$wear = if ($tipo -ne 'HD') { "));
    assert!(!after.contains("$rc.Wear"));
}

/// The worst verdict among the lines `if (...) { $sit = '...'; $motivos += ...` of the script.
#[cfg(test)]
fn verdict(vars: &[(&str, &str)]) -> &'static str {
    let s = include_str!("saude.ps1");
    let given: Vec<_> = s
        .lines()
        .filter_map(|l| l.trim().strip_prefix("if (")?.split_once(") { $sit = '"))
        .filter_map(|(cond, rest)| Some((cond, rest.split_once("'; $motivos += ")?.0)))
        .filter(|(cond, _)| holds(s, cond, vars))
        .map(|(_, v)| v)
        .collect();
    ["Ruim", "Atenção"].into_iter().find(|v| given.contains(v)).unwrap_or("")
}

/// Regression: a disk whose Status was "Error" or "Degraded" was "Boa" when its counters were zero.
#[test]
fn bad_signs_count_with_or_without_counters() {
    for zeros in [&[][..], &[("$realoc", "0"), ("$pend", "0"), ("$incorr", "0"), ("$wear", "0")]] {
        let with = |sign: (&'static str, &'static str)| verdict(&[zeros, &[sign]].concat());
        assert_eq!(verdict(zeros), "");
        assert_eq!(with(("$dd.Status", "OK")), "");
        for bad in [("$pf.PredictFailure", "1"), ("$dd.Status", "Pred Fail"), ("$dd.Status", "Error"), ("$estado", "Unhealthy")] {
            assert_eq!(with(bad), "Ruim", "{bad:?}");
        }
        for warn in [("$dd.Status", "Degraded"), ("$dd.Status", "Stressed"), ("$estado", "Warning")] {
            assert_eq!(with(warn), "Atenção", "{warn:?}");
        }
    }
    assert_eq!((verdict(&[("$wear", "89")]), verdict(&[("$wear", "90")])), ("", "Atenção"));
}

/// Regression: attribute 198 at zero hid the errors of 187. The greater of the two counts, never their sum.
#[test]
fn neither_error_attribute_hides_the_other() {
    let s = include_str!("saude.ps1");
    let def = s.lines().find_map(|l| l.trim().strip_prefix("$incorr = ")).unwrap();
    assert_eq!(def, "if ($hd) { @((Conta $at[198]), (Conta $at[187]) | Where-Object { $null -ne $_ } | Sort-Object -Descending)[0] }");
}

/// Regression: one bad sector in a hard disk was "Ruim", and so was a healthy SSD whose maker uses 187, 197 or 198 for
/// something else. Old cable errors, which are never cleared, kept a good disk in "Atenção".
#[test]
fn raw_counters_warn_only_on_hard_disks() {
    let s = include_str!("saude.ps1");
    let def = |name: &str| s.lines().find_map(|l| l.trim().strip_prefix(&format!("{name} = "))).unwrap();
    for sign in ["$realoc", "$pend", "$incorr", "$errLeit", "$errEscr"] {
        assert_eq!((verdict(&[("$hd", "1"), (sign, "0")]), verdict(&[("$hd", "1"), (sign, "3")])), ("", "Atenção"), "{sign}");
    }
    // An unknown type is as careful as a hard disk; in an SSD, 5 only informs and the others aren't even read.
    assert_eq!(def("$hd"), "$tipo -notlike 'SSD*'");
    assert_eq!(verdict(&[("$realoc", "3")]), "");
    assert!(def("$pend").starts_with("if ($hd) {") && def("$incorr").starts_with("if ($hd) {"));
    assert_eq!(verdict(&[("$hd", "1"), ("$crc", "900")]), "");
    // 16 bits, and all ones is "not supported".
    assert!(s.contains("function Conta($r) { if ($null -ne $r -and $r % 4294967296 -ne 4294967295) { $r % 65536 } }"));
    // No total: pending and reallocated sectors may be the same ones.
    assert!(!s.contains("$ruins"));
}

#[test]
fn life_left_needs_a_reading() {
    let s = include_str!("saude.ps1");
    let cond = s.split_once("KV 'Vida útil restante (SSD)' $(if (").unwrap().1.split_once(") {").unwrap().0;
    let shown = |tipo: &'static str, wear: &'static str, temp: &'static str| holds(s, cond, &[("$tipo", tipo), ("$wear", wear), ("$temp", temp)]);
    assert!(shown("SSD", "0", "40") && shown("SSD", "7", "0") && shown("", "7", "0"));
    // An unknown type may be a hard disk; and a zero with nothing else read isn't "100%".
    assert!(!shown("", "0", "40") && !shown("SSD", "0", "0"));
}

/// The attributes `SmartAttrs` finds in this block, walking it the way the script does.
#[cfg(test)]
fn smart_attrs(block: &[u8; 512]) -> std::collections::HashMap<u8, u64> {
    let s = include_str!("saude.ps1");
    let last = s.split_once("for ($o = 2; $o + 12 -le ").unwrap().1.split_once("; $o += 12)").unwrap().0;
    let end = last.parse().unwrap_or(block.len()); // "$bytes.Count"
    let mut found = std::collections::HashMap::new();
    for o in (2..).step_by(12).take_while(|o| o + 12 <= end).filter(|&o| block[o] != 0) {
        found.insert(block[o], (0..6).rev().fold(0, |raw, b| raw * 256 + block[o + 5 + b] as u64));
    }
    found
}

/// Regression: the bytes after the 30 entries were read as attributes too. A drive whose byte 374 is 5 (minutes of a
/// self-test, common in WD) had its 37 reallocated sectors replaced by zero and was "Boa".
#[test]
fn smart_table_ends_after_thirty_entries() {
    let mut block = [0; 512];
    block[2..14].copy_from_slice(&[5, 51, 0, 199, 199, 37, 0, 0, 0, 0, 0, 0]);
    block[350..362].copy_from_slice(&[197, 50, 0, 200, 200, 2, 0, 0, 0, 0, 0, 0]); // the 30th entry
    block[374] = 5;
    assert_eq!(smart_attrs(&block), [(5, 37), (197, 2)].into());
}

/// The maker's own limits, which only the drive's yes/no forecast stood for before.
#[test]
fn a_value_below_the_makers_limit_is_bad() {
    let s = include_str!("saude.ps1");
    assert_eq!((verdict(&[("$abaixo", "")]), verdict(&[("$abaixo", "atributo 184")])), ("", "Ruim"));
    assert!(s.contains("Get-CimInstance -Namespace root\\wmi MSStorageDriver_FailurePredictThresholds"));
    let f = s.split_once("function Abaixo($v, $t) {").unwrap().1.split_once("\n}").unwrap().0;
    // By the attribute's number, not its place in the table; below, not at, the limit; an absent limit is 0, never reached.
    assert!(f.contains("$lim[[int]$t[$o]] = [int]$t[$o + 1]") && f.contains("$val = [int]$v[$o + 3]"));
    assert!(f.contains("if ($val -lt [int]$lim[$id]) { $id }"));
    assert!(f.contains("$id -eq 190 -or $id -eq 194"));
    // The same block twice has no limits in it.
    assert!(f.contains("-or \"$v\" -eq \"$t\") { return }"));
}

/// Regression: the hours came from a counter of Windows that stops at 65,535, and any byte was a temperature.
#[test]
fn hours_and_temperature_come_from_the_drive() {
    let s = include_str!("saude.ps1");
    assert!(s.contains("$horas = if ($hLog) { $hLog } elseif ($at[9] % 16777216) { $at[9] % 16777216 } else { $rc.PowerOnHours }"));
    assert!(s.contains("if ($horas -gt 201480) { $horas = $null }"));
    assert!(s.contains("$temp = @($tLog, $rc.Temperature, ($at[194] % 256), ($at[190] % 256) | Where-Object { $_ -ge 1 -and $_ -le 99 })[0]"));
}

/// The life left in a SATA SSD, from the attribute of its maker and only when Windows says nothing.
#[test]
fn sata_life_left_depends_on_the_maker() {
    let s = include_str!("saude.ps1");
    let block = s.split_once("$vida = if ($tipo -eq 'SSD' -and -not $wear) {").unwrap().1.split_once("$null -ne $vida").unwrap().0;
    // What a pattern of the script matches, for the few signs it uses.
    let matches = |pattern: &str, model: &str| {
        pattern.split("|^").any(|p| match p.trim_start_matches('^') {
            "(Crucial|Micron|MTFD|CT\\d.*SSD)" => ["Crucial", "Micron", "MTFD"].iter().any(|m| model.starts_with(m)) || model.starts_with("CT") && model.contains("SSD"),
            "WDC? " => model.starts_with("WD ") || model.starts_with("WDC "),
            "SanDisk (SDSSD[AH]|SSD PLUS)" => ["SDSSDA", "SDSSDH", "SSD PLUS"].iter().any(|m| model.starts_with(&format!("SanDisk {m}"))),
            "KINGSTON +SA400" => model.strip_prefix("KINGSTON ").is_some_and(|m| m.trim_start().starts_with("SA400")),
            plain => model.to_lowercase().starts_with(&plain.to_lowercase()),
        })
    };
    let attribute = |model: &str| {
        let line = block.lines().find(|l| l.trim().strip_prefix('\'').and_then(|l| l.split_once("' {")).is_some_and(|(p, _)| matches(p, model)))?;
        ["177", "202", "233", "231", "230"].into_iter().find(|n| line.contains(n))
    };
    for (model, id) in [
        ("Samsung SSD 860 EVO 500GB", Some("177")),
        ("SAMSUNG MZ7LN256HAJQ-000L1", Some("177")),
        ("CT500MX500SSD1", Some("202")),
        ("INTEL SSDSC2KW256G8", Some("233")),
        ("KINGSTON SA400S37240G", Some("231")),
        ("KINGSTON  SA400S37480G", Some("231")),
        ("WDC WDS240G2G0A-00JH30", Some("230")),
        ("SanDisk SDSSDA240G", Some("230")),
        // There the attribute has another meaning, or wasn't checked.
        ("KINGSTON SKC600256G", None),
        ("SanDisk SDSSDP128G", None),
        ("SanDisk SDSSDX120GG25", None),
        ("ADATA SU650", None),
        ("", None),
    ] {
        assert_eq!(attribute(model), id, "{model}");
    }
    assert!(block.contains("if ($vida -gt 100) { $vida = $null }"));
    assert_eq!([verdict(&[("$vida", "0")]), verdict(&[("$vida", "1")]), verdict(&[])], ["Ruim", "", ""]);
}

/// What the health log of an NVMe drive says decides, where Windows only gave wear, temperature and hours.
#[test]
fn nvme_log_gives_the_verdict() {
    let s = include_str!("saude.ps1");
    // The numbers in the order of `nvme::Health`; with no log all are $null, and what Windows knows stays.
    // Regression: the adapter may answer for another disk, and a failing hard disk became a healthy "SSD NVMe".
    let mine = s.split_once("$crit, $tLog, $reserva, $limite, $uso, $grav, $vezes, $hLog, $quedas, $erros = if (").expect("any disk takes the log").1;
    let (cond, rest) = mine.split_once(") { ").unwrap();
    assert!(rest.starts_with("$Nvme[[int]$dd.Index] }\n"));
    let takes = |tipo: &'static str, smart: &'static str| holds(s, cond, &[("$tipo", tipo), ("$at.Count", smart)]);
    assert!(takes("SSD NVMe", "0") && takes("SSD NVMe", "20") && takes("", "0") && takes("SSD", "0"));
    assert!(!takes("HD", "0") && !takes("HD", "20") && !takes("SSD", "20") && !takes("", "20"));
    assert!(s.contains("if ($null -ne $crit) { $tipo = 'SSD NVMe' }"));
    // The life used may pass 100%: nothing is left then, never less than nothing.
    let shown = s.split_once("if ($null -ne $uso) { $wear = $uso }\n").unwrap().1;
    assert!(shown.trim_start().starts_with("if ($wear -gt 100) { $wear = 100 }") && !shown.contains("; $wear = "));
    assert!(s.contains("$falta = if ($limite -ge 1 -and $limite -le 100) { $limite - $reserva }"));
    for (bits, sit) in [("1", "Ruim"), ("4", "Ruim"), ("8", "Ruim"), ("16", "Ruim"), ("2", "Atenção"), ("6", "Ruim"), ("0", ""), ("32", "")] {
        assert_eq!(verdict(&[("$crit", bits)]), sit, "warning bits {bits}");
    }
    let spare = |falta: &'static str, limite: &'static str| verdict(&[("$crit", "0"), ("$falta", falta), ("$limite", limite)]);
    assert_eq!((spare("-90", "10"), spare("0", "10"), spare("1", "10"), spare("0", "100")), ("", "Atenção", "Ruim", ""));
    assert_eq!((verdict(&[("$erros", "0")]), verdict(&[("$erros", "2")])), ("", "Atenção"));
    // Units of 512,000 bytes: 1,953,125 of them are 1 TB (decimal, as the makers count).
    let tb: f64 = s.split_once("KV 'Total gravado' ('{0:N2} TB' -f ([double]$grav * ").unwrap().1.split_once("))").unwrap().0.parse().unwrap();
    assert!((1_953_125.0 * tb - 1.0).abs() < 1e-12, "{tb}");
}

/// Windows refuses to start a program whose command line passes 32,767 characters.
#[test]
fn the_script_fits_in_the_command_line() {
    let worst = [255, 65535 - 273, 255, 255, 255, u64::MAX, u64::MAX, u64::MAX, u64::MAX, u64::MAX];
    let disks: Vec<_> = (16..32).map(|n| (n, worst)).collect();
    let utf16: Vec<u8> = super::lean(&script(&disks)).encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let line = "\"powershell\" -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ".len() + super::b64(&utf16).len();
    assert!(line < 32_767, "{line}");
}

/// Whoever sees a bad counter must be told to back up, right after the reasons that come from counters.
#[test]
fn bad_counters_ask_for_a_backup() {
    let s = include_str!("saude.ps1");
    let (counters, others) = s.split_once("            if ($motivos.Count) { $motivos += 'faça backup agora' }\n").unwrap();
    let block = counters.rsplit_once("if ($sit -ne 'Ruim') {").unwrap().1;
    for sign in ["$pend -gt 0", "$incorr -gt 0", "$errLeit -gt 0", "$errEscr -gt 0", "$erros -gt 0", "$realoc -gt 0", "$falta -eq 0"] {
        assert!(block.contains(sign), "{sign}");
    }
    // And when it's "Ruim", always.
    assert!(others.contains("\n        } else { $motivos += 'faça backup agora' }\n"));
}

/// Each table comes from its own class and goes in its own place: swapped, the limits would be read as values.
#[test]
fn values_and_limits_are_not_swapped() {
    let s = include_str!("saude.ps1");
    for (list, class, one) in [("$smart", "FailurePredictData", "$sm"), ("$pred", "FailurePredictStatus", "$pf"), ("$lims", "FailurePredictThresholds", "$lm")] {
        assert!(s.contains(&format!("{list} = @(Get-CimInstance -Namespace root\\wmi MSStorageDriver_{class})\n")), "{class}");
        assert!(s.contains(&format!(" {one} = {list} | Where-Object {{ $pnp -and ")), "{one}");
    }
    assert!(s.contains("function Abaixo($v, $t) {") && s.contains("@(Abaixo $sm.VendorSpecific $lm.VendorSpecific | "));
}

/// `$vida` is what is left and `$wear` what is used; and an attribute that isn't there is no life at zero.
#[test]
fn life_left_is_not_taken_for_wear() {
    let s = include_str!("saude.ps1");
    assert!(s.contains("if ($null -ne $vida) { $wear = 100 - $vida }"));
    assert!(s.contains("{ '{0}%' -f (100 - $wear) }"));
    assert!(s.contains("elseif ($null -ne $at[231]) { $at[231] % 256 }"));
    assert!(s.contains("if ($null -ne $at[230]) { [Math]::Max(0, 100 - "));
}
