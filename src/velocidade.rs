//! Disk speed test (part of "Saúde do disco"): writes a 1 GiB temporary file and reads it back, as CrystalDiskMark does.
use super::{Section, kv, tema, usb::lk};
use eframe::egui;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The only name this test creates or erases.
const FILE: &str = "jl2-teste-de-velocidade.tmp";
const MIB: usize = 1 << 20;
/// Without the cache of Windows, sizes, positions and the memory itself must be multiples of the drive's sector.
const PAGE: usize = 4096;
/// How much to write and for how long to read; the tests use a small one.
struct Plan {
    size: u64,
    /// With less than this the drive's own cache could answer for it.
    min: u64,
    write_limit: Duration,
    round: Duration,
    /// Besides the first one, which only warms up.
    rounds: usize,
    /// Above it something else answered, not the drive.
    max_mbps: f64,
}

/// The ceiling is PCIe 5.0 x4, the fastest connection a drive has.
const PLAN: Plan = Plan { size: 1 << 30, min: 512 << 20, write_limit: Duration::from_secs(30), round: Duration::from_secs(5), rounds: 3, max_mbps: 15_754.0 };

#[derive(Debug, PartialEq)]
enum End {
    Canceled,
    Failed(String),
}

fn failed(what: &str) -> impl Fn(io::Error) -> End {
    move |e| End::Failed(format!("{what}: {e}"))
}

#[derive(Clone, Copy, Debug)]
struct Rate {
    mbps: f64, // decimal, like the makers and CrystalDiskMark
    iops: f64,
}

fn rate(ops: u64, block: usize, secs: f64) -> Rate {
    Rate { mbps: ops as f64 * block as f64 / secs / 1e6, iops: ops as f64 / secs }
}

/// A number no drive can reach is a failed measurement, never a result.
fn possible(r: Rate, plan: &Plan) -> Result<Rate, End> {
    if r.mbps > 0.0 && r.mbps <= plan.max_mbps {
        Ok(r)
    } else {
        Err(End::Failed("Medição inválida: o resultado é impossível para um disco. Tente de novo.".into()))
    }
}

fn best(rounds: Vec<Rate>, plan: &Plan) -> Result<Rate, End> {
    possible(rounds.into_iter().max_by(|a, b| a.mbps.total_cmp(&b.mbps)).unwrap_or(Rate { mbps: 0.0, iops: 0.0 }), plan)
}

struct Speeds {
    written: u64,
    write: Rate,
    seq8: Rate,
    seq1: Rate,
    rnd4k: Rate,
}

impl Speeds {
    fn section(&self, unit: &str) -> Section {
        let num = |v: f64, places: usize| format!("{v:.places$}").replace('.', ",");
        let mbps = |r: Rate| format!("{} MB/s", num(r.mbps, 1));
        let size = if self.written == 1 << 30 { "1 GiB".to_string() } else { format!("{} MiB", self.written >> 20) };
        Section {
            t: format!("Resultado da velocidade - {unit}"),
            i: vec![
                kv("Leitura sequencial (fila 8)", mbps(self.seq8)),
                kv("Leitura sequencial (fila 1)", mbps(self.seq1)),
                kv("Leitura aleatória 4K (fila 1)", format!("{} · {:.0} IOPS · latência média {} ms", mbps(self.rnd4k), self.rnd4k.iops, num(1000.0 / self.rnd4k.iops, 3))),
                kv(&format!("Escrita sequencial ({size})"), mbps(self.write)),
            ],
        }
    }
}

fn next_random(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// Aligned memory full of data that doesn't compress (some SSDs compress, and zeros would look faster).
struct Block {
    data: Vec<u8>,
    at: usize,
    len: usize,
}

impl Block {
    fn new(len: usize) -> Self {
        let mut x = 0x9E37_79B9_7F4A_7C15;
        let data: Vec<u8> = (0..(len + PAGE) / 8).flat_map(|_| next_random(&mut x).to_le_bytes()).collect();
        let at = data.as_ptr().align_offset(PAGE);
        Block { data, at, len }
    }
    fn get(&mut self) -> &mut [u8] {
        &mut self.data[self.at..self.at + self.len]
    }
}

/// Reads and writes that skip the memory cache of Windows; the drive's own cache still counts, as in everyday use.
fn options(temporary: bool) -> OpenOptions {
    let mut o = OpenOptions::new();
    o.read(true);
    if temporary {
        o.write(true).create_new(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_NO_BUFFERING and FILE_FLAG_DELETE_ON_CLOSE: Windows erases the file even if the program dies.
        o.custom_flags(if temporary { 0x2000_0000 | 0x0400_0000 } else { 0x2000_0000 });
    }
    o
}

fn read_at(f: &File, buf: &mut [u8], pos: u64) -> io::Result<()> {
    #[cfg(windows)]
    let n = std::os::windows::fs::FileExt::seek_read(f, buf, pos)?;
    #[cfg(unix)]
    let n = std::os::unix::fs::FileExt::read_at(f, buf, pos)?;
    if n == buf.len() { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}

fn write_at(f: &File, buf: &[u8], pos: u64) -> io::Result<()> {
    #[cfg(windows)]
    let n = std::os::windows::fs::FileExt::seek_write(f, buf, pos)?;
    #[cfg(unix)]
    let n = std::os::unix::fs::FileExt::write_at(f, buf, pos)?;
    if n == buf.len() { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
}

/// The test file, erased whatever way the test ends.
struct Temp {
    path: PathBuf,
    file: File,
}

impl Temp {
    /// In the first of these folders that takes it. What an earlier test left behind goes first.
    fn create(dirs: &[PathBuf]) -> Result<Temp, End> {
        let mut error = End::Failed("Unidade não encontrada.".into());
        for dir in dirs {
            let path = dir.join(FILE);
            let _ = std::fs::remove_file(&path);
            match options(true).open(&path) {
                Ok(file) => return Ok(Temp { path, file }),
                Err(e) => error = failed("Não foi possível criar o arquivo de teste")(e),
            }
        }
        Err(error)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Writes the file; how much and how fast.
fn write(file: &File, plan: &Plan, stop: &AtomicBool, say: &dyn Fn(String)) -> Result<(u64, Rate), End> {
    let mut block = Block::new(MIB);
    let (start, mut done) = (Instant::now(), 0);
    while done < plan.size && start.elapsed() < plan.write_limit {
        if stop.load(Relaxed) {
            return Err(End::Canceled);
        }
        if done % (64 << 20) == 0 {
            say(format!("Gravando o arquivo temporário... {}%", done * 100 / plan.size));
        }
        write_at(file, block.get(), done).map_err(failed("Erro ao gravar no disco"))?;
        done += MIB as u64;
    }
    let secs = start.elapsed().as_secs_f64();
    if done < plan.min {
        return Err(End::Failed(format!("O disco não gravou nem {} MiB em {} segundos: é lento demais para este teste.", plan.min >> 20, plan.write_limit.as_secs())));
    }
    // What is still in the drive's cache would disturb the reads.
    say("Esperando o disco terminar de gravar...".into());
    file.sync_all().map_err(failed("Erro ao gravar no disco"))?;
    Ok((done, possible(rate(done / MIB as u64, MIB, secs), plan)?))
}

/// Reads blocks of the file with `queue` requests at a time; the best round. Each request has its own thread and its own
/// open file: Windows does one at a time in the same handle.
fn read(path: &Path, size: u64, block: usize, queue: usize, random: bool, plan: &Plan, stop: &AtomicBool, say: &dyn Fn(String)) -> Result<Rate, End> {
    let error = failed("Erro ao ler do disco");
    let mut workers = vec![];
    for n in 0..queue {
        workers.push((options(false).open(path).map_err(&error)?, Block::new(block), 0xD1B5_4A32_D192_ED03 + n as u64));
    }
    let blocks = size / block as u64;
    let mut rounds = vec![];
    for round in 0..=plan.rounds {
        say(format!("Lendo {} (fila {queue}), rodada {} de {}...", if random { "blocos de 4K ao acaso" } else { "em sequência" }, round + 1, plan.rounds + 1));
        let next = AtomicU64::new(0);
        let start = Instant::now();
        let ops: io::Result<u64> = std::thread::scope(|s| {
            let threads: Vec<_> = workers
                .iter_mut()
                .map(|(file, buf, seed)| {
                    let next = &next;
                    s.spawn(move || {
                        let mut ops = 0;
                        while start.elapsed() < plan.round && !stop.load(Relaxed) {
                            let n = if random { next_random(seed) } else { next.fetch_add(1, Relaxed) };
                            read_at(file, buf.get(), n % blocks * block as u64)?;
                            ops += 1;
                        }
                        Ok(ops)
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(io::ErrorKind::Other.into()))).sum()
        });
        let secs = start.elapsed().as_secs_f64();
        if stop.load(Relaxed) {
            return Err(End::Canceled);
        }
        let ops = ops.map_err(&error)?;
        if round > 0 {
            rounds.push(rate(ops, block, secs));
        }
    }
    best(rounds, plan)
}

fn measure(dirs: &[PathBuf], plan: &Plan, stop: &AtomicBool, say: &dyn Fn(String)) -> Result<Speeds, End> {
    let temp = Temp::create(dirs)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Compressed or encrypted by Windows (NTFS): the numbers would be of the processor too.
        if temp.file.metadata().map_err(failed("Erro ao criar o arquivo de teste"))?.file_attributes() & (0x800 | 0x4000) != 0 {
            return Err(End::Failed("Esta unidade grava os arquivos comprimidos ou criptografados pelo Windows, e a medida sairia errada.".into()));
        }
    }
    let (written, write) = write(&temp.file, plan, stop, say)?;
    let read = |block, queue, random| read(&temp.path, written, block, queue, random, plan, stop, say);
    Ok(Speeds { written, write, seq8: read(MIB, 8, false)?, seq1: read(MIB, 1, false)?, rnd4k: read(PAGE, 1, true)? })
}

/// Room for the file with as much to spare, and 10% of the drive: a nearly full SSD is slower, and a full one stops Windows.
fn room(free: u64, total: u64) -> Result<(), End> {
    if free >= 2 << 30 && free >= total / 10 {
        Ok(())
    } else {
        Err(End::Failed("Pouco espaço: o teste precisa de 2 GiB livres e de pelo menos 10% da unidade livre.".into()))
    }
}

/// The drives with a letter: root folder, free and total bytes.
fn units() -> Vec<(PathBuf, u64, u64)> {
    let disks = sysinfo::Disks::new_with_refreshed_list().ok();
    let mut all: Vec<_> = disks.iter().flat_map(|d| d.iter()).map(|d| (d.mount_point().to_path_buf(), d.available_space(), d.total_space())).collect();
    all.sort();
    all.dedup_by(|a, b| a.0 == b.0);
    all
}

/// "C:\" is shown as "C:".
fn name(root: &Path) -> String {
    let s = root.display().to_string();
    if s.len() > 1 { s.trim_end_matches('\\').to_string() } else { s }
}

fn run(root: &Path, stop: &AtomicBool, say: &dyn Fn(String)) -> Result<Speeds, End> {
    let (_, free, total) = units().into_iter().find(|u| u.0 == root).ok_or(End::Failed("Unidade não encontrada.".into()))?;
    room(free, total)?;
    // The root of the Windows drive may refuse files.
    let mut dirs = vec![root.to_path_buf()];
    dirs.extend(Some(std::env::temp_dir()).filter(|t| t.starts_with(root)));
    measure(&dirs, &PLAN, stop, say)
}

/// The worst verdict the analysis gave to the disks where this drive letter is.
fn verdict<'a>(report: &'a [Section], unit: &str) -> Option<&'a str> {
    let value = |s: &'a Section, k: &str| s.i.iter().find(|i| i.k == k).map(|i| i.v.as_str());
    let all: Vec<_> = report.iter().filter(|s| value(s, "Unidades").is_some_and(|v| v.split(' ').any(|u| u.eq_ignore_ascii_case(unit)))).filter_map(|s| value(s, "Situação")).collect();
    ["Ruim", "Atenção"].into_iter().find(|v| all.contains(v)).or(all.first().copied())
}

struct Job {
    unit: String,
    phase: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    rx: Receiver<Result<Speeds, End>>,
}

#[derive(Default)]
pub struct Velocidade {
    units: Option<Vec<PathBuf>>,
    loading: Option<Receiver<Vec<PathBuf>>>,
    unit: usize,
    /// The disk isn't well and the person wants the test anyway.
    agree: bool,
    job: Option<Job>,
    last: Option<(String, Result<Speeds, End>)>,
    /// Something else is using the disks or the processor. Set by `App` before each frame.
    pub(super) blocked: bool,
}

impl Velocidade {
    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Notices the end of the test, whatever tab is open.
    pub fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let end = match job.rx.try_recv() {
            Ok(end) => end,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(End::Failed("O teste parou por um erro do programa.".into())),
        };
        self.last = Some((job.unit.clone(), end));
        self.job = None;
    }

    fn can_start(&self, verdict: Option<&str>) -> bool {
        let healthy = match verdict {
            Some("Ruim") => false,
            Some("Atenção") => self.agree,
            _ => true,
        };
        healthy && !self.blocked && !self.running() && self.units.as_ref().is_some_and(|u| self.unit < u.len())
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(root) = self.units.as_ref().and_then(|u| u.get(self.unit)).cloned() else { return };
        let (tx, rx) = channel();
        let (phase, stop) = (Arc::new(Mutex::new("Preparando...".to_string())), Arc::new(AtomicBool::new(false)));
        self.job = Some(Job { unit: name(&root), phase: phase.clone(), stop: stop.clone(), rx });
        self.last = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let end = run(&root, &stop, &|text| {
                *lk(&phase) = text;
                ctx.request_repaint();
            });
            let _ = tx.send(end);
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, report: &[Section]) {
        if self.units.is_none() {
            // Away from the screen: a sleeping disk takes seconds to answer.
            let ctx = ui.ctx().clone();
            let rx = self.loading.get_or_insert_with(|| {
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    let _ = tx.send(units().into_iter().map(|u| u.0).collect());
                    ctx.request_repaint();
                });
                rx
            });
            if let Ok(units) = rx.try_recv() {
                (self.units, self.loading) = (Some(units), None);
            }
        }
        tema::card_frame().inner_margin(20).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Velocidade do disco").size(17.0).family(tema::semi()));
            ui.label(egui::RichText::new("Grava um arquivo temporário de 1 GiB, lê de volta e apaga no fim. Leva cerca de 1 minuto; feche os outros programas antes. Compare com o que o fabricante promete para o modelo.").color(tema::c().muted));
            ui.label(egui::RichText::new("“4K” são arquivos pequenos: é o que mais pesa no uso do dia a dia.").color(tema::c().muted));
            ui.add_space(10.0);
            if let Some(job) = &self.job {
                let stopping = job.stop.load(Relaxed);
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Spinner::new().color(tema::c().accent));
                    ui.label(if stopping { "Parando: aguardando o disco responder...".into() } else { format!("{} - {}", job.unit, lk(&job.phase)) });
                    if ui.add_enabled(!stopping, tema::danger("stop", "Parar")).clicked() {
                        job.stop.store(true, Relaxed);
                    }
                });
                return;
            }
            let Some(names) = self.units.as_ref().map(|u| u.iter().map(|u| name(u)).collect::<Vec<_>>()) else {
                ui.label("Procurando as unidades...");
                return;
            };
            ui.horizontal_wrapped(|ui| {
                for (n, unit) in names.iter().enumerate() {
                    if tema::choice(ui, self.unit == n, unit) {
                        (self.unit, self.agree) = (n, false);
                    }
                }
            });
            let verdict = names.get(self.unit).and_then(|unit| verdict(report, unit));
            match verdict {
                Some("Ruim") => super::notice(ui, "O disco desta unidade está “Ruim”: o teste forçaria um disco que pode parar. Faça backup agora."),
                Some("Atenção") => {
                    super::notice(ui, "O disco desta unidade está em “Atenção”. Faça backup antes: o teste força o disco.");
                    ui.checkbox(&mut self.agree, "Já tenho backup e quero testar assim mesmo");
                }
                Some(_) => {}
                None => {
                    ui.label(egui::RichText::new("A saúde desta unidade ainda não é conhecida. Faça a análise antes, se puder.").color(tema::c().muted));
                }
            }
            if self.blocked {
                super::notice(ui, "Espere o backup, a gravação do pendrive ou o teste do processador terminar.");
            }
            ui.add_space(8.0);
            if ui.add_enabled(self.can_start(verdict), tema::secondary("play", "Testar velocidade")).clicked() {
                self.start(ui.ctx());
            }
            match &self.last {
                Some((unit, Err(End::Canceled))) => drop(ui.label(format!("Teste de {unit} cancelado: não há resultado."))),
                Some((unit, Err(End::Failed(why)))) => super::notice(ui, &format!("{unit} - {why}")),
                _ => {}
            }
        });
        ui.add_space(16.0);
        if let Some((unit, Ok(speeds))) = &self.last {
            tema::section_card(ui, &speeds.section(unit), 2000);
        }
    }
}

#[cfg(test)]
fn folder(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("jl2-velocidade-{what}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
const SMALL: Plan = Plan { size: 8 << 20, min: 8 << 20, write_limit: Duration::from_secs(30), round: Duration::from_millis(20), rounds: 2, max_mbps: f64::INFINITY }; // here the memory answers

#[test]
fn speed_math() {
    // 500 blocks of 1 MiB in 2 seconds; decimal megabytes.
    let r = rate(500, MIB, 2.0);
    assert!((r.mbps - 262.144).abs() < 1e-9 && r.iops == 250.0);
    // The best round, not the mean.
    let r = best(vec![rate(100, PAGE, 1.0), rate(300, PAGE, 1.0), rate(200, PAGE, 1.0)], &PLAN).unwrap();
    assert_eq!(r.iops, 300.0);
    // Impossible numbers never become a result.
    assert!(best(vec![], &PLAN).is_err() && best(vec![rate(16_000, 1_000_000, 1.0)], &PLAN).is_err() && possible(rate(1, MIB, 0.0), &PLAN).is_err());
    let s = Speeds { written: 1 << 30, write: rate(500, 1_000_000, 1.0), seq8: rate(3512, 1_000_000, 1.0), seq1: rate(2000, 1_000_000, 1.0), rnd4k: rate(12_500, PAGE, 1.0) };
    let rows: Vec<_> = s.section("C:").i.into_iter().map(|i| (i.k, i.v)).collect();
    assert_eq!(rows[0], ("Leitura sequencial (fila 8)".into(), "3512,0 MB/s".into()));
    assert_eq!(rows[2].1, "51,2 MB/s · 12500 IOPS · latência média 0,080 ms");
    assert_eq!(rows[3].0, "Escrita sequencial (1 GiB)");
    assert_eq!(Speeds { written: 640 << 20, ..s }.section("C:").i[3].k, "Escrita sequencial (640 MiB)");
}

#[test]
fn blocks_are_aligned_and_random() {
    for len in [PAGE, MIB] {
        let mut b = Block::new(len);
        assert_eq!((b.get().as_ptr() as usize % PAGE, b.get().len()), (0, len));
        assert!(b.get().chunks(PAGE).all(|c| c.iter().collect::<std::collections::HashSet<_>>().len() > 200));
    }
    assert!(PLAN.size % MIB as u64 == 0 && MIB % PAGE == 0);
}

#[test]
fn needs_room() {
    const G: u64 = 1 << 30;
    assert!(room(2 * G, 10 * G).is_ok() && room(100 * G, 1000 * G).is_ok());
    assert!(room(2 * G - 1, 10 * G).is_err() && room(99 * G, 1000 * G).is_err() && room(0, 0).is_err());
}

/// The file goes away however the test ends, and no other file is touched.
#[test]
fn the_file_is_always_erased() {
    let dir = folder("limpeza");
    let file = dir.join(FILE);
    std::fs::write(dir.join("do-cliente.tmp"), "x").unwrap();
    let left = || std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
    let dirs = [dir.clone()];
    let go = AtomicBool::new(false);

    // Left behind by a power cut.
    std::fs::write(&file, "old").unwrap();
    let phases = Mutex::new(vec![]);
    let done = measure(&dirs, &SMALL, &go, &|t| {
        assert_eq!(std::fs::metadata(&file).unwrap().len() % MIB as u64, 0);
        phases.lock().unwrap().push(t);
    });
    let s = done.unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(s.written, SMALL.size);
    // One round to warm up and two that count, for each of the three reads.
    assert_eq!(phases.lock().unwrap().iter().filter(|p| p.contains("rodada")).count(), 9);
    assert_eq!(left(), ["do-cliente.tmp"]);

    // Canceled in each phase.
    let total = phases.lock().unwrap().len();
    for at in 0..total {
        let (stop, seen) = (AtomicBool::new(false), AtomicU64::new(0));
        let end = measure(&dirs, &SMALL, &stop, &|_| {
            if seen.fetch_add(1, Relaxed) == at as u64 {
                stop.store(true, Relaxed);
            }
        });
        assert_eq!(end.err(), Some(End::Canceled), "phase {at}");
        assert_eq!(left(), ["do-cliente.tmp"], "phase {at}");
    }

    // Too slow: what was written isn't enough to measure.
    let slow = Plan { write_limit: Duration::ZERO, ..SMALL };
    assert!(matches!(measure(&dirs, &slow, &go, &|_| {}), Err(End::Failed(why)) if why.contains("lento demais")));
    // The file shrank in the middle of the test: a read error, never a number.
    let end = measure(&dirs, &SMALL, &go, &|t| {
        if t.contains("rodada 2") {
            OpenOptions::new().write(true).open(&file).unwrap().set_len(0).unwrap();
        }
    });
    assert!(matches!(end, Err(End::Failed(why)) if why.contains("Erro ao ler")));
    assert_eq!(left(), ["do-cliente.tmp"]);

    // A folder that takes no files, then one that does; and none at all.
    assert!(Temp::create(&[dir.join("nao-existe"), dir.clone()]).is_ok());
    assert!(matches!(Temp::create(&[dir.join("nao-existe")]), Err(End::Failed(_))));
    assert_eq!(left(), ["do-cliente.tmp"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(test)]
fn disk(letters: &str, sit: &str) -> Section {
    Section { t: "Disco 1 - X".into(), i: vec![kv("Situação", sit), kv("Unidades", letters)] }
}

#[cfg(test)]
impl Velocidade {
    /// With these drives, and no search for the real ones.
    pub fn fake(units: &[&str]) -> Self {
        Velocidade { units: Some(units.iter().map(PathBuf::from).collect()), ..Default::default() }
    }
    /// A test in progress that never touches a disk; dropping the sender ends it.
    pub fn fake_job(&mut self) -> impl FnOnce() + use<> {
        let (tx, rx) = channel();
        self.job = Some(Job { unit: "C:".into(), phase: Default::default(), stop: Default::default(), rx });
        move || drop(tx.send(Err(End::Canceled)))
    }
}

/// Never on a failing disk, and on one in trouble only after a clear yes.
#[test]
fn a_sick_disk_is_not_tested() {
    let report = [disk("C: D:", "Ruim"), disk("E:", "Atenção"), disk("F:", "Boa"), disk("E:", "Boa")];
    assert_eq!(["C:", "d:", "E:", "F:", "G:"].map(|u| verdict(&report, u)), [Some("Ruim"), Some("Ruim"), Some("Atenção"), Some("Boa"), None]);
    let mut v = Velocidade::fake(&["C:\\", "E:\\", "F:\\", "G:\\"]);
    let mut allowed = |unit, agree| {
        (v.unit, v.agree) = (unit, agree);
        v.can_start(verdict(&report, &name(&v.units.as_ref().unwrap()[unit])))
    };
    assert_eq!([allowed(0, false), allowed(0, true), allowed(1, false), allowed(1, true), allowed(2, false), allowed(3, false)], [false, false, false, true, true, true]);
    v.blocked = true;
    assert!(!v.can_start(Some("Boa")));
    v.blocked = false;
    v.unit = 0;
    assert!(super::usb::screen_texts(|ui| v.ui(ui, &report)).contains("está “Ruim”"));
    v.unit = 1;
    let texts = super::usb::screen_texts(|ui| v.ui(ui, &report));
    assert!(texts.contains("Já tenho backup") && texts.contains("arquivo temporário de 1 GiB"), "{texts}");
}

/// Canceled or failed, no number stays on the screen.
#[test]
fn only_a_finished_test_shows_numbers() {
    let mut v = Velocidade::fake(&["C:\\"]);
    let one = rate(500, 1_000_000, 1.0);
    v.last = Some(("C:".into(), Ok(Speeds { written: 1 << 30, write: one, seq8: one, seq1: one, rnd4k: one })));
    assert!(super::usb::screen_texts(|ui| v.ui(ui, &[])).contains("500,0 MB/s"));
    for (end, text) in [(End::Canceled, "cancelado"), (End::Failed("Erro ao ler do disco: x".into()), "Erro ao ler do disco")] {
        v.last = Some(("C:".into(), Err(end)));
        let texts = super::usb::screen_texts(|ui| v.ui(ui, &[]));
        assert!(texts.contains(text) && !texts.contains("MB/s"), "{texts}");
    }
}
