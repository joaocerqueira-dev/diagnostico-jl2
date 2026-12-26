//! Windows 10/11 optimisation: a list of safe tweaks, applied one by one with a live log.
use super::tema;
use eframe::egui::{self, RichText};
use std::sync::{Arc, Mutex};

/// One tweak: category, title, what it does, whether it's in the "Recomendadas" preset, and its PowerShell.
struct Tweak {
    cat: &'static str,
    title: &'static str,
    desc: &'static str,
    rec: bool,
    ps: &'static str,
}

const RESTORE: &str = r#"
Enable-ComputerRestore -Drive "$env:SystemDrive\" -ErrorAction SilentlyContinue
# Windows allows one restore point per 24 h by default; lift that for this one.
New-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore' -Name SystemRestorePointCreationFrequency -Value 0 -PropertyType DWord -Force | Out-Null
Checkpoint-Computer -Description 'JL2 - antes da otimizacao' -RestorePointType MODIFY_SETTINGS -ErrorAction Stop
'Ponto de restauração criado. Para desfazer tudo: Painel de Controle > Recuperação > Abrir Restauração do Sistema.'
"#;

const TWEAKS: &[Tweak] = &[
    Tweak {
        cat: "Limpeza",
        title: "Arquivos temporários",
        desc: "Apaga o conteúdo das pastas Temp do usuário e do Windows (arquivos em uso são ignorados).",
        rec: true,
        ps: r#"
$tot = 0
foreach ($p in @($env:TEMP, "$env:windir\Temp")) {
    foreach ($f in Get-ChildItem $p -Recurse -Force -File -ErrorAction SilentlyContinue) {
        $s = $f.Length; try { Remove-Item $f.FullName -Force -ErrorAction Stop; $tot += $s } catch {}
    }
    Get-ChildItem $p -Directory -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
}
'Temporários removidos: {0:N0} MB liberados' -f ($tot / 1MB)
"#,
    },
    Tweak {
        cat: "Limpeza",
        title: "Cache do Windows Update",
        desc: "Remove atualizações já baixadas e instaladas (SoftwareDistribution\\Download). O Windows baixa de novo se precisar.",
        rec: true,
        ps: r#"
Stop-Service wuauserv, bits -Force -ErrorAction SilentlyContinue
$d = "$env:windir\SoftwareDistribution\Download"
$s = (Get-ChildItem $d -Recurse -Force -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
Remove-Item "$d\*" -Recurse -Force -ErrorAction SilentlyContinue
Start-Service bits, wuauserv -ErrorAction SilentlyContinue
'Cache do Windows Update limpo: {0:N0} MB liberados' -f ($s / 1MB)
"#,
    },
    Tweak {
        cat: "Limpeza",
        title: "Prefetch",
        desc: "Limpa os dados de pré-carregamento. O Windows os recria; o próximo início pode ser um pouco mais lento.",
        rec: false,
        ps: r#"
$n = @(Get-ChildItem "$env:windir\Prefetch" -Force -File -ErrorAction SilentlyContinue).Count
Remove-Item "$env:windir\Prefetch\*" -Force -ErrorAction SilentlyContinue
"Prefetch limpo: $n arquivos"
"#,
    },
    Tweak {
        cat: "Inicialização e serviços",
        title: "Apps desnecessários na inicialização",
        desc: "Desativa a abertura automática de apps comuns que não são essenciais (Spotify, Discord, Steam, Edge em segundo plano...). Dá para reativar no Gerenciador de Tarefas.",
        rec: false,
        ps: r#"
$pat = 'Spotify|Discord|\bSteam\b|EpicGames|Skype|\bZoom\b|CCleaner|uTorrent|qBittorrent|EADM|\bOrigin\b|Battle\.net|GalaxyClient|Opera Browser Assistant|MicrosoftEdgeAutoLaunch|AdobeGCInvoker|Adobe Creative Cloud|Lghub|Razer'
$sets = @(
    @('HKCU:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'),
    @('HKLM:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'),
    @('HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32')
)
$n = 0
foreach ($s in $sets) {
    $run = Get-Item $s[0] -ErrorAction SilentlyContinue; if (-not $run) { continue }
    foreach ($name in $run.GetValueNames()) {
        if ($name -notmatch $pat) { continue }
        # Same flag the Task Manager writes: first byte 3 = disabled.
        Set-Reg $s[1] $name ([byte[]](3,0,0,0,0,0,0,0,0,0,0,0)) Binary
        "Desativado na inicialização: $name"; $n++
    }
}
if ($n -eq 0) { 'Nenhum app conhecido encontrado na inicialização' } else { "$n app(s) desativado(s). Reativar: Gerenciador de Tarefas > Aplicativos de inicialização" }
"#,
    },
    Tweak {
        cat: "Inicialização e serviços",
        title: "Telemetria do Windows",
        desc: "Reduz o envio de dados de diagnóstico e desativa os serviços de telemetria (DiagTrack, dmwappushservice).",
        rec: true,
        ps: r#"
Set-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection' AllowTelemetry 0 DWord
foreach ($s in 'DiagTrack', 'dmwappushservice') {
    Stop-Service $s -Force -ErrorAction SilentlyContinue
    Set-Service $s -StartupType Disabled -ErrorAction SilentlyContinue
}
'Telemetria reduzida (DiagTrack e dmwappushservice desativados)'
"#,
    },
    Tweak {
        cat: "Inicialização e serviços",
        title: "Serviços e apps em segundo plano",
        desc: "Desativa serviços raramente usados (Fax, Mapas offline, Xbox, demonstração de loja) e impede apps da Loja de rodar em segundo plano.",
        rec: false,
        ps: r#"
foreach ($s in 'Fax', 'MapsBroker', 'RetailDemo', 'XblGameSave', 'XboxNetApiSvc', 'XblAuthManager', 'WMPNetworkSvc') {
    if (Get-Service $s -ErrorAction SilentlyContinue) {
        Stop-Service $s -Force -ErrorAction SilentlyContinue
        Set-Service $s -StartupType Disabled -ErrorAction SilentlyContinue
        "Serviço desativado: $s"
    }
}
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications' GlobalUserDisabled 1 DWord
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Search' BackgroundAppGlobalToggle 0 DWord
'Apps da Loja impedidos de rodar em segundo plano'
"#,
    },
    Tweak {
        cat: "Energia e visual",
        title: "Plano de energia Alto desempenho",
        desc: "Mantém o processador em frequência alta. Em notebooks a bateria dura menos.",
        rec: false,
        ps: r#"
$g = '8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c'
powercfg /setactive $g 2>$null
if ($LASTEXITCODE -ne 0) { powercfg /duplicatescheme $g $g | Out-Null; powercfg /setactive $g }
if ($LASTEXITCODE -ne 0) { throw 'Este computador não oferece o plano Alto desempenho' }
if (Get-CimInstance Win32_Battery) { 'Plano Alto desempenho ativado (notebook: a bateria vai durar menos)' } else { 'Plano Alto desempenho ativado' }
"#,
    },
    Tweak {
        cat: "Energia e visual",
        title: "Plano de energia Desempenho máximo",
        desc: "Plano \"Ultimate Performance\", ainda mais agressivo. Indicado para desktops. Se marcado junto com o anterior, este prevalece.",
        rec: false,
        ps: r#"
$line = powercfg /list | Select-String 'Ultimate Performance|Desempenho M[aá]ximo|Desempenho Final' | Select-Object -First 1
if ($line -and "$line" -match '([0-9a-f]{8}-[0-9a-f-]{27})') { $g = $Matches[1] }
else { $o = powercfg /duplicatescheme e9a42b02-d5df-448d-aa00-03f14749eb61; if ("$o" -match '([0-9a-f]{8}-[0-9a-f-]{27})') { $g = $Matches[1] } }
if (-not $g) { throw 'Este Windows não oferece o plano Desempenho máximo' }
powercfg /setactive $g
'Plano Desempenho máximo ativado'
"#,
    },
    Tweak {
        cat: "Energia e visual",
        title: "Efeitos visuais para desempenho",
        desc: "Desliga animações de janelas e da barra de tarefas, transparência e Aero Peek. A suavização de fontes continua. Vale ao entrar de novo na conta.",
        rec: false,
        ps: r#"
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects' VisualFXSetting 3 DWord
Set-Reg 'HKCU:\Control Panel\Desktop\WindowMetrics' MinAnimate '0' String
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced' TaskbarAnimations 0 DWord
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize' EnableTransparency 0 DWord
Set-Reg 'HKCU:\Software\Microsoft\Windows\DWM' EnableAeroPeek 0 DWord
'Efeitos visuais ajustados para desempenho'
"#,
    },
    Tweak {
        cat: "Rede e sistema",
        title: "Limpar cache de DNS",
        desc: "Resolve sites que não abrem por endereço antigo guardado em cache.",
        rec: true,
        ps: r#"
ipconfig /flushdns | Out-Null
'Cache de DNS limpo'
"#,
    },
    Tweak {
        cat: "Rede e sistema",
        title: "Menus e inicialização mais rápidos",
        desc: "Reduz a espera para abrir menus (400 → 100 ms) e o atraso dos apps de inicialização após o login.",
        rec: true,
        ps: r#"
Set-Reg 'HKCU:\Control Panel\Desktop' MenuShowDelay '100' String
Set-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize' StartupDelayInMSec 0 DWord
'Atraso dos menus e da inicialização reduzido'
"#,
    },
];

#[derive(Default)]
struct Run {
    log: Vec<(bool, String)>,
    step: usize,
    total: usize,
    current: String,
    finished: bool,
}

pub struct Otimizar {
    pick: Vec<bool>,
    restore: bool,
    run: Option<Arc<Mutex<Run>>>,
}

impl Default for Otimizar {
    fn default() -> Self {
        Self { pick: TWEAKS.iter().map(|t| t.rec).collect(), restore: true, run: None }
    }
}

/// What every step starts with.
#[cfg(any(windows, test))]
const PROLOGUE: &str = r#"$ErrorActionPreference='SilentlyContinue'
$ProgressPreference='SilentlyContinue'
[Console]::OutputEncoding=[Text.Encoding]::UTF8
# Writes a registry value, creating the key only if it's missing: on a key that exists, New-Item with Force erases it.
function Set-Reg($key, $name, $value, $type) {
    if (-not (Test-Path -Path $key)) { New-Item -Path $key -Force -ErrorAction Stop | Out-Null }
    Set-ItemProperty -Path $key -Name $name -Value $value -Type $type -ErrorAction Stop
}
"#;

#[cfg(any(windows, test))]
fn script(ps: &str) -> String {
    format!("{PROLOGUE}try {{\n{ps}\n}} catch {{ 'ERRO|' + $_.Exception.Message }}")
}

/// Regression: `New-Item -Force` on a registry key that exists erases it, with every value and subkey, before creating it
/// again. And a refused `Set-ItemProperty` ended in "ajustado".
#[test]
fn registry_tweaks_keep_what_was_there() {
    for (title, ps) in TWEAKS.iter().map(|t| (t.title, t.ps)).chain([("Ponto de restauração", RESTORE)]) {
        assert!(!ps.contains("New-Item "), "{title}: creates a key by itself");
        assert!(!ps.contains("Set-ItemProperty "), "{title}: a refused value wouldn't show");
        assert!(script(ps).starts_with(PROLOGUE));
    }
    let helper = PROLOGUE.split_once("function Set-Reg(").expect("no helper").1;
    let create = helper.split_once("if (-not (Test-Path -Path $key)) { New-Item -Path $key -Force -ErrorAction Stop").expect("creates without looking").1;
    assert!(create.contains("Set-ItemProperty -Path $key ") && create.matches("-ErrorAction Stop").count() == 1);
    assert_eq!(PROLOGUE.matches("New-Item -").count(), 1);
}

/// Regression: "Teams" turned off the one used at work (the personal one doesn't start from this key), and "Zoom" turned
/// off ZoomText, the screen magnifier of people with low vision. "Steam" is also in the middle of "MSTeams".
#[test]
fn startup_tweak_spares_work_and_accessibility() {
    let t = TWEAKS.iter().find(|t| t.title == "Apps desnecessários na inicialização").unwrap();
    let pat = t.ps.split_once("$pat = '").unwrap().1.split_once('\'').unwrap().0;
    // PowerShell's -match for what this list uses: "|", "\." and "\bword\b", ignoring case.
    let disabled = |name: &str| {
        let name = name.to_lowercase();
        pat.split('|').any(|p| {
            let word = p.strip_prefix("\\b").and_then(|p| p.strip_suffix("\\b"));
            let text = word.unwrap_or(p).replace("\\.", ".").to_lowercase();
            assert!(!text.contains(['\\', '(', '[', '*', '+', '?', '^', '$']), "the test can't read {p}");
            let part_of_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            name.match_indices(&text).any(|(i, m)| word.is_none() || !part_of_word(name[..i].chars().last()) && !part_of_word(name[i + m.len()..].chars().next()))
        })
    };
    for name in ["com.squirrel.Teams.Teams", "MSTeams", "ZoomText", "ZoomText 2024", "OriginalDriverTray"] {
        assert!(!disabled(name), "{name}");
    }
    for name in ["Zoom", "Spotify", "Discord", "EADM", "Origin", "Steam", "Battle.net", "MicrosoftEdgeAutoLaunch_0A1B"] {
        assert!(disabled(name), "{name}");
    }
    assert!(!t.desc.contains("Teams"));
}

/// Runs one PowerShell step; returns its output lines and whether it succeeded.
#[cfg(windows)]
fn step(ps: &str) -> (bool, Vec<String>) {
    let text = super::run_ps(&script(ps)).unwrap_or_else(|| "ERRO|O PowerShell não respondeu".into());
    let lines: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    let ok = !lines.iter().any(|l| l.starts_with("ERRO|"));
    (ok, lines.into_iter().map(|l| l.trim_start_matches("ERRO|").to_string()).collect())
}

#[cfg(not(windows))]
fn step(_ps: &str) -> (bool, Vec<String>) {
    (false, vec!["Disponível apenas no Windows 10 e 11".into()])
}

fn apply(jobs: Vec<(&'static str, &'static str)>, run: Arc<Mutex<Run>>, ctx: egui::Context) {
    for (i, (title, ps)) in jobs.into_iter().enumerate() {
        {
            let mut r = run.lock().unwrap();
            r.step = i;
            r.current = title.into();
        }
        ctx.request_repaint();
        let (ok, lines) = step(ps);
        let mut r = run.lock().unwrap();
        r.log.push((ok, format!("{} {title}", if ok { "✔" } else { "✖" })));
        r.log.extend(lines.into_iter().map(|l| (ok, format!("    {l}"))));
        // Without the restore point, nothing else runs.
        if !ok && ps == RESTORE {
            r.log.push((false, "Otimização cancelada: o ponto de restauração não foi criado. Desmarque essa opção para aplicar mesmo assim.".into()));
            break;
        }
    }
    let mut r = run.lock().unwrap();
    r.step = r.total;
    r.finished = true;
    ctx.request_repaint();
}

impl Otimizar {
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        let running = self.run.as_ref().is_some_and(|r| !r.lock().unwrap().finished);
        let chosen = self.pick.iter().filter(|b| **b).count();
        let mut go = false;
        tema::page_header(ui, "Otimização", "Ajustes seguros para deixar o Windows 10 e 11 mais leve", |ui| {
            go = ui.add_enabled(cfg!(windows) && !running && chosen > 0, tema::primary("play", "Aplicar selecionadas")).clicked();
            ui.add_enabled_ui(!running, |ui| {
                if ui.add(tema::secondary("circle-check", "Recomendadas")).clicked() {
                    self.pick = TWEAKS.iter().map(|t| t.rec).collect();
                    self.restore = true;
                }
                let all = chosen == TWEAKS.len();
                if ui.add(tema::ghost("clipboard-list", if all { "Limpar seleção" } else { "Selecionar tudo" })).clicked() {
                    self.pick.iter_mut().for_each(|b| *b = !all);
                }
            });
        });
        if !cfg!(windows) {
            super::notice(ui, "Disponível apenas no Windows 10 e 11. Neste computador a lista é só para consulta.");
        } else if !super::is_admin() {
            super::admin_notice(ui, "As otimizações precisam de permissão de administrador.", 3);
        }
        if go {
            let mut jobs: Vec<(&str, &str)> = Vec::new();
            if self.restore {
                jobs.push(("Ponto de restauração", RESTORE));
            }
            jobs.extend(TWEAKS.iter().zip(&self.pick).filter(|(_, b)| **b).map(|(t, _)| (t.title, t.ps)));
            let run = Arc::new(Mutex::new(Run { total: jobs.len(), ..Default::default() }));
            let (r, ctx) = (run.clone(), ui.ctx().clone());
            std::thread::spawn(move || apply(jobs, r, ctx));
            self.run = Some(run);
        }

        egui::ScrollArea::vertical().id_salt("otim").show(ui, |ui| {
            if let Some(run) = &self.run {
                let r = run.lock().unwrap();
                tema::card(true).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if r.finished {
                            let fails = r.log.iter().filter(|(ok, l)| !ok && !l.starts_with("    ")).count();
                            tema::inline(ui, if fails == 0 { "circle-check" } else { "triangle-warning" }, if fails == 0 { p.success } else { p.warning });
                            let msg = if fails == 0 { "Otimização concluída".to_string() } else { format!("Concluída com {fails} item(ns) com problema") };
                            ui.label(RichText::new(msg).family(tema::bold()));
                            ui.label(RichText::new("Reinicie o computador para aplicar tudo.").color(p.muted));
                        } else {
                            ui.add(egui::Spinner::new().color(p.accent));
                            ui.label(RichText::new(format!("{} ({} de {})", r.current, r.step + 1, r.total)).family(tema::bold()));
                        }
                    });
                    ui.add_space(8.0);
                    ui.add(egui::ProgressBar::new(r.step as f32 / r.total.max(1) as f32).fill(p.accent).corner_radius(6));
                    ui.add_space(10.0);
                    egui::Frame::new().fill(p.bg).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(tema::R_MD).inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().id_salt("otim-log").max_height(170.0).stick_to_bottom(true).show(ui, |ui| {
                            if r.log.is_empty() {
                                ui.label(RichText::new("Iniciando...").monospace().color(p.muted));
                            }
                            for (ok, line) in &r.log {
                                let col = if !ok { p.danger } else if line.starts_with("    ") { p.muted } else { p.text };
                                ui.label(RichText::new(line).monospace().size(12.5).color(col));
                            }
                        });
                    });
                });
                ui.add_space(16.0);
            }

            ui.add_enabled_ui(!running, |ui| {
                tema::label(ui, "Segurança");
                tema::card(false).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    row(ui, &mut self.restore, "database-backup-corner", "Criar ponto de restauração antes", "Permite desfazer todas as mudanças pela Restauração do Sistema do Windows. Recomendado.", true);
                });
                ui.add_space(16.0);
                let mut cats: Vec<&str> = TWEAKS.iter().map(|t| t.cat).collect();
                cats.dedup();
                for cat in cats {
                    tema::label(ui, cat);
                    tema::card(false).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (k, j) in (0..TWEAKS.len()).filter(|j| TWEAKS[*j].cat == cat).enumerate() {
                            if k > 0 {
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            let t = &TWEAKS[j];
                            row(ui, &mut self.pick[j], icon_for(cat), t.title, t.desc, t.rec);
                        }
                    });
                    ui.add_space(16.0);
                }
                ui.add_space(20.0);
            });
        });
    }
}

fn icon_for(cat: &str) -> &'static str {
    match cat {
        "Limpeza" => "folder",
        "Inicialização e serviços" => "rotate-right",
        "Energia e visual" => "gauge",
        _ => "wifi-high",
    }
}

/// A selectable option: checkbox, icon tile, title with a "Recomendado" badge, and a muted description.
fn row(ui: &mut egui::Ui, on: &mut bool, icon: &str, title: &str, desc: &str, rec: bool) {
    let p = tema::c();
    ui.horizontal(|ui| {
        ui.checkbox(on, "");
        tema::icon(ui, icon, p.accent_text, 34.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(15.0).family(tema::semi()).color(p.text));
                if rec {
                    tema::badge(ui, "Recomendado", p.success);
                }
            });
            ui.add(egui::Label::new(RichText::new(desc).size(13.0).color(p.muted)).wrap());
        });
    });
}
