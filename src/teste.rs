//! Performance / stress test tab: loads every core and records the temperature.
use super::{Item, Section, card, kv};
use eframe::egui;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SINGLE_SECS: u64 = 8;
const LIMIT_C: f32 = 100.0; // stop early above this
/// The reader answers every second; a slow round of the sensors may take a few more.
#[cfg(any(windows, test))]
const STALE: Duration = Duration::from_secs(10);

/// How long the test waits for the first temperature: PowerShell and the sensors take a while to open.
const OPENING: Duration = Duration::from_secs(20);

/// Seconds at rest before the test.
const REST_SECS: usize = 3;
// When the measurement isn't to be trusted. Guesses, still to be calibrated in real Windows computers.
/// Processor use at rest, in %.
const BUSY_PCT: f32 = 20.0;
/// How far from the middle a second of the 1 core test may be, and how many may go beyond that.
const UNEVEN: f64 = 0.10;
const UNEVEN_SECS: usize = 2;

#[derive(Clone, Copy)]
struct Sample {
    t: f32,
    temp: Option<f32>,
    cpu: f32,
    /// Real speed of the processor, in % of its base.
    clock: Option<f32>,
}

#[derive(Default, Clone)]
struct Shared {
    /// What the test is doing, or was doing when it was canceled.
    phase: String,
    /// When it started measuring, after the reader opened.
    begin: Option<Instant>,
    samples: Vec<Sample>,
    rates: Vec<f64>, // multi-core work units per second, one per second
    singles: Vec<f64>, // same, with one core
    single: Option<f64>,
    /// How the computer was powered, when that slows the processor down.
    power: Option<&'static str>,
    multi: Option<f64>,
    idle_temp: Option<f32>,
    finished: bool,
    /// "Parar" before the end: nothing measured so far is a result.
    canceled: bool,
    /// How many samples there were when the stress ended; 0 if it never started.
    stress_end: usize,
    note: String,
    source: String,
    /// The processor's sensors, for the card.
    rows: Vec<Track>,
    /// Why there is no temperature now; empty if there is.
    why: String,
    diagnosis: String,
    /// Model and Windows, for the diagnosis.
    computer: String,
    /// The reader was installed after this test, and it reads the processor.
    fixed: bool,
}

/// What the installation left: its answer and how the new reader is doing.
struct Checked {
    msg: String,
    /// Why it still doesn't read the processor; empty if it does.
    why: String,
    diagnosis: String,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub struct Teste {
    minutes: u64,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    started: Option<Instant>,
    running: bool,
    install_rx: Option<std::sync::mpsc::Receiver<Checked>>,
    install_msg: String,
}

impl Default for Teste {
    fn default() -> Self {
        Self { minutes: 3, stop: Default::default(), shared: Default::default(), started: None, running: false, install_rx: None, install_msg: String::new() }
    }
}

/// One work unit: integer + floating point mix the compiler can't skip.
fn work(stop: &AtomicBool, ops: &AtomicU64) {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut f = 1.5f64;
    while !stop.load(Relaxed) {
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            f = f.sqrt() * 1.5 + (x & 0xff) as f64 * 1e-6;
        }
        black_box((x, f));
        ops.fetch_add(1, Relaxed);
    }
}

/// "CPU Core #3", "P-Core #1"..., and not "CPU Core #3 Distance to TjMax".
#[cfg(any(windows, test))]
fn is_core(name: &str) -> bool {
    name == "CPU Core" || ["CPU Core #", "P-Core #", "E-Core #"].iter().any(|p| name.strip_prefix(p).is_some_and(|i| i.parse::<u16>().is_ok()))
}

/// One reading of what the card follows: (row, sensor, unit, value).
type Measure = (&'static str, String, &'static str, f32);

/// What the round says besides the temperature: hottest core, power and how far from the limit (0 is at the limit).
#[cfg(any(windows, test))]
fn measures(r: &Reader) -> Vec<Measure> {
    let top = |list: &[(String, Option<f32>)], wanted: &dyn Fn(&str) -> bool| list.iter().filter(|(n, _)| wanted(n)).filter_map(|(n, v)| Some((n.clone(), v.filter(|v| *v > 0.0 && *v < 1000.0)?))).reduce(|a, b| if b.1 > a.1 { b } else { a });
    let mut m = vec![];
    if let Some((name, t)) = top(&r.sensors, &is_core) {
        m.push(("Núcleo mais quente", name, "°C", t));
    }
    if let Some((name, w)) = top(&r.power, &|n| n == "CPU Package" || n == "Package") {
        m.push(("Potência", name, "W", w));
    }
    if let Some(d) = r.sensors.iter().filter(|(n, _)| n.ends_with(" Distance to TjMax")).filter_map(|(_, d)| d.filter(|d| *d >= 0.0)).reduce(f32::min) {
        m.push((MARGIN, String::new(), "°C", d));
    }
    m
}

const MARGIN: &str = "Margem até o limite";

/// A row of the card: now (if it still answers), minimum and maximum.
#[derive(Clone, PartialEq, Debug)]
struct Track {
    what: &'static str,
    /// The sensor that gave the maximum.
    sensor: String,
    unit: &'static str,
    now: Option<f32>,
    min: f32,
    max: f32,
}

/// Adds this second's readings to the rows.
fn track(rows: &mut Vec<Track>, measures: Vec<Measure>) {
    rows.iter_mut().for_each(|r| r.now = None);
    for (what, sensor, unit, v) in measures {
        match rows.iter_mut().find(|r| r.what == what) {
            Some(r) => {
                r.now = Some(v);
                r.min = r.min.min(v);
                if v > r.max {
                    (r.max, r.sensor) = (v, sensor);
                }
            }
            None => rows.push(Track { what, sensor, unit, now: Some(v), min: v, max: v }),
        }
    }
}

#[test]
fn card_follows_now_minimum_and_maximum() {
    let mut rows = vec![];
    let round = |rows: &mut Vec<Track>, out: &str| track(rows, measures(&reader(&format!("{out}.\r\n"))));
    round(&mut rows, "t|CPU Core #1|40.0\r\nt|CPU Core #2|38.0\r\nt|CPU Core #1 Distance to TjMax|60.0\r\nt|CPU Core #2 Distance to TjMax|62.0\r\np|CPU Package|9.6\r\np|CPU Cores|7.0\r\n");
    round(&mut rows, "t|CPU Core #1|80.0\r\nt|CPU Core #2|100.0\r\nt|CPU Core #1 Distance to TjMax|20.0\r\nt|CPU Core #2 Distance to TjMax|0.0\r\np|CPU Package|64.6\r\n");
    round(&mut rows, "t|CPU Core #1|50.0\r\nt|CPU Core #2|\r\nt|CPU Core #1 Distance to TjMax|50.0\r\nt|CPU Core #2 Distance to TjMax|\r\np|CPU Package|\r\n");
    let row = |what, sensor: &str, unit, now, min, max| Track { what, sensor: sensor.into(), unit, now, min, max };
    let intel = [row("Núcleo mais quente", "CPU Core #2", "°C", Some(50.0), 40.0, 100.0), row("Potência", "CPU Package", "W", None, 9.6, 64.6), row(MARGIN, "", "°C", Some(50.0), 0.0, 60.0)];
    assert_eq!(rows, intel);
    // AMD has no temperature for each core; "Package" is a temperature in some of them, and is not the power.
    let mut amd = vec![];
    round(&mut amd, "t|Core (Tctl/Tdie)|50.0\r\nt|Package|52.0\r\np|Package|88.0\r\np|Core #1 (SMU)|9.0\r\n");
    assert_eq!(amd, [row("Potência", "Package", "W", Some(88.0), 88.0, 88.0)]);
    // No driver: nothing to show.
    let mut none = vec![];
    round(&mut none, "t|Core (Tctl/Tdie)|0.0\r\np|Package|0.0\r\n");
    assert_eq!(none, []);

    let s = Shared { rows, ..after_stress(false) };
    let margin = results(&s).into_iter().find(|i| i.k == "Menor margem até o limite").map(|i| i.v);
    assert_eq!(margin.as_deref(), Some("0 °C (chegou ao limite do processador)"));
    let texts = screen(s);
    let after = |label: &str| texts.lines().skip_while(|l| *l != label).skip(1).take(3).collect::<Vec<_>>();
    assert_eq!(after("Núcleo mais quente (CPU Core #2)"), ["50 °C", "40 °C", "100 °C"], "{texts}");
    assert_eq!(after("Potência"), ["—", "10 W", "65 W"], "{texts}");
    assert_eq!(after(MARGIN), ["50 °C", "0 °C", "60 °C"], "{texts}");
}

/// How hot the processor is and which sensor says so, among the ones LibreHardwareMonitor lists (exact names, v0.9.6).
/// Never the biggest of them all: "CPU Core #1 Distance to TjMax" goes up when the processor cools down, and
/// "Core (Tctl)" is up to 27 °C above the real one in some Ryzens.
#[cfg(any(windows, test))]
fn cpu_temp(sensors: &[(String, Option<f32>)]) -> Option<(f32, &str)> {
    // No driver reads as 0 in a Ryzen and as nothing in an Intel. Two processors: the hottest one.
    let hottest = |wanted: &dyn Fn(&str) -> bool| {
        sensors.iter().filter(|(n, _)| wanted(n)).filter_map(|(n, t)| Some((t.filter(|t| *t > 0.0 && *t < 150.0)?, n.as_str()))).reduce(|a, b| if b.0 > a.0 { b } else { a })
    };
    let core = hottest(&is_core);
    hottest(&|n| n == "CPU Package")
        // "Core Max" keeps its last value when the cores stop answering.
        .or_else(|| core.and_then(|_| hottest(&|n| n == "Core Max")))
        .or(core)
        .or_else(|| ["Core (Tctl/Tdie)", "Core (Tdie)", "CCDs Max (Tdie)", "CCD1 (Tdie)"].iter().find_map(|w| hottest(&|n| n == *w)))
}

/// Regression: the biggest "temperature" of the processor was shown, whatever it was.
#[test]
fn cpu_temp_comes_from_the_right_sensor() {
    let pick = |list: &[(&str, f32)]| {
        let list: Vec<_> = list.iter().map(|(n, t)| (n.to_string(), (!t.is_nan()).then_some(*t))).collect();
        cpu_temp(&list).map(|(t, n)| (t, n.to_string()))
    };
    let is = |t: f32, n: &str| Some((t, n.to_string()));
    const NONE: f32 = f32::NAN;
    // Intel, limit of 100 °C: it was 65 at rest and 65 in the stress.
    let intel = |core: f32, package: f32| {
        [("Core Max", core), ("Core Average", core), ("CPU Core #1", core - 2.0), ("CPU Core #2", core), ("CPU Package", package), ("CPU Core #1 Distance to TjMax", 102.0 - core), ("CPU Core #2 Distance to TjMax", 100.0 - core)]
    };
    assert_eq!(pick(&intel(35.0, 36.0)), is(36.0, "CPU Package"));
    assert_eq!(pick(&intel(65.0, 66.0)), is(66.0, "CPU Package"));
    assert_eq!(pick(&intel(35.0, NONE)), is(35.0, "Core Max"));
    assert_eq!(pick(&[("CPU Core #1", 40.0), ("CPU Core #2", 44.0), ("CPU Core #1 Distance to TjMax", 60.0)]), is(44.0, "CPU Core #2"));
    assert_eq!(pick(&[("P-Core #1", 50.0), ("E-Core #12", 52.0), ("P-Core #1 Distance to TjMax", 55.0)]), is(52.0, "E-Core #12"));
    assert_eq!(pick(&[("CPU Core", 41.0)]), is(41.0, "CPU Core"));
    // The cores stopped answering: "Core Max" is an old value.
    assert_eq!(pick(&[("Core Max", 80.0), ("CPU Core #1", NONE), ("CPU Package", NONE)]), None);
    // AMD. The 1700X also has the fan control one, 20 °C above.
    assert_eq!(pick(&[("Core (Tctl/Tdie)", 55.5), ("CCD1 (Tdie)", 60.0), ("GFX", 70.0), ("SoC", 71.0), ("Package", 72.0)]), is(55.5, "Core (Tctl/Tdie)"));
    assert_eq!(pick(&[("Core (Tctl)", 100.0), ("Core (Tdie)", 80.0)]), is(80.0, "Core (Tdie)"));
    assert_eq!(pick(&[("Core (Tctl/Tdie)", 0.0), ("CCD1 (Tdie)", 50.0), ("CCDs Average (Tdie)", 49.0), ("CCDs Max (Tdie)", 52.0)]), is(52.0, "CCDs Max (Tdie)"));
    assert_eq!(pick(&[("CCD1 (Tdie)", 50.0)]), is(50.0, "CCD1 (Tdie)"));
    // No driver, or nothing that is the processor's temperature.
    for list in [&[][..], &[("Core (Tctl/Tdie)", 0.0)], &[("Core (Tctl)", 0.0), ("Core (Tdie)", -20.0)], &[("CPU Package", NONE), ("CPU Core #1", NONE)], &[("CPU Package", 200.0)], &[("Core (Tctl)", 60.0), ("Core Average", 50.0), ("IOD Hotspot", 55.0), ("L3 (CCD1)", 45.0)]] {
        assert_eq!(pick(list), None, "{list:?}");
    }
    // Two processors.
    assert_eq!(pick(&[("CPU Package", 50.0), ("CPU Package", 60.0)]), is(60.0, "CPU Package"));
}

/// What the reader script has said so far.
#[cfg(any(windows, test))]
#[derive(Default)]
struct Reader {
    /// The last temperature, when it came and its source.
    now: Option<(Instant, f32, String)>,
    /// Every sensor in the last round.
    sensors: Vec<(String, Option<f32>)>,
    /// Same, for the power in W.
    power: Vec<(String, Option<f32>)>,
    /// How many times it went through the sensors.
    rounds: u32,
    ended: bool,
    /// The library's version, or why it didn't open; None if it isn't installed.
    lib: Option<Result<String, String>>,
    /// Version of the installed driver; empty if there is none.
    pawnio: String,
    /// Windows' thermal zones, in °C. Never the processor's temperature.
    zones: Vec<(String, f32)>,
}

/// Why there is no temperature and what to do. `driver_error` is Windows' code when the driver doesn't open.
#[cfg(any(windows, test))]
fn why(r: &Reader, driver_error: impl FnOnce() -> Option<i32>) -> String {
    if r.ended || r.rounds == 0 {
        return "O leitor de temperatura não respondeu. Teste de novo. Se continuar, veja se o antivírus bloqueou o PowerShell.".into();
    }
    match &r.lib {
        None => return "O leitor de temperatura não está instalado. Clique em “Instalar leitor de temperatura”.".into(),
        Some(Err(e)) => return format!("O leitor de temperatura não abriu. Instale de novo. Erro: {e}"),
        // The library lists the sensors of the processors it knows, even without the driver.
        Some(Ok(_)) if r.sensors.is_empty() => return "Este processador não é lido por esta versão do leitor.".into(),
        Some(Ok(_)) => {}
    }
    match driver_error() {
        Some(_) if r.pawnio.is_empty() => "Falta o driver PawnIO. Clique em “Instalar leitor de temperatura”.".into(),
        Some(e) => format!("O driver PawnIO está instalado, mas não abriu (erro {e}). Reinicie o computador. Se continuar, veja se o antivírus ou o anti-cheat de um jogo bloqueou o driver."),
        None => "O sensor do processador não respondeu. Reinicie o computador e teste de novo.".into(),
    }
}

/// All there is to know about a missing or strange temperature, to copy or photograph. Nothing here says whose computer it is.
#[cfg(any(windows, test))]
fn diagnosis(r: &Reader, computer: &str, blind: bool, driver_error: Option<i32>) -> String {
    let lib = match &r.lib {
        None => "não instalado".into(),
        Some(Ok(v)) => format!("versão {v}"),
        Some(Err(e)) => format!("não abriu: {e}"),
    };
    let driver = match (r.pawnio.is_empty(), driver_error) {
        (true, None) => "abriu, mas não consta como instalado".into(),
        (true, Some(e)) => format!("não instalado (erro {e})"),
        (_, None) => format!("versão {}", r.pawnio),
        (_, Some(e)) => format!("versão {}, não abriu (erro {e})", r.pawnio),
    };
    let state = r.now.as_ref().filter(|_| !blind).map_or_else(|| why(r, || driver_error), |(_, t, src)| format!("{t:.1} °C, {src}"));
    let mut d = format!("{computer}\nLeitor (LibreHardwareMonitor): {lib}\nDriver PawnIO: {driver}\nTemperatura do processador: {state}\nSensores do processador na última leitura:");
    if r.sensors.is_empty() {
        d += " nenhum";
    }
    for (name, t) in &r.sensors {
        d += &format!("\n  {name}: {}", t.map_or("sem leitura".into(), |t| format!("{t:.1} °C")));
    }
    for (name, t) in &r.zones {
        d += &format!("\nZona térmica da placa (não é o processador), {name}: {t:.1} °C");
    }
    d
}

/// The driver's own door, the one the library knocks on.
#[cfg(windows)]
fn driver_error() -> Option<i32> {
    std::fs::OpenOptions::new().read(true).write(true).open(r"\\?\GLOBALROOT\Device\PawnIO").err().map(|e| e.raw_os_error().unwrap_or(-1))
}

/// What the person reads after the installer, from its answer and from what a new reader read: the message, and why there is
/// still no temperature. "Instalado" only with the processor's temperature in hand.
#[cfg(any(windows, test))]
fn installed(out: &str, read: Result<(f32, String), String>) -> (String, String) {
    let answer = out.lines().rev().find_map(|l| l.trim().split_once('|'));
    let error = match answer {
        Some(("OK", _)) => None,
        Some(("ERRO", e)) => Some(e),
        _ => Some("Não foi possível instalar o leitor (sem resposta)."),
    };
    match (error, read) {
        (None, Ok((t, src))) => (format!("Instalado. Processador agora: {t:.0} °C {}. Rode o teste novamente.", src.trim_start_matches("sensor do processador ")), String::new()),
        (Some(e), Ok((t, _))) => (format!("{e} Mesmo assim, o processador foi lido agora: {t:.0} °C."), String::new()),
        (Some(e), Err(why)) => (e.into(), why),
        (None, Err(why)) => (
            "O leitor foi baixado, mas ainda não lê o processador.".into(),
            if answer == Some(("OK", "REINICIAR")) { "Reinicie o computador para terminar de instalar o driver PawnIO e rode o teste novamente.".into() } else { why },
        ),
    }
}

#[cfg(any(windows, test))]
type Latest = Arc<Mutex<Reader>>;

/// Keeps `latest` up to date with what the reader script prints, until it ends. First "pawnio|" and, if there is a
/// library, "lib|" or "liberro|"; then the rounds. A round is a "t|name|°C" line for each
/// sensor of the processor (no number: no reading), "p|name|W" for the power, and a "." at the end.
#[cfg(any(windows, test))]
fn follow_readings(out: impl std::io::Read, latest: &Latest) {
    use std::io::BufRead;
    let (mut round, mut power) = (vec![], vec![]);
    for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
        let line = line.trim();
        if line == "." {
            let mut l = latest.lock().unwrap();
            l.now = cpu_temp(&round).map(|(t, name)| (Instant::now(), t, format!("sensor do processador ({name})")));
            l.rounds += 1;
            l.sensors = std::mem::take(&mut round);
            l.power = std::mem::take(&mut power);
        } else if let Some(v) = line.strip_prefix("lib|") {
            latest.lock().unwrap().lib = Some(Ok(v.into()));
        } else if let Some(e) = line.strip_prefix("liberro|") {
            latest.lock().unwrap().lib = Some(Err(e.into()));
        } else if let Some(v) = line.strip_prefix("pawnio|") {
            latest.lock().unwrap().pawnio = v.into();
        } else if let Some((name, t)) = line.strip_prefix("z|").and_then(|l| l.rsplit_once('|')) {
            latest.lock().unwrap().zones.extend(t.parse().ok().map(|t: f32| (name.to_string(), t / 10.0 - 273.15)));
        } else if let Some((name, t)) = line.strip_prefix("t|").and_then(|l| l.rsplit_once('|')) {
            round.push((name.to_string(), t.parse().ok()));
        } else if let Some((name, w)) = line.strip_prefix("p|").and_then(|l| l.rsplit_once('|')) {
            power.push((name.to_string(), w.parse().ok()));
        }
    }
    let mut l = latest.lock().unwrap();
    l.now = None;
    l.ended = true;
}

/// The reading, while it still says how hot the processor is now.
#[cfg(any(windows, test))]
fn current(latest: &Latest, now: Instant) -> Option<(f32, String)> {
    latest.lock().unwrap().now.clone().filter(|(at, ..)| now.saturating_duration_since(*at) <= STALE).map(|(_, t, src)| (t, src))
}

/// `temperatura.ps1` with its parameter.
#[cfg(any(windows, test))]
fn reader_script() -> String {
    format!("$DonoId = {}\n{}", std::process::id(), include_str!("temperatura.ps1"))
}

/// Regression: with the reader dead or stuck, the last temperature stayed on the chart and hid the 100 °C limit.
#[test]
fn an_old_reading_is_not_the_current_temperature() {
    let latest = Latest::default();
    let t0 = Instant::now();
    let after = |secs| current(&latest, t0 + Duration::from_secs(secs));
    assert_eq!(after(0), None);
    latest.lock().unwrap().now = Some((t0, 80.0, "sensor".into()));
    assert_eq!(after(0), Some((80.0, "sensor".into())));
    // A slow round of the sensors is normal.
    assert_eq!(after(9), Some((80.0, "sensor".into())));
    assert_eq!(after(11), None);
    // The script answered, then died.
    follow_readings(&b"t|CPU Package|98.0\r\n.\r\n"[..], &latest);
    assert_eq!(current(&latest, Instant::now()), None);
    assert!(latest.lock().unwrap().ended);
}

/// The reader after saying this, still open.
#[cfg(test)]
fn reader(out: &str) -> Reader {
    let latest = Latest::default();
    follow_readings(out.as_bytes(), &latest);
    let mut l = latest.lock().unwrap();
    l.ended = false;
    l.now = cpu_temp(&l.sensors).map(|(t, name)| (Instant::now(), t, format!("sensor do processador ({name})")));
    std::mem::take(&mut *l)
}

/// One picture of it is enough to know the cause.
#[test]
fn diagnosis_tells_the_whole_story() {
    let pc = "Processador: Intel(R) Core(TM) i5-8250U\nWindows: build 19045";
    let ok = reader("lib|0.9.6.0\r\npawnio|2.2.0\r\nt|CPU Package|47.0\r\nt|CPU Core #1 Distance to TjMax|53.0\r\n.\r\nz|ACPI\\ThermalZone\\TZ00_0|3010\r\n");
    let zone = "Zona térmica da placa (não é o processador), ACPI\\ThermalZone\\TZ00_0: 27.9 °C";
    assert_eq!(
        diagnosis(&ok, pc, false, None),
        format!("{pc}\nLeitor (LibreHardwareMonitor): versão 0.9.6.0\nDriver PawnIO: versão 2.2.0\nTemperatura do processador: 47.0 °C, sensor do processador (CPU Package)\nSensores do processador na última leitura:\n  CPU Package: 47.0 °C\n  CPU Core #1 Distance to TjMax: 53.0 °C\n{zone}")
    );
    // The board's zone alone is not a temperature.
    let zone_only = reader(".\r\nz|ACPI\\ThermalZone\\TZ00_0|3010\r\n");
    assert!(zone_only.now.is_none());
    let d = diagnosis(&zone_only, pc, true, Some(2));
    assert!(d.contains("LibreHardwareMonitor): não instalado\nDriver PawnIO: não instalado (erro 2)\nTemperatura do processador: O leitor de temperatura não está instalado.") && d.contains("última leitura: nenhum") && d.ends_with(zone), "{d}");
    let blocked = diagnosis(&reader("lib|0.9.6.0\r\npawnio|2.2.0\r\nt|CPU Package|\r\n.\r\n"), pc, true, Some(5));
    assert!(blocked.contains("Driver PawnIO: versão 2.2.0, não abriu (erro 5)") && blocked.contains("  CPU Package: sem leitura"), "{blocked}");

    // On the screen: the reason at once, the diagnosis when asked for.
    let mut w = super::Window::new(2);
    let shared = Shared { samples: vec![Sample { t: 1.0, temp: None, cpu: 0.0, clock: None }], why: "Falta o driver PawnIO.".into(), diagnosis: blocked.clone(), ..Default::default() };
    w.app.teste = Teste { shared: Arc::new(Mutex::new(shared)), started: Some(Instant::now()), running: true, ..Default::default() };
    let closed = w.texts();
    assert!(closed.contains("Falta o driver PawnIO.") && !closed.contains(&blocked), "{closed}");
    w.click("Diagnóstico da temperatura");
    std::thread::sleep(Duration::from_millis(300)); // opens little by little
    let open = w.texts();
    assert!(open.contains(&blocked) && open.contains("Copiar diagnóstico"), "{open}");
}

/// Regression: every failure was silent, and the installer said "instalado" with nothing reading the processor.
#[test]
fn installed_means_the_processor_was_read() {
    let said = |out: &str, driver: Option<i32>| why(&reader(out), || driver);
    let lib = "lib|0.9.6.0\r\npawnio|2.2.0\r\n";
    assert!(said(".\r\n", None).starts_with("O leitor de temperatura não está instalado. Clique em"));
    assert_eq!(said("liberro|Não foi possível carregar 'HidSharp.dll'\r\n.\r\n", None), "O leitor de temperatura não abriu. Instale de novo. Erro: Não foi possível carregar 'HidSharp.dll'");
    assert_eq!(said("lib|0.9.6.0\r\npawnio|\r\nt|Core (Tctl/Tdie)|0.0\r\n.\r\n", Some(2)), "Falta o driver PawnIO. Clique em “Instalar leitor de temperatura”.");
    assert!(said(&format!("{lib}t|CPU Package|\r\n.\r\n"), Some(5)).contains("não abriu (erro 5). Reinicie"));
    assert_eq!(said(&format!("{lib}t|CPU Package|\r\n.\r\n"), None), "O sensor do processador não respondeu. Reinicie o computador e teste de novo.");
    // No driver helps a processor the library doesn't know.
    assert_eq!(said("lib|0.9.6.0\r\npawnio|\r\n.\r\n", Some(2)), "Este processador não é lido por esta versão do leitor.");
    assert!(said(lib, None).starts_with("O leitor de temperatura não respondeu."));
    assert!(why(&Reader { ended: true, ..reader(&format!("{lib}t|CPU Package|50.0\r\n.\r\n")) }, || None).starts_with("O leitor de temperatura não respondeu."));

    let ok = |out: &str| installed(out, Ok((47.4, "sensor do processador (CPU Package)".into())));
    let no = |out: &str| installed(out, Err("Falta o driver PawnIO.".into()));
    for out in ["OK|\r\n", "OK|REINICIAR\r\n"] {
        assert_eq!(ok(out), ("Instalado. Processador agora: 47 °C (CPU Package). Rode o teste novamente.".into(), String::new()));
        assert!(!no(out).0.contains("Instalado"));
    }
    assert_eq!(no("OK|\r\n").1, "Falta o driver PawnIO.");
    assert!(no("OK|REINICIAR\r\n").1.starts_with("Reinicie o computador"));
    assert_eq!(no("ERRO|Não foi possível instalar o leitor: sem rede\r\n"), ("Não foi possível instalar o leitor: sem rede".into(), "Falta o driver PawnIO.".into()));
    assert_eq!(ok("ERRO|Sem rede.\r\n"), ("Sem rede. Mesmo assim, o processador foi lido agora: 47 °C.".into(), String::new()));
    assert!(no("").0.contains("sem resposta"));
}

/// Each round stands alone, and only counts when it is whole.
#[test]
fn readings_come_in_rounds() {
    /// Shows what was known before each piece of the output.
    struct Script<'a>(std::vec::IntoIter<&'a str>, &'a Latest, Vec<(u32, Option<(f32, String)>)>);
    impl std::io::Read for &mut Script<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let rounds = self.1.lock().unwrap().rounds;
            self.2.push((rounds, current(self.1, Instant::now())));
            let piece = self.0.next().unwrap_or("");
            buf[..piece.len()].copy_from_slice(piece.as_bytes());
            Ok(piece.len())
        }
    }
    let latest = Latest::default();
    let mut script = Script(vec!["t|CPU Core #1|40.0\r\nt|CPU Package|", "41.5\r\n", ".\r\n", "t|CPU Package|\r\n.\r\n"].into_iter(), &latest, vec![]);
    follow_readings(&mut script, &latest);
    let read = Some((41.5, "sensor do processador (CPU Package)".to_string()));
    assert_eq!(script.2, [(0, None), (0, None), (0, None), (1, read), (2, None)]);
}

/// Regression: closing the program in the middle of the test left the reader running for ever.
#[test]
fn reader_script_ends_with_the_program() {
    let s = reader_script();
    let mut rest = s.strip_prefix(&format!("$DonoId = {}\n", std::process::id())).expect("no process id");
    // In this order: hold the program's process, read, wait on it every round, release the sensors.
    for step in ["GetProcessById($DonoId)", "if (-not $dono.Handle) { exit }", "do {", "} while (-not $dono.WaitForExit(900))", "$lhm.Close()"] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("fora do lugar: {step}")).1;
    }
    assert!(!s.contains("while ($true)"));
}

/// Reads the temperature of the processor, in °C.
struct Thermo {
    #[cfg(windows)]
    latest: Latest,
    #[cfg(windows)]
    child: Option<std::process::Child>,
    #[cfg(not(windows))]
    comps: Option<sysinfo::Components>,
}

impl Thermo {
    #[cfg(windows)]
    fn new() -> Self {
        // One long-lived PowerShell goes through the sensors every second.
        let latest = Latest::default();
        let child = super::ps_command(&reader_script()).stdout(std::process::Stdio::piped()).spawn().ok().map(|mut c| {
            let out = c.stdout.take().unwrap();
            let l = latest.clone();
            std::thread::spawn(move || follow_readings(out, &l));
            c
        });
        latest.lock().unwrap().ended = child.is_none();
        Self { latest, child }
    }
    /// It has a temperature, or it won't have one: twice around the sensors without it.
    #[cfg(windows)]
    fn ready(&self) -> bool {
        let l = self.latest.lock().unwrap();
        l.now.is_some() || l.ended || l.rounds >= 2
    }
    #[cfg(windows)]
    fn read(&mut self) -> Option<(f32, String)> {
        current(&self.latest, Instant::now())
    }
    /// Why there is no temperature (empty if there is) and the whole diagnosis.
    #[cfg(windows)]
    fn report(&self, computer: &str, blind: bool) -> (String, String) {
        let r = self.latest.lock().unwrap();
        let error = if blind { driver_error() } else { None };
        (if blind { why(&r, || error) } else { String::new() }, diagnosis(&r, computer, blind, error))
    }
    #[cfg(windows)]
    fn measures(&self) -> Vec<Measure> {
        measures(&self.latest.lock().unwrap())
    }
    /// Opens a new reader, as the next test will, and tries to read the processor.
    #[cfg(windows)]
    fn check(installer: &str, computer: &str) -> Checked {
        let mut thermo = Self::new();
        wait_reader(&AtomicBool::new(false), 2 * OPENING, || thermo.ready());
        let read = thermo.read();
        let (why, diagnosis) = thermo.report(computer, read.is_none());
        let (msg, why) = installed(installer, read.ok_or(why));
        Checked { msg, why, diagnosis }
    }

    #[cfg(not(windows))]
    fn new() -> Self {
        Self { comps: sysinfo::Components::new_with_refreshed_list().ok() }
    }
    #[cfg(not(windows))]
    fn ready(&self) -> bool {
        true
    }
    #[cfg(not(windows))]
    fn measures(&self) -> Vec<Measure> {
        vec![]
    }
    #[cfg(not(windows))]
    fn report(&self, _computer: &str, _blind: bool) -> (String, String) {
        Default::default()
    }
    #[cfg(not(windows))]
    fn read(&mut self) -> Option<(f32, String)> {
        let c = self.comps.as_mut()?;
        c.refresh(false);
        let t = c.iter().filter_map(|c| c.temperature()).filter(|t| *t > 0.0 && *t < 150.0).reduce(f32::max)?;
        Some((t, "sensores do sistema".into()))
    }
}

#[cfg(windows)]
impl Drop for Thermo {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
        }
    }
}

/// Waits until `ready`, "Parar" or the time limit.
fn wait_reader(stop: &AtomicBool, limit: Duration, ready: impl Fn() -> bool) {
    let t0 = Instant::now();
    while !ready() && !stop.load(Relaxed) && t0.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Regression: the 3 seconds at rest were over before PowerShell had opened, and there was no temperature at rest.
#[test]
fn the_rest_waits_for_the_first_reading() {
    let waited = |stop: bool, limit: u64, ready_after: u64| {
        let t0 = Instant::now();
        wait_reader(&AtomicBool::new(stop), Duration::from_millis(limit), || t0.elapsed() >= Duration::from_millis(ready_after));
        t0.elapsed().as_millis()
    };
    assert!(waited(false, 60_000, 300) >= 300);
    assert!(waited(false, 300, 60_000) < 5_000);
    assert!(waited(true, 60_000, 60_000) < 5_000);
}

/// Windows' own counter of how fast the processor really runs, in % of its base speed (more than 100 is the turbo).
/// It needs no driver. No answer at the first call, nor when anything fails.
#[cfg(windows)]
fn clock_reader() -> impl FnMut() -> Option<f32> {
    #[repr(C)]
    #[derive(Default)]
    struct Value {
        status: u32,
        double: f64,
    }
    #[link(name = "pdh")]
    unsafe extern "system" {
        fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut isize) -> u32;
        fn PdhAddEnglishCounterW(query: isize, path: *const u16, user: usize, counter: *mut isize) -> u32;
        fn PdhCollectQueryData(query: isize) -> u32;
        fn PdhGetFormattedCounterValue(counter: isize, format: u32, kind: *mut u32, value: *mut Value) -> u32;
        fn PdhCloseQuery(query: isize) -> u32;
    }
    const DOUBLE_NOCAP100: u32 = 0x200 | 0x8000; // without the second one the turbo is cut to 100
    struct Query(isize);
    impl Drop for Query {
        fn drop(&mut self) {
            // SAFETY: the query was opened and is closed only here.
            unsafe { PdhCloseQuery(self.0) };
        }
    }
    let path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Performance\0".encode_utf16().collect();
    let (mut handle, mut counter) = (0, 0);
    // SAFETY: the handles are written to variables that outlive the calls, and `path` ends in zero.
    let query = (unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut handle) } == 0).then(|| Query(handle));
    let query = query.filter(|q| unsafe { PdhAddEnglishCounterW(q.0, path.as_ptr(), 0, &mut counter) } == 0);
    move || {
        let q = query.as_ref()?;
        let mut v = Value::default();
        // SAFETY: both handles are open while `query` lives, and `Value` is PDH_FMT_COUNTERVALUE with the double of its union.
        let ok = unsafe { PdhCollectQueryData(q.0) == 0 && PdhGetFormattedCounterValue(counter, DOUBLE_NOCAP100, std::ptr::null_mut(), &mut v) == 0 };
        (ok && v.status <= 1 && v.double > 0.0 && v.double < 1000.0).then_some(v.double as f32)
    }
}

#[cfg(not(windows))]
fn clock_reader() -> impl FnMut() -> Option<f32> {
    || None
}

/// Some computers (virtualization on) answer 100 all the time: that is no measurement.
fn clock_moves(s: &Shared) -> bool {
    s.samples.iter().filter_map(|x| x.clock).any(|c| (c - 100.0).abs() > 0.5)
}

/// Speed at the start and at the end of the stress, in the same seconds as the drop in performance.
fn clock_range(s: &Shared) -> Option<(f64, f64)> {
    if !clock_moves(s) {
        return None;
    }
    let stress = &s.samples[s.stress_end.checked_sub(s.rates.len())?..s.stress_end];
    let clocks: Vec<f64> = stress.iter().map(|x| x.clock.map(f64::from)).collect::<Option<_>>()?;
    let drop = throttle_pct(&clocks)?;
    let start = pace(&clocks)?;
    Some((start, start * (1.0 - drop / 100.0)))
}

#[test]
fn clock_is_shown_only_when_measured() {
    // 3 s at rest, 8 s with one core, 30 s of stress, 5 s cooling down.
    let with = |clock: &dyn Fn(usize) -> Option<f32>| {
        let mut s = after_stress(false);
        for (i, x) in s.samples.iter_mut().enumerate() {
            x.clock = clock(i);
        }
        s
    };
    let row = |s: &Shared| results(s).into_iter().find(|i| i.k == "Velocidade do processador").map(|i| i.v);
    let turbo = |i: usize| (i > 0).then_some(match i { 0..11 => 150.0, 11..25 => 135.4, 25..41 => 112.2, _ => 60.0 });
    let s = with(&turbo);
    assert_eq!(row(&s).as_deref(), Some("início 135%, fim 112% da frequência base"));
    assert!(screen(s).lines().any(|l| l == "a 60% da frequência base"));
    // Stuck at 100, absent, or missing in part of the stress: no row, and nothing on the tile.
    for s in [with(&|_| Some(100.0)), with(&|_| None)] {
        assert_eq!(row(&s), None);
        assert!(!screen(s).contains("frequência base"));
    }
    assert_eq!(row(&with(&|i| turbo(i).filter(|_| i != 20))), None);
    // Nothing measured in the stress.
    assert_eq!(clock_range(&Shared::default()), None);
}

/// What `GetSystemPowerStatus` says that slows the processor down: 0 is on battery and 1 is on mains (255, unknown);
/// `saver` is 1 with the battery saver on.
#[cfg(any(windows, test))]
fn power_issue(ac: u8, saver: u8) -> Option<&'static str> {
    match (ac, saver) {
        (_, 1) => Some("A economia de energia do Windows estava ligada, e ela reduz a velocidade. Desligue e repita o teste."),
        (0, _) => Some("O computador estava na bateria, o que pode reduzir a velocidade. Ligue na tomada e repita o teste."),
        _ => None,
    }
}

#[cfg(windows)]
fn power() -> Option<&'static str> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut [u32; 3]) -> i32;
    }
    // SYSTEM_POWER_STATUS: four bytes (mains, battery, charge, saver) and two u32.
    let mut status = [0u32; 3];
    // SAFETY: the function fills the 12 bytes of the struct, which has the size and alignment of the array.
    let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    let [ac, _, _, saver] = status[0].to_le_bytes();
    if ok { power_issue(ac, saver) } else { None }
}

#[cfg(not(windows))]
fn power() -> Option<&'static str> {
    None
}

/// Why the score may not be the computer's.
fn doubts(s: &Shared) -> Vec<String> {
    let mut d = vec![];
    // The first sample has nothing to compare with. The quietest one: opening the reader also takes some.
    let busy = s.samples.iter().take(REST_SECS).skip(1).map(|x| x.cpu).reduce(f32::min).unwrap_or(0.0);
    if busy > BUSY_PCT {
        d.push(format!("O processador já estava em uso antes do teste ({busy:.0}%). Feche outros programas e repita."));
    }
    d.extend(s.power.map(String::from));
    if rose(s) {
        d.push("Outro programa pode ter usado o processador no começo do estresse, e a pontuação de todos os núcleos pode ter saído menor que a real. Feche outros programas e repita.".into());
    }
    if let [_, rest @ ..] = &s.singles[..] && !rest.is_empty() {
        let m = median(rest);
        if rest.iter().filter(|r| (**r - m).abs() > m * UNEVEN).count() > UNEVEN_SECS {
            d.push("A velocidade de 1 núcleo variou muito de um segundo para o outro: resultado instável. Repita o teste.".into());
        }
    }
    d
}

#[test]
fn a_doubtful_measurement_is_told() {
    let note = |s: &Shared| results(s).into_iter().find(|i| i.k == "Observação").map(|i| i.v).unwrap_or_default();
    let with = |cpu: [f32; 3], singles: &[f64], power| {
        let mut s = Shared { singles: singles.to_vec(), power, ..after_stress(false) };
        for (x, c) in s.samples.iter_mut().zip(cpu) {
            x.cpu = c;
        }
        s
    };
    let even = [20.0, 50.0, 50.0, 51.0, 49.0, 50.0, 50.0, 50.0];
    // The first use reading is worth nothing, and one bad second is normal.
    assert_eq!(note(&with([100.0, 3.0, 30.0], &even, None)), "");
    assert_eq!(note(&with([0.0, 5.0, 5.0], &[20.0, 50.0, 10.0, 50.0, 30.0, 50.0, 50.0, 50.0], None)), "");
    assert!(note(&with([0.0, 35.0, 40.0], &even, None)).contains("já estava em uso antes do teste (35%). Feche outros programas"));
    assert!(note(&with([0.0, 5.0, 5.0], &[20.0, 50.0, 30.0, 70.0, 35.0, 50.0, 65.0, 50.0], None)).contains("resultado instável"));
    let battery = with([0.0, 5.0, 5.0], &even, power_issue(0, 0));
    assert!(note(&battery).contains("na bateria"));
    // No score, nothing to doubt.
    assert!(!note(&Shared { canceled: true, ..battery }).contains("bateria"));
    assert!(power_issue(0, 1).unwrap().contains("economia de energia") && power_issue(1, 1).is_some());
    assert_eq!((power_issue(1, 0), power_issue(255, 0)), (None, None));
}

fn run(minutes: u64, stop: Arc<AtomicBool>, sh: Arc<Mutex<Shared>>, ctx: egui::Context) {
    let set = |f: &dyn Fn(&mut Shared)| {
        f(&mut sh.lock().unwrap());
        ctx.request_repaint();
    };
    let mut thermo = Thermo::new();
    set(&|s| s.phase = "Abrindo o leitor de temperatura...".into());
    wait_reader(&stop, OPENING, || thermo.ready());
    let t0 = Instant::now();
    set(&|s| s.begin = Some(t0));
    let mut sys = sysinfo::System::new().ok();
    let mut read_clock = clock_reader();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);

    // Sample once a second; returns false when the test must stop.
    let mut sample = |sh: &Arc<Mutex<Shared>>| -> Option<f32> {
        std::thread::sleep(Duration::from_secs(1));
        let reading = thermo.read();
        let temp = reading.as_ref().map(|r| r.0);
        if let Some((_, src)) = reading {
            sh.lock().unwrap().source = src;
        }
        let cpu = sys.as_mut().map(|s| {
            s.refresh_cpu_usage();
            s.global_cpu_usage()
        }).unwrap_or(0.0);
        let clock = read_clock();
        let model = sys.as_ref().and_then(|s| Some(s.cpus().first()?.brand().trim().to_string())).unwrap_or_default();
        let build = sysinfo::System::kernel_version().unwrap_or_default();
        let computer = format!("Processador: {model}\nWindows: build {build}");
        let (why, diagnosis) = thermo.report(&computer, temp.is_none());
        let mut now = vec![];
        if let Some(t) = temp {
            now.push(("Temperatura", String::new(), "°C", t));
            now.extend(thermo.measures());
        }
        let mut s = sh.lock().unwrap();
        track(&mut s.rows, now);
        s.samples.push(Sample { t: t0.elapsed().as_secs_f32(), temp, cpu, clock });
        (s.why, s.diagnosis, s.computer) = (why, diagnosis, computer);
        drop(s);
        ctx.request_repaint();
        temp
    };

    let give_up = || {
        set(&|s| {
            s.canceled = true;
            s.finished = true;
        })
    };

    set(&|s| s.phase = "Medindo a temperatura em repouso...".into());
    let mut idle = None;
    for _ in 0..REST_SECS {
        if stop.load(Relaxed) {
            return give_up();
        }
        idle = sample(&sh).or(idle);
    }
    set(&|s| s.idle_temp = idle);

    // Phase 1: one core.
    set(&|s| s.phase = "Medindo o desempenho de 1 núcleo...".into());
    let ops = Arc::new(AtomicU64::new(0));
    let phase_stop = Arc::new(AtomicBool::new(false));
    let h = {
        let (o, p) = (ops.clone(), phase_stop.clone());
        std::thread::spawn(move || work(&p, &o))
    };
    let mut speed = Speed { ops: 0, at: Instant::now() };
    let mut singles = vec![];
    for _ in 0..SINGLE_SECS {
        if stop.load(Relaxed) {
            break;
        }
        sample(&sh);
        singles.push(speed.next(ops.load(Relaxed), Instant::now()));
    }
    phase_stop.store(true, Relaxed);
    let _ = h.join();
    if stop.load(Relaxed) {
        return give_up();
    }
    set(&|s| {
        s.single = pace(&singles);
        s.singles = singles.clone();
        s.power = power();
    });

    // Phase 2: every core for the chosen time.
    let ops = Arc::new(AtomicU64::new(0));
    let phase_stop = Arc::new(AtomicBool::new(false));
    let hs: Vec<_> = (0..threads)
        .map(|_| {
            let (o, p) = (ops.clone(), phase_stop.clone());
            std::thread::spawn(move || work(&p, &o))
        })
        .collect();
    let start = Instant::now();
    let mut speed = Speed { ops: 0, at: start };
    let mut note = String::new();
    let mut canceled = false;
    while start.elapsed() < Duration::from_secs(minutes * 60) {
        if stop.load(Relaxed) {
            canceled = true;
            break;
        }
        set(&|s| s.phase = format!("Estressando todos os núcleos ({threads} threads)..."));
        let temp = sample(&sh);
        let rate = speed.next(ops.load(Relaxed), Instant::now());
        set(&|s| s.rates.push(rate));
        if temp.is_some_and(|t| t >= LIMIT_C) {
            note = format!("Teste interrompido por segurança: a temperatura passou de {LIMIT_C:.0} °C.");
            break;
        }
    }
    phase_stop.store(true, Relaxed);
    for h in hs {
        let _ = h.join();
    }
    set(&|s| {
        s.stress_end = s.samples.len();
        s.power = s.power.or_else(power); // unplugged in the middle
    });
    if canceled {
        return give_up();
    }
    // A few seconds of cool-down so the chart shows the recovery. The test is over: "Parar" only skips them.
    set(&|s| s.phase = "Resfriando...".into());
    for _ in 0..5 {
        if stop.load(Relaxed) {
            break;
        }
        sample(&sh);
    }
    set(&|s| {
        s.multi = pace(&s.rates);
        s.note = note.clone();
        s.finished = true;
        s.phase = "Concluído".into();
    });
}

fn verdict_temp(t: f32) -> &'static str {
    match t {
        t if t < 70.0 => "Boa",
        t if t < 85.0 => "Normal",
        t if t < 95.0 => "Atenção",
        _ => "Ruim",
    }
}

/// The middle value: a few seconds taken by other programs don't change it.
fn median(rates: &[f64]) -> f64 {
    let mut r = rates.to_vec();
    r.sort_by(f64::total_cmp);
    if r.len() % 2 == 1 { r[r.len() / 2] } else { (r[r.len() / 2 - 1] + r[r.len() / 2]) / 2.0 }
}

/// The score: seconds 2 to 11, before the processor gets hot. The same whatever the duration, and whether it fell later or not.
fn pace(rates: &[f64]) -> Option<f64> {
    match rates {
        [_, rest @ ..] if !rest.is_empty() => Some(median(&rest[..rest.len().min(10)])),
        _ => rates.first().copied(), // stopped by the limit in the first second
    }
}

/// Regression: the score was the average of the whole test, so 10 minutes gave less than 1.
#[test]
fn score_doesnt_depend_on_the_duration() {
    for minutes in [1, 3, 10] {
        let mut r: Vec<f64> = (0..minutes * 60).map(|i| if i < 28 { 100.0 } else { 80.0 }).collect();
        (r[0], r[5]) = (20.0, 60.0);
        assert_eq!(pace(&r), Some(100.0), "{minutes} min");
        let s = Shared { multi: pace(&r), rates: r, single: Some(12.5), ..after_stress(false) };
        let row = |k: &str| results(&s).into_iter().find(|i| i.k == k).unwrap_or_else(|| panic!("no {k}")).v;
        assert_eq!(row("Pontuação todos os núcleos"), "1000 pontos");
        assert_eq!(row("Desempenho sustentado"), "800 pontos (80% do início)");
        assert_eq!(row("Todos os núcleos juntos"), "rendem como 8,0 núcleos");
    }
    // One core: 8 seconds, without the first.
    assert_eq!(pace(&[10.0, 50.0, 50.0, 51.0, 20.0, 50.0, 49.0, 50.0]), Some(50.0));
    // Stopped early by the limit.
    assert_eq!((pace(&[70.0]), pace(&[70.0, 90.0]), pace(&[])), (Some(70.0), Some(90.0), None));
}

/// How much the speed fell, in %: seconds 2 to 11 against the last 10, whatever the duration.
/// ponytail: a turbo that lasts less than ~10 s ends inside the first window and isn't seen.
fn throttle_pct(rates: &[f64]) -> Option<f64> {
    if rates.len() < 30 {
        return None;
    }
    let (a, b) = (pace(rates)?, median(&rates[rates.len() - 10..]));
    (a > 0.0).then(|| (1.0 - b / a) * 100.0)
}

/// How much the speed may change during the stress and still be the same, in %.
const CHANGE_PCT: f64 = 10.0;

/// Nothing makes a processor faster as it heats up: something else was using it in the first seconds, where the score comes from.
fn rose(s: &Shared) -> bool {
    throttle_pct(&s.rates).is_some_and(|p| p < -CHANGE_PCT)
}

/// What a drop in speed says. Losing the turbo after some seconds is how a healthy processor works, so heat is only
/// named when the processor's own temperature supports it.
fn stability(s: &Shared) -> Option<String> {
    let p = throttle_pct(&s.rates)?;
    if rose(s) {
        return Some(format!("Atenção - resultado instável: a velocidade subiu {:.0}% durante o teste. Feche outros programas e repita.", -p));
    }
    if p <= CHANGE_PCT {
        return Some("Boa - desempenho estável".into());
    }
    // It did less work at the same speed: someone else was using the processor.
    let same_clock = clock_range(s).is_some_and(|(start, end)| end >= start * 0.95);
    let at_limit = s.rows.iter().any(|r| r.what == MARGIN && r.min < 0.5);
    Some(match max_temp(s) {
        Some(t) if at_limit || t >= 95.0 => format!("Atenção - caiu {p:.0}% durante o teste, compatível com superaquecimento (máxima de {t:.0} °C)"),
        _ if same_clock => format!("Caiu {p:.0}% durante o teste, mas a velocidade do processador se manteve. Pode ser outro programa usando o computador."),
        Some(t) if t < 85.0 && !unseen_stress(s) => format!("Caiu {p:.0}% durante o teste. Não parece calor (máxima de {t:.0} °C). Pode ser o limite de potência do processador, que é normal."),
        _ => format!("Caiu {p:.0}% durante o teste. Causa não identificada."),
    })
}

/// Regression: any drop was "provável superaquecimento", even in a cold processor or without a temperature.
#[test]
fn heat_is_only_blamed_with_proof() {
    let said = |max: Option<f32>, end: f64, unseen: bool, margin: Option<f32>| {
        let mut s = after_stress(false);
        s.rates = (0..60).map(|i| if i < 28 { 100.0 } else { end }).collect();
        s.samples.iter_mut().for_each(|x| x.temp = max);
        if unseen {
            s.samples[20..41].iter_mut().for_each(|x| x.temp = None);
        }
        s.rows = margin.map(|m| Track { what: MARGIN, sensor: String::new(), unit: "°C", now: None, min: m, max: 60.0 }).into_iter().collect();
        results(&s).into_iter().find(|i| i.k == "Estabilidade do desempenho").unwrap().v
    };
    assert_eq!(said(Some(97.0), 95.0, false, None), "Boa - desempenho estável");
    assert_eq!(said(Some(97.0), 80.0, false, None), "Atenção - caiu 20% durante o teste, compatível com superaquecimento (máxima de 97 °C)");
    // A processor with a lower limit, and it got there.
    assert!(said(Some(84.0), 80.0, false, Some(0.0)).contains("compatível com superaquecimento"));
    let cold = said(Some(70.0), 80.0, false, Some(30.0));
    assert!(cold.starts_with("Caiu 20%") && cold.contains("Não parece calor (máxima de 70 °C)"), "{cold}");
    for unknown in [said(Some(90.0), 80.0, false, None), said(None, 80.0, false, None), said(Some(70.0), 80.0, true, None)] {
        assert_eq!(unknown, "Caiu 20% durante o teste. Causa não identificada.");
    }
    // The work fell and the processor's speed didn't.
    let shared = |temp: f32, last: f32| {
        let mut s = after_stress(false);
        s.rates = (0..30).map(|i| if i < 15 { 100.0 } else { 80.0 }).collect();
        s.samples.iter_mut().enumerate().for_each(|(i, x)| (x.temp, x.clock) = (Some(temp), Some(if i < 26 { 130.0 } else { last })));
        stability(&s).unwrap()
    };
    assert!(shared(70.0, 129.0).contains("outro programa"));
    assert!(shared(70.0, 105.0).contains("Não parece calor"));
    assert!(shared(97.0, 129.0).contains("superaquecimento"));
}

/// Speed since the last call, by the time that really passed: a "second" of the test takes a little more.
struct Speed {
    ops: u64,
    at: Instant,
}

impl Speed {
    fn next(&mut self, ops: u64, now: Instant) -> f64 {
        let rate = (ops - self.ops) as f64 / (now - self.at).as_secs_f64().max(1e-3);
        *self = Speed { ops, at: now };
        rate
    }
}

#[test]
fn speed_uses_the_real_time() {
    let t0 = Instant::now();
    let mut s = Speed { ops: 0, at: t0 };
    assert_eq!(s.next(100, t0 + Duration::from_millis(1000)), 100.0);
    assert_eq!(s.next(250, t0 + Duration::from_millis(2500)), 100.0);
}

/// Regression: the same drop of 20%, 28 s into the test, was 20%, 16% or 5% depending on the chosen duration.
#[test]
fn the_drop_doesnt_depend_on_the_duration() {
    for minutes in [1, 3, 10] {
        let mut r: Vec<f64> = (0..minutes * 60).map(|i| if i < 28 { 100.0 } else { 80.0 }).collect();
        // Other programs took a few seconds, and the first one is still speeding up.
        for i in [0, 3, 4, r.len() - 2] {
            r[i] = 40.0;
        }
        assert!((throttle_pct(&r).unwrap() - 20.0).abs() < 0.01, "{minutes} min: {:?}", throttle_pct(&r));
    }
    assert_eq!(throttle_pct(&[1.0; 29]), None);
}

/// The score tile: value and detail.
fn score(s: &Shared) -> (String, &'static str) {
    let points = |p: f64| format!("{:.0}", p * 10.0);
    match (s.canceled, s.multi, s.single) {
        (true, ..) => ("—".into(), "teste cancelado"),
        (_, Some(m), _) if rose(s) => (points(m), "pontos · resultado instável"),
        (_, Some(m), _) => (points(m), "pontos · todos os núcleos"),
        (_, _, Some(s)) => (points(s), "pontos · 1 núcleo"),
        _ => ("—".into(), "medindo..."),
    }
}

/// The rows of "Resultado". A canceled test has temperatures, but no score and no verdict.
fn results(s: &Shared) -> Vec<Item> {
    let mut i = vec![];
    if let Some(s) = s.single.filter(|_| !s.canceled) {
        i.push(kv("Pontuação 1 núcleo", format!("{:.0} pontos", s * 10.0)));
    }
    if let Some(m) = s.multi.filter(|_| !s.canceled) {
        i.push(kv("Pontuação todos os núcleos", format!("{:.0} pontos", m * 10.0)));
        if let Some(p) = throttle_pct(&s.rates) {
            let kept = 100.0 - p;
            let points = format!("{:.0} pontos", m * 10.0 * kept / 100.0);
            // More than at the start is no merit: it only says the start was slow.
            i.push(kv("Desempenho sustentado", if rose(s) { "não avaliado".into() } else if kept > 100.0 { points } else { format!("{points} ({kept:.0}% do início)") }));
        }
        if let Some(one) = s.single.filter(|one| *one > 0.0) {
            i.push(kv("Todos os núcleos juntos", format!("rendem como {:.1} núcleos", m / one).replace('.', ",")));
        }
    }
    if let Some(t) = s.idle_temp {
        i.push(kv("Temperatura em repouso", format!("{t:.0} °C")));
    }
    if let Some(t) = max_temp(s) {
        i.push(kv("Temperatura máxima", format!("{t:.0} °C")));
        i.push(kv("Fonte da temperatura", &s.source));
        if let Some(m) = s.rows.iter().find(|r| r.what == MARGIN) {
            i.push(kv("Menor margem até o limite", format!("{:.0} °C{}", m.min, if m.min < 0.5 { " (chegou ao limite do processador)" } else { "" })));
        }
        if let Some(v) = verdict(s) {
            i.push(kv("Situação", v));
        }
    }
    if let Some(v) = stability(s).filter(|_| !s.canceled) {
        i.push(kv("Estabilidade do desempenho", v));
    }
    if let Some((start, end)) = clock_range(s).filter(|_| !s.canceled) {
        i.push(kv("Velocidade do processador", format!("início {start:.0}%, fim {end:.0}% da frequência base")));
    }
    let doubts = if s.canceled { vec![] } else { doubts(s) };
    let mut notes: Vec<&str> = doubts.iter().map(String::as_str).collect();
    if s.canceled {
        notes.push("Teste cancelado antes do fim, por isso não há pontuação.");
    }
    if !s.note.is_empty() {
        notes.push(&s.note);
    }
    if unseen_stress(s) {
        notes.push("O estresse terminou sem leitura da temperatura. Enquanto ela faltou, a parada automática a 100 °C ficou sem efeito, e a máxima pode ter sido maior que a mostrada.");
    }
    if !notes.is_empty() {
        i.push(kv("Observação", notes.join(" ")));
    }
    i
}

/// Whether there was a temperature at the end of these samples. Up to two late ones are normal.
fn seen(samples: &[Sample]) -> bool {
    samples.iter().rev().take(3).any(|x| x.temp.is_some())
}

/// The computer has a sensor, but the stress ended without it: how hot it got, nobody knows. A reading that only comes
/// back in the cool-down says nothing about the stress.
fn unseen_stress(s: &Shared) -> bool {
    !s.rates.is_empty() && s.stress_end > 0 && max_temp(s).is_some() && !seen(&s.samples[..s.stress_end])
}

/// What the maximum temperature says about the computer. If it may have got hotter unseen, only a bad verdict stands.
fn verdict(s: &Shared) -> Option<&'static str> {
    let v = max_temp(s).filter(|_| !s.canceled).map(verdict_temp)?;
    let unseen = unseen_stress(s) || !s.finished && !seen(&s.samples);
    (!unseen || !matches!(v, "Boa" | "Normal")).then_some(v)
}

fn max_temp(s: &Shared) -> Option<f32> {
    s.samples.iter().filter_map(|s| s.temp).reduce(f32::max)
}

impl Teste {
    /// The installation ended: what the test had said about the missing temperature is old.
    fn take_installation(&mut self) {
        use std::sync::mpsc::TryRecvError;
        match self.install_rx.as_ref().map(|rx| rx.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Err(TryRecvError::Disconnected)) => self.install_msg = "Não foi possível instalar o leitor (sem resposta).".into(),
            Some(Ok(c)) => {
                self.install_msg = c.msg;
                let mut s = self.shared.lock().unwrap();
                s.fixed = c.why.is_empty();
                (s.why, s.diagnosis) = (c.why, c.diagnosis);
            }
        }
        self.install_rx = None;
    }

    /// The processor is under load, whatever tab is open.
    pub fn running(&self) -> bool {
        self.running && !self.shared.lock().unwrap().finished
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.take_installation();
        let sh = self.shared.lock().unwrap().clone();
        if sh.finished {
            self.running = false;
        }

        use super::tema;
        let mut go = false;
        let mut halt = false;
        tema::page_header(ui, "Desempenho", "Estressa o processador, mede a pontuação e acompanha até quantos graus ele chega", |ui| {
            if self.running {
                halt = ui
                    .add(tema::danger("stop", "Parar"))
                    .clicked();
            } else {
                // A test would hold the files the installer replaces.
                go = ui.add_enabled(self.install_rx.is_none(), if self.started.is_some() { tema::primary("rotate-right", "Testar novamente") } else { tema::primary("play", "Iniciar teste") }).clicked();
            }
            ui.add_enabled_ui(!self.running, |ui| {
                for m in [10, 3, 1] {
                    if tema::choice(ui, self.minutes == m, &format!("{m} min")) {
                        self.minutes = m;
                    }
                }
                ui.label(egui::RichText::new("Duração").color(tema::c().muted));
            });
        });
        if go {
            self.stop = Default::default();
            self.shared = Default::default();
            self.install_msg.clear();
            self.started = Some(Instant::now());
            self.running = true;
            let (m, st, s, c) = (self.minutes, self.stop.clone(), self.shared.clone(), ui.ctx().clone());
            std::thread::spawn(move || run(m, st, s, c));
        }
        if halt {
            self.stop.store(true, Relaxed);
        }

        if self.started.is_none() {
            tema::card_frame().inner_margin(32).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    tema::icon(ui, "flame", tema::c().accent_text, 64.0);
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new("Teste de estresse do processador").size(20.0).family(tema::bold()));
                    ui.label(egui::RichText::new("Escolha a duração e clique em “Iniciar teste”. O computador vai ficar mais lento durante o teste.").color(tema::c().muted));
                    ui.add_space(16.0);
                    ui.horizontal_wrapped(|ui| {
                        for chip in ["Pontuação de 1 núcleo", "Pontuação de todos os núcleos", "Temperatura máxima", "Estabilidade do desempenho", "Parada automática a 100 °C"] {
                            tema::chip(ui, chip);
                        }
                    });
                });
            });
            return;
        }
        let max_temp = max_temp(&sh);
        let cur = sh.samples.last().copied();
        egui::ScrollArea::vertical().id_salt("teste").show(ui, |ui| {
            // Progress strip
            tema::card_frame().inner_margin(14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if self.running {
                        // Not a spinner: it redraws the window all the time, and that takes from what is being measured.
                        tema::inline(ui, "gauge", tema::c().accent);
                    } else if sh.canceled {
                        tema::inline(ui, "close", tema::c().muted);
                    } else {
                        tema::inline(ui, "circle-check", tema::c().success);
                    }
                    ui.label(egui::RichText::new(if sh.canceled { "Cancelado" } else { &sh.phase }).family(tema::bold()));
                    let total = REST_SECS as u64 + SINGLE_SECS + self.minutes * 60 + 5;
                    let el = if self.running {
                        sh.begin.map_or(0, |b| b.elapsed().as_secs()).min(total)
                    } else if sh.canceled {
                        cur.map_or(0, |s| s.t as u64).min(total) // where it stopped
                    } else {
                        total
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{}:{:02}", el / 60, el % 60)).color(tema::c().muted));
                        ui.add(egui::ProgressBar::new(el as f32 / total as f32).desired_width(ui.available_width().min(380.0)).fill(tema::c().accent).corner_radius(6));
                    });
                });
                ui.add_space(12.0);
                let step = ["repouso", "1 núcleo", "Estressando", "Resfriando", "Concluído"].iter().rposition(|k| sh.phase.contains(k)).unwrap_or(0);
                tema::stepper(ui, &["Repouso", "1 núcleo", "Todos os núcleos", "Resfriamento", "Concluído"], step);
            });
            ui.add_space(14.0);

            let w = (ui.available_width() - 14.0 * 3.0) / 4.0;
            let (score, score_sub) = score(&sh);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let t = |o: Option<f32>| o.map(|t| format!("{t:.0} °C")).unwrap_or("—".into());
                tema::tile(ui, "thermometer", "Temperatura agora", &t(cur.and_then(|s| s.temp)), &sh.source, w);
                tema::tile(ui, "flame", "Temperatura máxima", &t(max_temp), verdict(&sh).unwrap_or(""), w);
                tema::tile(ui, "cpu", "Uso do processador", &cur.map(|s| format!("{:.0}%", s.cpu)).unwrap_or("—".into()), &cur.and_then(|s| s.clock).filter(|_| clock_moves(&sh)).map(|c| format!("a {c:.0}% da frequência base")).unwrap_or_default(), w);
                tema::tile(ui, "trophy", "Pontuação", &score, score_sub, w);
            });
            ui.add_space(14.0);

            tema::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Temperatura e uso ao longo do teste").size(16.0).family(tema::bold()));
                });
                ui.add_space(8.0);
                chart(ui, &sh.samples);
                if !sh.samples.is_empty() && !seen(&sh.samples) {
                    ui.add_space(8.0);
                    if !sh.fixed {
                        ui.horizontal_wrapped(|ui| {
                            tema::inline(ui, "triangle-warning", tema::c().warning);
                            ui.label(
                                egui::RichText::new("Sem leitura da temperatura do processador: a parada automática a 100 °C está sem efeito. O desempenho é medido mesmo assim.")
                                    .color(tema::c().warning),
                            );
                        });
                    }
                    if !sh.why.is_empty() {
                        ui.label(&sh.why);
                    }
                    #[cfg(windows)]
                    self.installer(ui);
                }
                if !sh.diagnosis.is_empty() {
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("Diagnóstico da temperatura").show(ui, |ui| {
                        if ui.add(tema::ghost("copy", "Copiar diagnóstico")).clicked() {
                            ui.ctx().copy_text(sh.diagnosis.clone());
                        }
                        ui.label(egui::RichText::new(&sh.diagnosis).monospace());
                    });
                }
            });
            ui.add_space(14.0);
            if !sh.rows.is_empty() {
                tema::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(egui::RichText::new("Sensores do processador").size(16.0).family(tema::bold()));
                    ui.add_space(8.0);
                    egui::Grid::new("sensores").num_columns(4).spacing([32.0, 8.0]).show(ui, |ui| {
                        for head in ["", "Atual", "Mínimo", "Máximo"] {
                            ui.label(egui::RichText::new(head).color(tema::c().muted));
                        }
                        ui.end_row();
                        for r in &sh.rows {
                            ui.label(if r.unit == "°C" && !r.sensor.is_empty() { format!("{} ({})", r.what, r.sensor) } else { r.what.into() });
                            for v in [r.now, Some(r.min), Some(r.max)] {
                                ui.label(v.map_or("—".into(), |v| format!("{v:.0} {}", r.unit)));
                            }
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(14.0);
            }
            if sh.finished {
                ui.add_space(8.0);
                card(ui, &Section { t: "Resultado".into(), i: results(&sh) }, 2000);
            }
        });
    }
}

#[cfg(windows)]
impl Teste {
    /// Installs the open-source LibreHardwareMonitor library and PawnIO driver, used to read the CPU sensor, and tries them.
    fn installer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let busy = self.install_rx.is_some();
            if ui.add_enabled(!busy && !self.running, super::tema::secondary("download", "Instalar leitor de temperatura")).clicked() {
                let (tx, rx) = std::sync::mpsc::channel();
                let (ctx, computer) = (ui.ctx().clone(), self.shared.lock().unwrap().computer.clone());
                std::thread::spawn(move || {
                    let out = super::run_ps(include_str!("instalar_sensor.ps1")).unwrap_or_default();
                    let _ = tx.send(Thermo::check(&out, &computer));
                    ctx.request_repaint();
                });
                self.install_rx = Some(rx);
            }
            if busy {
                ui.spinner();
                ui.label("Baixando, instalando e testando o leitor de temperatura...");
            } else if self.install_msg.is_empty() {
                ui.label(egui::RichText::new("Baixa da internet o LibreHardwareMonitor e instala o driver PawnIO, que fica no computador. Os dois são gratuitos.").weak());
            } else {
                ui.label(&self.install_msg);
            }
        });
    }
}

/// Temperature (red, 20-110 °C) and CPU use (blue, 0-100%) over time.
fn chart(ui: &mut egui::Ui, s: &[Sample]) {
    use super::tema;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 240.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10.0, tema::c().surface2);
    let tmax = s.last().map(|x| x.t).unwrap_or(1.0).max(10.0);
    let x = |t: f32| rect.left() + 8.0 + (rect.width() - 16.0) * t / tmax;
    let y = |v: f32| rect.bottom() - 8.0 - (rect.height() - 16.0) * v.clamp(0.0, 1.0);
    for c in [40.0, 60.0, 80.0, 100.0] {
        let yy = y((c - 20.0) / 90.0);
        p.hline(rect.x_range(), yy, egui::Stroke::new(1.0, tema::c().border.gamma_multiply(0.7)));
        p.text(egui::pos2(rect.left() + 6.0, yy - 2.0), egui::Align2::LEFT_BOTTOM, format!("{c:.0} °C"), egui::FontId::proportional(11.0), tema::c().muted);
    }
    let cpu: Vec<_> = s.iter().map(|q| egui::pos2(x(q.t), y(q.cpu / 100.0))).collect();
    p.add(egui::Shape::line(cpu, egui::Stroke::new(2.0, tema::c().accent.gamma_multiply(0.8))));
    let temp: Vec<_> = s.iter().filter_map(|q| q.temp.map(|t| egui::pos2(x(q.t), y((t - 20.0) / 90.0)))).collect();
    // Soft glow under the temperature line.
    for w in temp.windows(2) {
        let (a, b) = (w[0], w[1]);
        let base = rect.bottom() - 8.0;
        p.add(egui::Shape::convex_polygon(vec![a, b, egui::pos2(b.x, base), egui::pos2(a.x, base)], tema::c().danger.gamma_multiply(0.10), egui::Stroke::NONE));
    }
    p.add(egui::Shape::line(temp, egui::Stroke::new(2.5, tema::c().danger)));
    let f = egui::FontId::proportional(12.0);
    p.text(rect.right_top() + egui::vec2(-12.0, 10.0), egui::Align2::RIGHT_TOP, "● uso do processador", f.clone(), tema::c().accent);
    p.text(rect.right_top() + egui::vec2(-170.0, 10.0), egui::Align2::RIGHT_TOP, "● temperatura", f, tema::c().danger);
}

/// The installer runs what it downloads as administrator, so it only takes the exact files we tested.
#[test]
fn installer_checks_before_it_runs() {
    let s = include_str!("instalar_sensor.ps1");
    let mut rest = s;
    // In this order: how it downloads, the right Windows, signature, old version aside, copy (or bring it back), driver, answer.
    for step in [
        "Get-FileHash -Algorithm SHA256", "throw", "Is64BitProcess", "17763", "throw", "$env:ProgramFiles", "Get-AuthenticodeSignature", "-ne 'Valid'", "throw",
        "Move-Item -Path $dest -Destination $velho", "Copy-Item ", "Move-Item -Path $velho -Destination $dest", "'-install', '-silent'", ".WaitForExit(180000)", "throw", "3010", "1072", "throw", "\"OK|", "\"ERRO|",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("fora do lugar: {step}")).1;
    }
    // Each check as it has to be: a wrong file, signature, Windows or exit code stops everything.
    for line in [
        "if ((Get-FileHash -Algorithm SHA256 -Path $file).Hash -ne $sha) { throw ",
        "if (-not [Environment]::Is64BitProcess -or $build -lt 17763) { throw ",
        "if (-not $tem -or $tem -lt [version]'2.2.0') {",
        "if (\"$sig\" -ne 'Valid') { throw ",
        "if (-not $p.WaitForExit(180000)) { throw ",
        "if ($p.ExitCode -eq 3010) { $reiniciar = 'REINICIAR' }",
        "elseif ($p.ExitCode -eq 1072) { throw ",
        "elseif ($p.ExitCode -ne 0) { throw ",
        "try { [IO.Directory]::Delete((Join-Path $env:LOCALAPPDATA 'FichaTecnica\\sensores'), $true) } catch { }",
    ] {
        assert_eq!(s.lines().filter(|l| l.trim_start().starts_with(line)).count(), 1, "{line}");
    }
    // One program runs, after its signature, and nobody kills it in the middle.
    assert_eq!(s.matches("Start-Process").count(), 1);
    assert!(s.find("-ne 'Valid') { throw").unwrap() < s.find("Start-Process").unwrap());
    assert!(!s.contains("Kill(") && !s.contains("Stop-Process"));
    // Fixed versions with their hashes (GitHub API). Nothing of "latest", winget or a folder other programs can write to.
    for (file, sha) in [
        ("https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip", "086d9f1b5a99e643edc2cfaaac16051685b551e4c5ac0b32a57c58c0e529c001"),
        ("https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe", "1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032"),
    ] {
        let line = s.lines().find(|l| l.contains(file)).expect(file);
        assert!(line.trim_start().starts_with("Download ") && line.contains(sha), "{line}");
    }
    assert_eq!(s.matches("Invoke-WebRequest").count(), 1);
    for no in ["latest", "winget", "$env:TEMP"] {
        assert!(!s.contains(no), "{no}");
    }
}

/// Regression: what the program loads as administrator was in a folder where any program of the person could write.
#[test]
fn the_library_is_where_only_administrators_write() {
    let (reader, installer) = (include_str!("temperatura.ps1"), include_str!("instalar_sensor.ps1"));
    assert!(reader.contains("$dll = Join-Path $env:ProgramFiles 'FichaTecnica\\sensores\\LibreHardwareMonitorLib.dll'"));
    assert!(installer.contains("$dest = Join-Path $env:ProgramFiles 'FichaTecnica\\sensores'"));
    for line in reader.lines().chain(installer.lines()).filter(|l| ["LOCALAPPDATA", "APPDATA", "TEMP", "TMP"].iter().any(|v| l.to_uppercase().contains(&format!("$ENV:{v}")))) {
        // Only to throw the old folder away.
        assert!(line.contains("[IO.Directory]::Delete("), "{line}");
    }
}

/// Windows doesn't start a command line with more than 32,767 characters.
#[test]
fn scripts_fit_in_the_command_line() {
    for s in [reader_script(), include_str!("instalar_sensor.ps1").to_string()] {
        assert!(s.encode_utf16().count() * 8 / 3 < 32_000, "{}", &s[..40]);
    }
}

/// What the tab shows for this test.
#[cfg(test)]
fn screen(shared: Shared) -> String {
    let mut w = super::Window::new(2);
    w.app.teste = Teste { shared: Arc::new(Mutex::new(shared)), started: Some(Instant::now()), running: true, ..Default::default() };
    w.texts()
}

/// Regression: "Parar" right at the start still ran for 8 seconds and ended in "0 pontos" and "Concluído".
#[test]
fn canceling_is_quick_and_gives_no_result() {
    let sh = Arc::new(Mutex::new(Shared::default()));
    let t0 = Instant::now();
    run(1, Arc::new(AtomicBool::new(true)), sh.clone(), egui::Context::default());
    assert!(t0.elapsed().as_secs() < 4, "{:?}", t0.elapsed());
    let texts = screen(std::mem::take(&mut *sh.lock().unwrap()));
    assert!(!texts.contains("pontos"), "{texts}");
    assert!(texts.contains("Cancelado") && texts.contains("Teste cancelado"), "{texts}");
    // Only the name of the last step.
    assert_eq!(texts.lines().filter(|l| *l == "Concluído").count(), 1, "{texts}");
    assert!(texts.contains("Testar novamente"), "{texts}");
}

/// Stressed for 30 s with 5 s of cool-down, or canceled at the end of the 30.
#[cfg(test)]
fn after_stress(canceled: bool) -> Shared {
    Shared {
        phase: if canceled { "Estressando todos os núcleos (4 threads)..." } else { "Concluído" }.into(),
        samples: (0..if canceled { 41 } else { 46 }).map(|t| Sample { t: t as f32, temp: Some(60.0), cpu: if t < 3 { 5.0 } else { 100.0 }, clock: None }).collect(),
        rates: vec![100.0; 30],
        single: Some(50.0),
        multi: (!canceled).then_some(100.0),
        idle_temp: Some(40.0),
        stress_end: 41,
        finished: true,
        canceled,
        ..Default::default()
    }
}

/// Regression: canceled in the middle, it showed a partial score, "Situação: Boa" and "desempenho estável".
#[test]
fn only_a_finished_test_has_score_and_verdict() {
    let keys = |s: &Shared| results(s).into_iter().map(|i| i.k).collect::<Vec<_>>();
    let measured = ["Pontuação 1 núcleo", "Pontuação todos os núcleos", "Desempenho sustentado", "Todos os núcleos juntos", "Temperatura em repouso", "Temperatura máxima", "Fonte da temperatura", "Situação", "Estabilidade do desempenho"];
    let done = after_stress(false);
    assert_eq!(keys(&done), measured);
    assert_eq!(score(&done), ("1000".into(), "pontos · todos os núcleos"));
    // Stopped by the 100 °C limit: what it measured counts.
    let safety = Shared { note: "Teste interrompido por segurança".into(), ..done };
    assert_eq!(keys(&safety), [&measured[..], &["Observação"]].concat());
    let canceled = after_stress(true);
    assert_eq!(keys(&canceled), ["Temperatura em repouso", "Temperatura máxima", "Fonte da temperatura", "Observação"]);
    assert_eq!(score(&canceled), ("—".into(), "teste cancelado"));
    let texts = screen(canceled);
    assert!(!texts.contains("Boa") && !texts.contains("Normal") && !texts.contains("pontos"), "{texts}");
    // Stopped at 0:40 of the 3 minutes, not at the end.
    assert!(texts.lines().any(|l| l == "0:40"), "{texts}");
}

/// Without a temperature the 100 °C limit does nothing, and the person has to know.
#[test]
fn a_stress_that_ended_unseen_is_told() {
    let row = |s: &Shared, k: &str| results(s).into_iter().find(|i| i.k == k).map(|i| i.v);
    let without = |mut s: Shared, range: std::ops::Range<usize>| {
        s.samples[range].iter_mut().for_each(|x| x.temp = None);
        s
    };
    let told = |s: &Shared| row(s, "Observação").is_some_and(|n| n.contains("a parada automática a 100 °C ficou sem efeito"));
    // Samples: 0..3 at rest, 3..11 with one core, 11..41 in the stress, 41..46 cooling down.
    for (missing, seen, what) in [
        (0..0, true, "nothing"),
        (20..35, true, "came back in the stress"),
        (39..41, true, "two late samples"),
        (39..46, true, "two late samples and the cool-down"),
        (41..46, true, "only the cool-down"),
        (38..41, false, "three samples"),
        (20..46, false, "never came back"),
        (14..41, false, "came back in the cool-down"),
        (3..41, false, "the whole stress"),
        (0..41, false, "the first one came in the cool-down"),
    ] {
        let s = without(after_stress(false), missing);
        assert_eq!((told(&s), row(&s, "Situação").as_deref()), (!seen, seen.then_some("Boa")), "missing: {what}");
    }
    // No sensor at all: the tab already says so in another place.
    let none = without(after_stress(false), 0..46);
    assert_eq!((row(&none, "Observação"), row(&none, "Situação")), (None, None));
    // Canceled in the stress, both are told; canceled before it, there was no stress to talk about.
    let canceled = without(after_stress(true), 20..41);
    assert!(told(&canceled) && row(&canceled, "Observação").unwrap().contains("Teste cancelado"));
    for stress_end in [0, 11] {
        let mut s = without(after_stress(true), 3..11);
        s.samples.truncate(11);
        s.rates.clear();
        s.stress_end = stress_end;
        assert!(!told(&s), "stress_end {stress_end}");
    }
    // Stopped by the limit: it was seen, whatever came later.
    let mut safety = Shared { note: "Teste interrompido por segurança".into(), ..without(after_stress(false), 41..46) };
    safety.samples[40].temp = Some(100.0);
    assert_eq!((told(&safety), row(&safety, "Situação").as_deref()), (false, Some("Ruim")));
    // What wasn't seen may have been hotter: the maximum can condemn, but not absolve.
    for (max, whole, lost) in [(60.0, "Boa", None), (80.0, "Normal", None), (90.0, "Atenção", Some("Atenção")), (97.0, "Ruim", Some("Ruim"))] {
        let mut s = after_stress(false);
        s.samples[15].temp = Some(max);
        assert_eq!(row(&s, "Situação").as_deref(), Some(whole));
        let s = without(s, 20..41);
        assert_eq!(row(&s, "Situação").as_deref(), lost);
        assert_eq!(tile_verdict(s), lost);
    }
    // While it runs, the tile doesn't say "Boa" with no temperature for more than two samples.
    let running = |samples: usize, stress_end: usize, missing: std::ops::Range<usize>| {
        let mut s = without(after_stress(false), missing);
        s.samples.truncate(samples);
        tile_verdict(Shared { finished: false, stress_end, ..s })
    };
    assert_eq!(running(30, 0, 28..30), Some("Boa"));
    assert_eq!(running(30, 0, 27..30), None);
    assert_eq!(running(44, 41, 41..44), None, "cooling down");
    assert_eq!(running(44, 41, 20..41), None, "back in the cool-down");
}

/// The verdict on the screen, wherever it is.
#[cfg(test)]
fn tile_verdict(s: Shared) -> Option<&'static str> {
    let texts = screen(s);
    ["Boa", "Normal", "Atenção", "Ruim"].into_iter().find(|v| texts.lines().any(|l| l == *v))
}

/// Regression: a thermal zone of the board (often a fixed number), the board's own sensors and the biggest value of
/// them all passed for the processor's temperature. The script only lists the processor's sensors.
#[test]
fn reader_only_lists_the_processors_sensors() {
    let s = include_str!("temperatura.ps1");
    for no in ["IsMotherboardEnabled", "-Maximum"] {
        assert!(!s.contains(no), "{no}");
    }
    // What `follow_readings` understands.
    assert!(s.contains("$mark = if ([string]$type -eq 'Temperature') { 't' } elseif ([string]$type -eq 'Power') { 'p' } else { return }"));
    assert!(s.contains("WriteLine(\"$mark|$name|$v\")") && s.contains("Show $s.SensorType $s.Name $s.Value") && s.contains("Show $_.SensorType $_.Name $_.Value"));
    // The zones have their own mark, for the diagnosis. They are asked for once, without a reading, and for a few seconds.
    assert!(s.contains("if (-not $read -and -not $zones) {") && s.contains("MSAcpi_ThermalZoneTemperature -OperationTimeoutSec 3 |"));
    assert!(s.lines().filter(|l| l.contains("Acpi")).all(|l| l.contains("WriteLine(\"z|")));
    // The library only loads with its dependencies found by name.
    assert!(s.find("add_AssemblyResolve(").unwrap() < s.find("::LoadFrom($dll)").unwrap());
}

/// Regression: the notice and the "Instalar leitor" button only came when not a single sample had a temperature.
#[test]
fn without_a_reading_the_tab_says_so() {
    let warned = |temps: &[Option<f32>]| {
        let texts = screen(Shared { samples: temps.iter().map(|t| Sample { t: 1.0, temp: *t, cpu: 0.0, clock: None }).collect(), ..Default::default() });
        let warned = texts.contains("Sem leitura da temperatura do processador");
        assert_eq!(warned, texts.contains("a parada automática a 100 °C está sem efeito"), "{texts}");
        warned
    };
    assert!(!warned(&[]), "the reader is still opening");
    assert!(warned(&[None]));
    assert!(warned(&[Some(50.0), None, None, None]));
    assert!(!warned(&[Some(50.0), None, None]), "up to two late ones are normal");
    assert!(!warned(&[None, Some(50.0)]));
}

/// Regression: after the installation the tab still showed, and copied, why the old test had no temperature.
#[test]
fn the_installation_replaces_the_old_reason() {
    let after = |why: &str| {
        let (tx, rx) = std::sync::mpsc::channel();
        let blind = Shared { samples: vec![Sample { t: 1.0, temp: None, cpu: 0.0, clock: None }], why: "motivo velho".into(), diagnosis: "diagnóstico velho".into(), finished: true, ..Default::default() };
        let mut w = super::Window::new(2);
        w.app.teste = Teste { shared: Arc::new(Mutex::new(blind)), started: Some(Instant::now()), install_rx: Some(rx), ..Default::default() };
        assert!(w.texts().contains("motivo velho"));
        // A test now would hold the files being replaced.
        w.click("Testar novamente");
        assert!(!w.app.teste.running);
        tx.send(Checked { msg: "resposta".into(), why: why.into(), diagnosis: "diagnóstico novo".into() }).unwrap();
        let texts = w.texts();
        assert!(w.app.teste.install_rx.is_none() && w.app.teste.install_msg == "resposta");
        assert_eq!(w.app.teste.shared.lock().unwrap().diagnosis, "diagnóstico novo");
        assert!(!texts.contains("motivo velho"), "{texts}");
        texts
    };
    assert!(!after("").contains("Sem leitura da temperatura"));
    let still = after("motivo novo");
    assert!(still.contains("Sem leitura da temperatura") && still.contains("motivo novo"), "{still}");
}

/// Regression: the spinner redrew the window without a pause, taking processor time from what was being measured.
#[test]
fn the_screen_rests_while_it_measures() {
    let mut w = super::Window::new(2);
    let shared = Shared { phase: "Medindo o desempenho de 1 núcleo...".into(), ..after_stress(false) };
    w.app.teste = Teste { shared: Arc::new(Mutex::new(Shared { finished: false, ..shared })), started: Some(Instant::now()), running: true, ..Default::default() };
    // The first frames settle the layout.
    let mut wait = Duration::ZERO;
    for _ in 0..6 {
        let mut out = w.ctx.clone().run_ui(Default::default(), |ui| w.app.teste.ui(ui));
        out.textures_delta.clear();
        wait = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    }
    assert!(wait >= Duration::from_secs(1), "{wait:?}");
}

/// Regression: with another program busy in the first seconds, a real test said "148% do início" and "Boa - desempenho estável".
#[test]
fn a_speed_that_rises_is_not_a_result() {
    let with = |end: f64| Shared { rates: (0..60).map(|i| if i < 28 { 100.0 } else { end }).collect(), ..after_stress(false) };
    let row = |s: &Shared, k: &str| results(s).into_iter().find(|i| i.k == k).map(|i| i.v).unwrap_or_default();
    let risen = with(148.0);
    let stability = row(&risen, "Estabilidade do desempenho");
    assert!(stability.starts_with("Atenção - resultado instável") && stability.contains("Feche outros programas e repita"), "{stability}");
    assert_eq!(row(&risen, "Desempenho sustentado"), "não avaliado");
    // The score was measured in those seconds.
    assert!(row(&risen, "Observação").contains("pontuação"), "{}", row(&risen, "Observação"));
    assert_eq!(score(&risen), ("1000".into(), "pontos · resultado instável"));
    // A little more is normal, but it isn't a merit.
    let little = with(104.0);
    assert_eq!((row(&little, "Desempenho sustentado").as_str(), row(&little, "Observação").as_str()), ("1040 pontos", ""));
    assert_eq!(row(&little, "Estabilidade do desempenho"), "Boa - desempenho estável");
    assert_eq!(row(&with(80.0), "Desempenho sustentado"), "800 pontos (80% do início)");
    assert_eq!(score(&with(80.0)).1, "pontos · todos os núcleos");
}
