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

#[cfg(windows)]
fn analyse() -> Report {
    let out = super::ps_command(include_str!("saude.ps1")).output();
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
                kv("Setores defeituosos (total)", "contagem detalhada disponível apenas no Windows"),
            ],
        }],
    }
}

#[derive(Default)]
pub struct Saude {
    report: Option<Report>,
    rx: Option<Receiver<Report>>,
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
            start = ui.add_enabled(!running, tema::primary(ic, label)).clicked();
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
                            relaunch_as_admin(ui.ctx());
                        }
                    });
                });
            ui.add_space(14.0);
        }
        egui::ScrollArea::vertical().id_salt("saude").show(ui, |ui| {
            let cols = if ui.available_width() > 820.0 { 2 } else { 1 };
            ui.columns(cols, |c| {
                for (n, sec) in r.s.iter().enumerate() {
                    card(&mut c[n % cols], sec, 1000 + n);
                }
            });
        });
    }
}

#[cfg(windows)]
fn relaunch_as_admin(ctx: &egui::Context) {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.display().to_string().replace('\'', "''");
    let ok = super::ps_command(&format!("Start-Process -FilePath '{exe}' -ArgumentList '--tab','1' -Verb RunAs"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
