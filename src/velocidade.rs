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
    read: fn(&File, &mut [u8], u64) -> io::Result<()>,
}

/// The ceiling is PCIe 5.0 x4, the fastest connection a drive has.
const PLAN: Plan = Plan { size: 1 << 30, min: 512 << 20, write_limit: Duration::from_secs(30), round: Duration::from_secs(5), rounds: 3, max_mbps: 15_754.0, read: read_at };

/// SATA III, more than any hard disk reaches. Not for a "SSD": the analysis calls so the USB and SAS ones too, some faster.
const HD_MBPS: f64 = 600.0;

const SUSPENDED: &str = "O computador foi suspenso durante o teste. Repita o teste.";

/// How long the disk has to give back what was asked, after "Parar". Then the test is left behind.
const STOP_LIMIT: Duration = Duration::from_secs(5);
/// The same without "Parar": the longest phase is the writing, 30 s.
const PHASE_LIMIT: Duration = Duration::from_secs(45);
/// A clock that ticks twice a second and jumps this much: the computer slept.
const SLEPT: Duration = Duration::from_secs(10);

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
        Err(End::Failed("Medição inválida: o resultado é impossível para este disco. Algum cache pode ter respondido no lugar dele.".into()))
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
                            (plan.read)(file, buf.get(), n % blocks * block as u64)?;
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

fn run(root: &Path, max_mbps: f64, stop: &AtomicBool, say: &dyn Fn(String)) -> Result<Speeds, End> {
    let (_, free, total) = units().into_iter().find(|u| u.0 == root).ok_or(End::Failed("Unidade não encontrada.".into()))?;
    room(free, total)?;
    // The root of the Windows drive may refuse files.
    let mut dirs = vec![root.to_path_buf()];
    dirs.extend(Some(std::env::temp_dir()).filter(|t| t.starts_with(root)));
    measure(&dirs, &Plan { max_mbps, ..PLAN }, stop, say)
}

/// What the analysis says, in this row, of the disks where this drive letter is.
fn rows<'a>(report: &'a [Section], unit: &str, row: &str) -> Vec<&'a str> {
    let value = |s: &'a Section, k: &str| s.i.iter().find(|i| i.k == k).map(|i| i.v.as_str());
    report.iter().filter(|s| value(s, "Unidades").is_some_and(|v| v.split(' ').any(|u| u.eq_ignore_ascii_case(unit)))).map(|s| value(s, row).unwrap_or("")).collect()
}

/// The fastest this drive can be. Several disks together may pass the limit of one.
fn ceiling(report: &[Section], unit: &str) -> f64 {
    if matches!(rows(report, unit, "Tipo")[..], ["HD"]) { HD_MBPS } else { PLAN.max_mbps }
}

/// The worst verdict the analysis gave to those disks.
fn verdict<'a>(report: &'a [Section], unit: &str) -> Option<&'a str> {
    let all = rows(report, unit, "Situação");
    ["Ruim", "Atenção"].into_iter().find(|v| all.contains(v)).or(all.first().copied())
}

/// Notices that the computer slept. In its own thread, because the screen also stops while a "Salvar como" window is open.
struct Clock {
    tick: Instant,
    slept: bool,
}

impl Clock {
    fn start() -> Arc<Mutex<Clock>> {
        let clock = Arc::new(Mutex::new(Clock { tick: Instant::now(), slept: false }));
        let weak = Arc::downgrade(&clock);
        std::thread::spawn(move || {
            while let Some(clock) = weak.upgrade() {
                lk(&clock).slept();
                drop(clock);
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        clock
    }

    fn slept(&mut self) -> bool {
        self.slept |= self.tick.elapsed() >= SLEPT;
        self.tick = Instant::now();
        self.slept
    }
}

type Run = fn(&Path, f64, &AtomicBool, &dyn Fn(String)) -> Result<Speeds, End>;

struct Job {
    unit: String,
    /// What it is doing and since when.
    phase: Arc<Mutex<(String, Instant)>>,
    stop: Arc<AtomicBool>,
    stopped: Option<Instant>,
    clock: Arc<Mutex<Clock>>,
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
    /// A test the disk never answered. Its result is thrown away, but no other starts before it ends.
    stuck: Option<Receiver<Result<Speeds, End>>>,
    last: Option<(String, Result<Speeds, End>)>,
    /// Something else is using the disks or the processor. Set by `App` before each frame.
    pub(super) blocked: bool,
}

impl Velocidade {
    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Notices the end of the test, or that the disk stopped answering, whatever tab is open.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.stuck.take_if(|rx| !matches!(rx.try_recv(), Err(TryRecvError::Empty)));
        let Some(job) = &self.job else { return };
        let slept = lk(&job.clock).slept();
        let end = match job.rx.try_recv() {
            Ok(Err(End::Canceled)) => Err(End::Canceled),
            Ok(_) if slept => Err(End::Failed(SUSPENDED.into())),
            Ok(end) => end,
            Err(TryRecvError::Empty) => {
                if !slept && job.stopped.is_none_or(|t| t.elapsed() < STOP_LIMIT) && lk(&job.phase).1.elapsed() < PHASE_LIMIT {
                    ctx.request_repaint_after(Duration::from_millis(500));
                    return;
                }
                // The other tabs, the backup above all, can't wait for a disk that may never answer.
                job.stop.store(true, Relaxed);
                let why = match job.stopped {
                    _ if slept => SUSPENDED,
                    Some(_) => "O disco ainda não respondeu ao “Parar”. As outras abas já estão liberadas.",
                    None => "O disco parou de responder durante o teste. Pode ser defeito: faça backup agora.",
                };
                self.last = Some((job.unit.clone(), Err(End::Failed(why.into()))));
                self.stuck = self.job.take().map(|job| job.rx);
                return;
            }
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
        healthy && !self.blocked && !self.running() && self.stuck.is_none() && self.units.as_ref().is_some_and(|u| self.unit < u.len())
    }

    fn start(&mut self, ctx: &egui::Context, report: &[Section], run: Run) {
        let Some(root) = self.units.as_ref().and_then(|u| u.get(self.unit)).cloned() else { return };
        let (tx, rx) = channel();
        let (phase, stop) = (Arc::new(Mutex::new(("Preparando...".to_string(), Instant::now()))), Arc::new(AtomicBool::new(false)));
        let unit = name(&root);
        let max_mbps = ceiling(report, &unit);
        self.job = Some(Job { unit, phase: phase.clone(), stop: stop.clone(), stopped: None, clock: Clock::start(), rx });
        self.last = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let end = run(&root, max_mbps, &stop, &|text| {
                *lk(&phase) = (text, Instant::now());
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
            if let Some(job) = &mut self.job {
                let stopping = job.stopped.is_some();
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Spinner::new().color(tema::c().accent));
                    ui.label(if stopping { "Parando: aguardando o disco responder...".into() } else { format!("{} - {}", job.unit, lk(&job.phase).0) });
                    if ui.add_enabled(!stopping, tema::danger("stop", "Parar")).clicked() {
                        job.stop.store(true, Relaxed);
                        job.stopped = Some(Instant::now());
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
                self.start(ui.ctx(), report, run);
            }
            if self.stuck.is_some() {
                ui.label("O teste anterior ainda espera o disco. Um novo só começa quando ele responder.");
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
const SMALL: Plan = Plan { size: 8 << 20, min: 8 << 20, write_limit: Duration::from_secs(30), round: Duration::from_millis(100), rounds: 2, max_mbps: f64::INFINITY, read: read_at }; // here the memory answers; with the computer busy, shorter rounds may end with nothing read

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
        self.job = Some(Job { unit: "C:".into(), phase: Arc::new(Mutex::new((String::new(), Instant::now()))), stop: Default::default(), stopped: None, clock: Clock::start(), rx });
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

/// The numbers are of what their labels say: 8 requests at the same time, then 1; and small blocks all over the file.
#[test]
fn reads_are_the_ones_on_the_label() {
    // For each round: what the screen said, the most requests at the same time, and where each one read.
    static ROUNDS: Mutex<Vec<(String, usize, Vec<(usize, u64)>)>> = Mutex::new(vec![]);
    static NOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn spy(f: &File, buf: &mut [u8], pos: u64) -> io::Result<()> {
        let together = NOW.fetch_add(1, Relaxed) + 1;
        std::thread::sleep(Duration::from_millis(2));
        let mut all = ROUNDS.lock().unwrap();
        let round = all.last_mut().unwrap();
        round.1 = round.1.max(together);
        round.2.push((buf.len(), pos));
        drop(all);
        NOW.fetch_sub(1, Relaxed);
        read_at(f, buf, pos)
    }
    let dir = folder("rotulos");
    let plan = Plan { round: Duration::from_millis(150), read: spy, ..SMALL };
    measure(&[dir.clone()], &plan, &AtomicBool::new(false), &|t| ROUNDS.lock().unwrap().push((t, 0, vec![]))).unwrap_or_else(|e| panic!("{e:?}"));
    std::fs::remove_dir_all(&dir).unwrap();
    let all = ROUNDS.lock().unwrap();
    let reads: Vec<_> = all.iter().filter(|r| r.0.starts_with("Lendo")).collect();
    assert_eq!(reads.len(), 9);
    for (n, (text, together, at)) in reads.into_iter().enumerate() {
        let (queue, block, order) = [(8, MIB, "em sequência"), (1, MIB, "em sequência"), (1, PAGE, "ao acaso")][n / 3];
        assert!(text.contains(order) && text.contains(&format!("(fila {queue})")), "{text}");
        assert_eq!(*together, queue, "{text}");
        assert!(at.len() > 5 && at.iter().all(|(len, pos)| *len == block && pos % block as u64 == 0), "{text}");
        let next = at.windows(2).filter(|w| w[1].1 == (w[0].1 + block as u64) % SMALL.size).count();
        match (queue, block) {
            (8, _) => {}
            (_, MIB) => assert_eq!(next, at.len() - 1, "{text}"),
            _ => assert!(next < at.len() / 4 && at.iter().any(|a| a.1 > SMALL.size / 2), "{text}: {at:?}"),
        }
    }
}

/// Without the letters of each disk nobody would know that the drive to test is on the "Ruim" one.
#[test]
fn the_analysis_tells_the_letters_of_each_disk() {
    let s = include_str!("saude.ps1");
    let disk = s.split_once("Sec ('Disco {0} - {1}' -f $i, $dd.Model) @(\n").unwrap().1.split_once("\n        )\n").unwrap().0;
    let row = disk.lines().find_map(|l| l.trim().strip_prefix("KV 'Unidades' ")).expect("no letters");
    assert_eq!(row, "(($dd | Get-CimAssociatedInstance -ResultClassName Win32_DiskPartition | Get-CimAssociatedInstance -ResultClassName Win32_LogicalDisk).DeviceID -join ' ')");
    assert!(disk.contains("KV 'Situação' $sit") && disk.contains("KV 'Tipo' $tipo"));
}

/// Nothing passes the connection of the disk.
#[test]
fn the_ceiling_depends_on_the_disk() {
    let typed = |letters: &str, tipo: &str| {
        let mut s = disk(letters, "Boa");
        s.i.push(kv("Tipo", tipo));
        s
    };
    let report = [typed("C:", "SSD NVMe"), typed("D:", "HD"), typed("E:", "SSD"), typed("F:", ""), typed("S:", "HD"), typed("S:", "HD"), disk("G:", "Boa")];
    assert_eq!(["C:", "D:", "E:", "F:", "G:", "S:", "X:"].map(|u| ceiling(&report, u)), [15_754.0, 600.0, 15_754.0, 15_754.0, 15_754.0, 15_754.0, 15_754.0]);
    let hd = Plan { max_mbps: HD_MBPS, ..PLAN };
    assert!(possible(rate(280, 1_000_000, 1.0), &hd).is_ok() && possible(rate(2000, 1_000_000, 1.0), &hd).is_err());
    // An external SSD (USB 3.2) at 1,000 MB/s was "Medição inválida".
    assert!(possible(rate(1000, 1_000_000, 1.0), &Plan { max_mbps: ceiling(&report, "E:"), ..PLAN }).is_ok());
}

/// Regression: a read that Windows never gives back held the other tabs, the backup too, until the program closed.
#[test]
fn a_disk_that_stops_answering_frees_the_program() {
    let ctx = egui::Context::default();
    let ago = |limit: Duration, more: i64| Instant::now() - Duration::from_millis((limit.as_millis() as i64 + more) as u64);
    for by_hand in [true, false] {
        let mut v = Velocidade::fake(&["C:\\"]);
        let end = v.fake_job();
        let stop = v.job.as_ref().unwrap().stop.clone();
        let since = |v: &mut Velocidade, more| {
            let job = v.job.as_mut().unwrap();
            if by_hand { job.stopped = Some(ago(STOP_LIMIT, more)) } else { lk(&job.phase).1 = ago(PHASE_LIMIT, more) }
            v.poll(&ctx);
        };
        since(&mut v, -2000);
        assert!(v.running(), "a slow disk still has time");
        since(&mut v, 0);
        assert!(!v.running() && stop.load(Relaxed) && !v.can_start(Some("Boa")));
        let texts = super::usb::screen_texts(|ui| v.ui(ui, &[]));
        // After "Parar" the disk may only be waking up: no word about a defect.
        assert_eq!((texts.contains("faça backup agora"), texts.contains("abas já estão liberadas")), (!by_hand, by_hand), "{texts}");
        assert!(texts.contains("ainda espera o disco"), "{texts}");
        // The disk answered after all: another test may start, and the old one says nothing.
        end();
        v.poll(&ctx);
        assert!(v.can_start(Some("Boa")) && matches!(&v.last, Some((_, Err(End::Failed(why)))) if why.contains("respond")));
    }
}

/// The thread died without a word: the test is over, with an error.
#[test]
fn a_dead_test_ends() {
    let mut v = Velocidade::fake(&["C:\\"]);
    drop(v.fake_job());
    v.poll(&egui::Context::default());
    assert!(!v.running() && v.can_start(None) && matches!(v.last, Some((_, Err(End::Failed(_))))));
}

/// Regression: a computer that slept in the middle of the test came back saying that the disk had stopped answering.
#[test]
fn a_computer_that_slept_says_nothing_about_the_disk() {
    let ctx = egui::Context::default();
    let speeds = || Speeds { written: 1 << 30, write: rate(1, 1, 1.0), seq8: rate(1, 1, 1.0), seq1: rate(1, 1, 1.0), rnd4k: rate(1, 1, 1.0) };
    // The test was still going, or had just ended with a number that counts the time asleep.
    for ended in [false, true] {
        for slept in [false, true] {
            let mut v = Velocidade::fake(&["C:\\"]);
            let (tx, rx) = channel();
            let _end = v.fake_job();
            let job = v.job.as_mut().unwrap();
            job.rx = rx;
            if ended {
                tx.send(Ok(speeds())).unwrap();
            }
            if slept {
                lk(&job.clock).tick = Instant::now() - SLEPT;
                lk(&job.phase).1 = Instant::now() - PHASE_LIMIT;
            }
            v.poll(&ctx);
            assert_eq!(v.running(), !ended && !slept);
            match v.last {
                None => assert!(!ended && !slept),
                Some((_, Ok(_))) => assert!(ended && !slept),
                Some((_, Err(e))) => assert!(slept && e == End::Failed(SUSPENDED.into())),
            }
        }
    }
    // The clock goes on by itself while the screen is stopped, and remembers.
    let clock = Clock::start();
    lk(&clock).tick = Instant::now() - SLEPT;
    std::thread::sleep(Duration::from_millis(1200));
    assert!(lk(&clock).slept && lk(&clock).tick.elapsed() < SLEPT);
}

/// Each new phase starts its time again (a whole test takes more than the limit of one), and the ceiling is the disk's.
#[test]
fn start_follows_the_phases_and_the_ceiling() {
    fn fake(_: &Path, max_mbps: f64, stop: &AtomicBool, say: &dyn Fn(String)) -> Result<Speeds, End> {
        while !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        say("nova fase".into());
        Err(End::Failed(max_mbps.to_string()))
    }
    let ctx = egui::Context::default();
    let mut hd = disk("C:", "Boa");
    hd.i.push(kv("Tipo", "HD"));
    let mut v = Velocidade::fake(&["C:\\"]);
    v.start(&ctx, &[hd], fake);
    let (phase, stop) = v.job.as_ref().map(|j| (j.phase.clone(), j.stop.clone())).unwrap();
    lk(&phase).1 = Instant::now() - PHASE_LIMIT;
    stop.store(true, Relaxed);
    let t0 = Instant::now();
    while lk(&phase).0 != "nova fase" {
        assert!(t0.elapsed().as_secs() < 10);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(lk(&phase).1.elapsed() < PHASE_LIMIT);
    while v.running() {
        v.poll(&ctx);
    }
    assert!(matches!(v.last, Some((_, Err(End::Failed(max)))) if max == "600"));
}

/// The button gives the order and starts counting the time to give up.
#[test]
fn stopping_counts_the_time() {
    let mut w = super::Window::new(1);
    w.app.saude.speed = Velocidade::fake(&["C:\\"]);
    let _end = w.app.saude.speed.fake_job();
    w.click("Parar");
    let job = w.app.saude.speed.job.as_ref().unwrap();
    assert!(job.stop.load(Relaxed) && job.stopped.is_some_and(|t| t.elapsed() < STOP_LIMIT));
    assert!(w.texts().contains("aguardando o disco responder"));
}
