//! Download an ISO (checked against the official SHA-256 list) and turn a USB drive into a bootable installer.
use super::tema;
use eframe::egui::{self, RichText};
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// A Linux distribution downloaded straight from its official mirror.
struct Distro {
    name: &'static str,
    desc: &'static str,
    /// Folder listing whose highest version sub-folder holds the checksums (Mint changes folder per version).
    listing: Option<&'static str>,
    sums: &'static str,
    prefix: &'static str,
    suffix: &'static str,
}

// ponytail: Ubuntu's LTS codename is fixed; bump "resolute" when the next LTS (28.04) ships.
const DISTROS: &[Distro] = &[
    Distro { name: "Ubuntu", desc: "Ubuntu Desktop LTS (64 bits)", listing: None, sums: "https://releases.ubuntu.com/resolute/SHA256SUMS", prefix: "ubuntu-", suffix: "-desktop-amd64.iso" },
    Distro { name: "Linux Mint", desc: "Linux Mint Cinnamon (64 bits)", listing: Some("https://mirrors.edge.kernel.org/linuxmint/stable/"), sums: "sha256sum.txt", prefix: "linuxmint-", suffix: "-cinnamon-64bit.iso" },
    Distro { name: "Debian", desc: "Debian netinst (64 bits, instala pela internet)", listing: None, sums: "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/SHA256SUMS", prefix: "debian-", suffix: "-amd64-netinst.iso" },
];

#[derive(PartialEq, Clone, Copy)]
enum Source {
    Windows11,
    Windows10,
    Linux(usize),
    File,
}

#[derive(Deserialize, Clone, PartialEq)]
struct Usb {
    n: u32,
    name: String,
    size: i64,
    letters: String,
    labels: String,
    /// Windows says it is a pendrive. Anything else, or no answer, is treated as an external HD/SSD.
    #[serde(default)]
    removable: bool,
}

#[derive(Default)]
struct Job {
    /// 0 baixar, 1 formatar, 2 gravar, 3 pronto.
    step: usize,
    done: u64,
    total: u64,
    log: Vec<String>,
    error: Option<String>,
    finished: bool,
    iso: Option<PathBuf>,
    /// Process id of the write script and when it started (seconds since 1970).
    script: Option<(u32, u64)>,
}

pub struct UsbTab {
    source: Source,
    iso: Option<PathBuf>,
    usbs: Option<Vec<Usb>>,
    listing: Option<Arc<Mutex<Option<Vec<Usb>>>>>,
    usb: Option<Usb>,
    show_external: bool,
    gpt: bool,
    /// Shared state, stop flag, start time, download only, and the system chosen when it started.
    job: Option<(Arc<Mutex<Job>>, Arc<AtomicBool>, Instant, bool, Source)>,
    confirm: bool,
    agree: bool,
    /// A backup is running, maybe to or from this very drive. Set by `App` before each frame.
    pub(super) backup_running: bool,
}

impl Default for UsbTab {
    fn default() -> Self {
        Self { source: Source::Windows11, iso: None, usbs: None, listing: None, usb: None, show_external: false, gpt: false, job: None, confirm: false, agree: false, backup_running: false }
    }
}

/// Locks shared state even if a worker panicked while holding it (a poisoned lock must not take the window down).
pub(super) fn lk<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1_073_741_824.0)
}

/// Picks the newest file `prefix…suffix` from a checksum list ("hash *name" or "hash  name").
fn newest(sums: &str, prefix: &str, suffix: &str) -> Option<(String, String)> {
    let key = |n: &str| n.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    sums.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (hash, name) = (it.next()?, it.next()?.trim_start_matches('*'));
            // "debian-" must be followed by the version, not "edu-"/"mac-".
            let rest = name.strip_prefix(prefix)?;
            let version = rest.strip_suffix(suffix)?;
            (version.starts_with(|c: char| c.is_ascii_digit()) && hash.len() == 64).then(|| (key(version), hash.to_lowercase(), name.to_string()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, h, n)| (h, n))
}

/// Highest version folder ("22.3/") in an Apache/nginx listing.
fn newest_folder(html: &str) -> Option<String> {
    html.split("href=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .filter(|h| h.ends_with('/') && h.trim_end_matches('/').chars().all(|c| c.is_ascii_digit() || c == '.') && h.len() > 1)
        .max_by_key(|h| h.trim_end_matches('/').split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>())
        .map(String::from)
}

#[test]
fn picks_newest_iso() {
    let sums = "aa  ubuntu-24.04.3-desktop-amd64.iso\n".replace("aa", &"a".repeat(64))
        + &format!("{}  ubuntu-24.04.10-desktop-amd64.iso\n{} *ubuntu-24.04.9-live-server-amd64.iso\n", "b".repeat(64), "c".repeat(64));
    assert_eq!(newest(&sums, "ubuntu-", "-desktop-amd64.iso").unwrap().1, "ubuntu-24.04.10-desktop-amd64.iso");
    // "amd64" must not count as part of the version.
    let point = format!("{h}  ubuntu-26.04-desktop-amd64.iso\n{h}  ubuntu-26.04.1-desktop-amd64.iso\n", h = "f".repeat(64));
    assert_eq!(newest(&point, "ubuntu-", "-desktop-amd64.iso").unwrap().1, "ubuntu-26.04.1-desktop-amd64.iso");
    let deb = format!("{} debian-edu-13.8.0-amd64-netinst.iso\n{} debian-13.8.0-amd64-netinst.iso\n", "d".repeat(64), "e".repeat(64));
    assert_eq!(newest(&deb, "debian-", "-amd64-netinst.iso").unwrap().1, "debian-13.8.0-amd64-netinst.iso");
    assert_eq!(newest_folder(r#"<a href="../">..</a><a href="21.3/">x</a><a href="22.3/">y</a><a href="22/">z</a>"#).as_deref(), Some("22.3/"));
}

pub(super) fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    use std::time::Duration;
    ureq::Agent::config_builder()
        // OS roots, like the browser: with the built-in list Windows rejects chains that end in a root missing from it.
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .timeout_resolve(Some(Duration::from_secs(20)))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .max_redirects(10)
        .user_agent("FichaTecnicaJL2/1.0")
        .build()
        .new_agent()
}

#[test]
fn agent_trusts_the_system_roots() {
    let a = agent();
    let tls = a.config().tls_config();
    assert!(matches!(tls.root_certs(), ureq::tls::RootCerts::PlatformVerifier));
    assert!(!tls.disable_verification());
}

pub(super) fn get_text(a: &ureq::Agent, url: &str) -> Result<String, String> {
    a.get(url).call().and_then(|mut r| r.body_mut().read_to_string()).map_err(|e| format!("Não foi possível acessar {url}: {e}"))
}

pub(super) fn sha256_hex(h: sha2::Sha256) -> String {
    use sha2::Digest;
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn downloads_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or(".".into());
    let d = PathBuf::from(home).join("Downloads");
    if d.is_dir() { d } else { std::env::temp_dir() }
}

/// Downloads the newest ISO of `d` into Downloads, verifying its SHA-256. Reuses a finished earlier download.
fn download(d: &Distro, job: &Arc<Mutex<Job>>, stop: &AtomicBool, ctx: &egui::Context) -> Result<PathBuf, String> {
    use sha2::Digest;
    let say = |s: String| lk(job).log.push(s);
    let a = agent();
    say(format!("Procurando a versão mais recente do {}...", d.name));
    let sums_url = match d.listing {
        Some(list) => format!("{list}{}{}", newest_folder(&get_text(&a, list)?).ok_or("Lista de versões vazia")?, d.sums),
        None => d.sums.to_string(),
    };
    let (hash, name) = newest(&get_text(&a, &sums_url)?, d.prefix, d.suffix).ok_or("A lista oficial não tem a imagem esperada")?;
    let url = format!("{}{}", &sums_url[..sums_url.rfind('/').unwrap() + 1], name);
    let path = downloads_dir().join(&name);

    // ureq follows redirects and turns 4xx/5xx into errors; also refuse an HTML page served instead of the ISO.
    let mut resp = a.get(&url).call().map_err(|e| format!("Falha ao iniciar o download de {url}: {e}"))?;
    let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let total = resp.body().content_length().unwrap_or(0);
    if ctype.starts_with("text/") || (total > 0 && total < 50 << 20) {
        return Err(format!("O servidor não entregou a imagem (resposta {ctype}, {}). Tente mais tarde.", gb(total)));
    }
    if path.metadata().is_ok_and(|m| m.len() == total && total > 0) {
        say(format!("{name} já está em Downloads; conferindo o arquivo..."));
        let mut h = sha2::Sha256::new();
        let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut buf = vec![0; 4 << 20];
        let mut n_done = 0u64;
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 || stop.load(Relaxed) {
                break;
            }
            h.update(&buf[..n]);
            n_done += n as u64;
            let mut j = lk(job);
            (j.done, j.total) = (n_done, total);
        }
        if !stop.load(Relaxed) && sha256_hex(h) == hash {
            say("Arquivo conferido (SHA-256 confere com o oficial).".into());
            return Ok(path);
        }
    }
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    if let Some(free) = free_space(dir) {
        if total > 0 && free < total + (512 << 20) {
            return Err(format!("Espaço insuficiente em {}: a imagem tem {} e há {} livres.", dir.display(), gb(total), gb(free)));
        }
    }
    say(format!("Baixando {name} ({}) para {}...", gb(total), dir.display()));
    let tmp = partial_path(&path);
    // Deletes the half-written file on every early return (error, cancel or panic).
    let mut partial = Partial(Some(tmp.clone()));
    // Streams 1 MiB at a time straight to disk: memory use stays flat whatever the ISO size.
    let mut out = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(&tmp).map_err(|e| format!("Não foi possível criar o arquivo em Downloads: {e}"))?);
    let mut body = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0; 1 << 20];
    let mut got = 0u64;
    loop {
        if stop.load(Relaxed) {
            return Err("Download cancelado.".into());
        }
        let n = body.read(&mut buf).map_err(|e| format!("A conexão caiu durante o download: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| format!("Erro ao gravar em Downloads (disco cheio?): {e}"))?;
        h.update(&buf[..n]);
        got += n as u64;
        {
            let mut j = lk(job);
            (j.done, j.total) = (got, total);
        }
        ctx.request_repaint();
    }
    out.flush().map_err(|e| format!("Erro ao gravar em Downloads (disco cheio?): {e}"))?;
    drop(out);
    if total > 0 && got != total {
        return Err(format!("O download terminou incompleto ({} de {}). Tente de novo.", gb(got), gb(total)));
    }
    if sha256_hex(h) != hash {
        return Err("O arquivo baixado está corrompido (SHA-256 não confere). Tente de novo.".into());
    }
    {
        // Under the lock Cancel uses: a canceled download can't replace the ISO that the next job is already using.
        let _j = lk(job);
        if stop.load(Relaxed) {
            return Err("Download cancelado.".into());
        }
        let _ = std::fs::remove_file(&path);
        std::fs::rename(&tmp, &path).map_err(|e| format!("Não foi possível finalizar o arquivo: {e}"))?;
        partial.0 = None;
    }
    say(format!("Download concluído e conferido: {}", path.display()));
    Ok(path)
}

/// Temporary name of a download, never the same twice: a canceled one may still be holding its file.
/// The count restarts with the program, so what a crash left behind is overwritten instead of piling up.
fn partial_path(iso: &std::path::Path) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    iso.with_extension(format!("iso.{}.parcial", N.fetch_add(1, Relaxed)))
}

/// Removes a temporary download unless it was kept (`.0 = None`).
struct Partial(Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// `canonicalize` on Windows answers `\\?\C:\x`, which never matches a mount point like `C:\`.
fn strip_verbatim(p: &str) -> String {
    match p.strip_prefix(r"\\?\") {
        Some(r) if r.starts_with(r"UNC\") => format!(r"\\{}", &r[4..]),
        Some(r) if r.as_bytes().get(1) == Some(&b':') => r.into(),
        _ => p.into(),
    }
}

/// Free bytes on the disk holding `dir` (the mount point that is the longest prefix of it).
pub(super) fn free_space(dir: &std::path::Path) -> Option<u64> {
    let dir = PathBuf::from(strip_verbatim(&dir.canonicalize().ok()?.to_string_lossy()));
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    disks.iter().filter(|d| dir.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len()).map(|d| d.available_space())
}

/// Checks done before anything is erased: permission, the ISO is there and fits on the drive.
fn precheck_write(iso: &std::path::Path, usb: &Usb) -> Result<(), String> {
    if !super::is_admin() {
        return Err("É preciso abrir o programa como administrador para gravar o pendrive.".into());
    }
    let size = std::fs::metadata(iso).map_err(|e| format!("Não foi possível abrir a ISO {}: {e}", iso.display()))?.len();
    if size < 1 << 20 {
        return Err("O arquivo ISO escolhido está vazio ou incompleto.".into());
    }
    if size > usb.size as u64 {
        return Err(format!("A imagem ({}) é maior que o pendrive ({}).", gb(size), gb(usb.size as u64)));
    }
    // Windows 7 can't open ISOs, so only images that boot when copied byte by byte (Linux) can be written.
    if super::is_win7() && looks_like_windows_iso(iso) {
        return Err("No Windows 7 só dá para gravar ISOs do Linux. Para um pendrive de instalação do Windows, use um PC com Windows 10 ou 11.".into());
    }
    Ok(())
}

/// Windows install media name their image install.wim / install.esd near the start of the disc.
fn looks_like_windows_iso(iso: &std::path::Path) -> bool {
    let Ok(f) = std::fs::File::open(iso) else { return false };
    let mut head = Vec::new();
    let _ = f.take(64 << 20).read_to_end(&mut head);
    head.make_ascii_lowercase();
    head.windows(11).any(|w| w == b"install.wim" || w == b"install.esd")
}

#[test]
fn spots_windows_iso() {
    let p = std::env::temp_dir().join(format!("jl2-iso-{}.iso", std::process::id()));
    std::fs::write(&p, [vec![0u8; 40000], b"SOURCES/INSTALL.WIM;1".to_vec()].concat()).unwrap();
    assert!(looks_like_windows_iso(&p));
    std::fs::write(&p, vec![0u8; 40000]).unwrap();
    assert!(!looks_like_windows_iso(&p));
    let _ = std::fs::remove_file(&p);
}

#[cfg(any(windows, test))]
fn parse_usbs(text: &str) -> Vec<Usb> {
    text.find('[').and_then(|i| serde_json::from_str(text[i..].trim()).ok()).unwrap_or_default()
}

#[cfg(windows)]
fn list_usbs() -> Vec<Usb> {
    parse_usbs(&super::run_ps(include_str!("usb_listar.ps1")).unwrap_or_default())
}

#[cfg(not(windows))]
fn list_usbs() -> Vec<Usb> {
    vec![]
}

/// Kills `child` and, on Windows, everything it started (robocopy, DISM); returns when `child` is gone.
#[cfg(any(windows, all(test, unix)))]
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill(); // in case taskkill is missing or failed
    let _ = child.wait();
}

/// `root` and everything started from it, given each process' (id, parent, start time). Windows keeps the parent's id
/// after it dies, so what a dead script left running is found too; but it also reuses ids, and then a process older
/// than its parent, or than the script (`since`), is somebody else's.
fn family(all: &[(u32, Option<u32>, u64)], root: u32, since: u64) -> Vec<u32> {
    let start = |id: u32| all.iter().find(|p| p.0 == id).map(|p| p.2);
    let mut got = vec![root];
    let mut i = 0;
    while i < got.len() {
        let oldest = start(got[i]).unwrap_or(since).max(since);
        let new: Vec<u32> = all.iter().filter(|(id, parent, t)| *parent == Some(got[i]) && *t >= oldest && !got.contains(id)).map(|p| p.0).collect();
        got.extend(new);
        i += 1;
    }
    // Two seconds of slack for the script itself: the system's clock for processes may be a little behind ours.
    got.retain(|id| start(*id).is_some_and(|t| t >= since.saturating_sub(2)));
    got
}

/// Ends the write script and all it started, even if the script itself is already gone.
fn kill_family(root: u32, since: u64) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(mut sys) = System::new() else { return };
    // Twice: something may have started while the first round was ending the others.
    for _ in 0..2 {
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
        let all: Vec<_> = sys.processes().values().map(|p| (p.pid().as_u32(), p.parent().map(Pid::as_u32), p.start_time())).collect();
        for id in family(&all, root, since) {
            if let Some(p) = sys.processes().get(&Pid::from_u32(id)) {
                p.kill();
            }
        }
    }
}

/// Hands each line `child` prints to `line` until it closes its output. Returns false when `stop` came first,
/// with the process tree already killed. The output is read on another thread, so a program that stays silent
/// (DISM, for minutes) doesn't hide the cancel. That thread is never waited for: it ends when the pipe closes,
/// and a grandchild still holding the pipe can't lock us here.
#[cfg(any(windows, all(test, unix)))]
fn follow(child: &mut std::process::Child, stop: &AtomicBool, mut line: impl FnMut(String)) -> bool {
    use std::io::BufRead;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let Some(out) = child.stdout.take() else { return true };
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(out);
        let mut bytes = Vec::new();
        // Byte lines + lossy UTF-8: one odd character from a tool must not stop the reading (and hang the child).
        while reader.read_until(b'\n', &mut bytes).unwrap_or(0) > 0 {
            if tx.send(String::from_utf8_lossy(&bytes).trim().to_string()).is_err() {
                break;
            }
            bytes.clear();
        }
    });
    loop {
        if stop.load(Relaxed) {
            kill_tree(child);
            return false;
        }
        match rx.recv_timeout(std::time::Duration::from_millis(300)) {
            Ok(l) => line(l),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return true,
        }
    }
}

/// `usb_gravar.ps1` with its parameters.
#[cfg(any(windows, test))]
fn write_script(iso: &std::path::Path, usb: &Usb, gpt: bool) -> String {
    format!(
        "$Disk = {}; $Size = {}; $Removable = ${}; $Iso = '{}'; $Style = '{}'\n{}",
        usb.n,
        usb.size,
        usb.removable,
        iso.display().to_string().replace('\'', "''"),
        if gpt { "GPT" } else { "MBR" },
        include_str!("usb_gravar.ps1")
    )
}

/// Erases the drive and writes the ISO: Windows ISOs are copied to a FAT32 partition, others raw-written.
#[cfg(windows)]
fn write_usb(iso: &std::path::Path, usb: &Usb, gpt: bool, job: &Arc<Mutex<Job>>, stop: &AtomicBool, ctx: &egui::Context) -> Result<(), String> {
    let q = |s: &str| s.replace('\'', "''");
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut child = super::ps_command(&write_script(iso, usb, gpt))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Não foi possível iniciar o PowerShell: {e}"))?;
    lk(job).script = Some((child.id(), since));
    // Drain stderr on its own thread so a full pipe can never stall PowerShell; keep it for the error message.
    let mut err_pipe = child.stderr.take();
    let stderr = std::thread::spawn(move || {
        let mut v = Vec::new();
        if let Some(e) = err_pipe.as_mut() {
            let _ = e.read_to_end(&mut v);
        }
        String::from_utf8_lossy(&v).into_owned()
    });
    let mut raw = false;
    let mut ok = false;
    let mut failure: Option<String> = None;
    let ended = follow(&mut child, stop, |line| {
        let mut j = lk(job);
        if let Some(st) = line.strip_prefix("STEP|") {
            j.step = st.parse().unwrap_or(j.step);
        } else if let Some(e) = line.strip_prefix("ERRO|") {
            failure = Some(e.to_string());
        } else if line == "MODE|DD" {
            raw = true;
        } else if let Some(m) = line.strip_prefix("OK|") {
            ok = true;
            j.log.push(m.into());
        } else if !line.is_empty() {
            j.log.push(line);
        }
        drop(j);
        ctx.request_repaint();
    });
    if !ended {
        // robocopy killed a moment before the script looks like success to it (code 1), and it may have started DISM
        // after taskkill listed the tree. The script is gone now, so nothing new can appear after this sweep.
        // Then the ISO, which the killed script couldn't close.
        let _ = super::run_ps(&format!(
            "Get-WmiObject Win32_Process -Filter \"ParentProcessId={} AND (Name='robocopy.exe' OR Name='dism.exe')\" | ForEach-Object {{ taskkill /T /F /PID $_.ProcessId 2>&1 | Out-Null }}
Dismount-DiskImage -ImagePath '{}' -ErrorAction SilentlyContinue | Out-Null",
            child.id(),
            q(&iso.display().to_string())
        ));
        return Err("Gravação cancelada.".into());
    }
    let status = child.wait();
    let err_text = stderr.join().unwrap_or_default();
    let err_tail: String = err_text.trim().chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
    if !err_tail.is_empty() {
        lk(job).log.push(format!("PowerShell: {err_tail}"));
    }
    if let Some(e) = failure {
        return Err(e);
    }
    if !ok && !raw {
        // PowerShell ended without saying it finished: report its exit code and error text.
        let code = status.map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
        let detail = if err_tail.is_empty() { String::new() } else { format!(" Detalhe: {err_tail}") };
        return Err(format!("A preparação do pendrive parou sem concluir (código {code}).{detail}"));
    }
    if raw {
        lk(job).step = 2;
        raw_write(iso, usb, job, stop, ctx)?;
    }
    Ok(())
}

/// Writes the image byte by byte to \\.\PhysicalDriveN (like `dd`). The first block (partition table) goes last,
/// so Windows can't mount a half-written volume and block the remaining writes.
#[cfg(windows)]
fn raw_write(iso: &std::path::Path, usb: &Usb, job: &Arc<Mutex<Job>>, stop: &AtomicBool, ctx: &egui::Context) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    const BLOCK: usize = 4 << 20;
    let mut src = std::fs::File::open(iso).map_err(|e| e.to_string())?;
    let total = src.metadata().map_err(|e| e.to_string())?.len();
    if total > usb.size as u64 {
        return Err("A imagem é maior que o pendrive.".into());
    }
    let mut dev = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!(r"\\.\PhysicalDrive{}", usb.n))
        .map_err(|e| format!("Não foi possível abrir o pendrive para gravação: {e}"))?;
    lk(job).log.push("Gravando a imagem no pendrive...".into());
    let mut first = vec![0u8; BLOCK];
    let n0 = read_full(&mut src, &mut first)?;
    first.truncate(n0.div_ceil(4096) * 4096);
    let mut buf = vec![0u8; BLOCK];
    let mut pos = n0 as u64;
    dev.seek(SeekFrom::Start(BLOCK as u64)).map_err(|e| e.to_string())?;
    loop {
        if stop.load(Relaxed) {
            return Err("Gravação cancelada.".into());
        }
        let n = read_full(&mut src, &mut buf)?;
        if n == 0 {
            break;
        }
        // Disk writes must be whole sectors; pad the tail with zeros.
        let len = n.div_ceil(4096) * 4096;
        buf[n..len].fill(0);
        dev.write_all(&buf[..len]).map_err(|e| format!("Erro ao gravar no pendrive: {e}"))?;
        pos += n as u64;
        {
            let mut j = lk(job);
            (j.done, j.total) = (pos, total);
        }
        ctx.request_repaint();
    }
    dev.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    dev.write_all(&first).map_err(|e| format!("Erro ao gravar no pendrive: {e}"))?;
    dev.flush().map_err(|e| e.to_string())?;
    let _ = super::run_ps("Update-HostStorageCache");
    lk(job).log.push("Pendrive pronto.".into());
    Ok(())
}

#[cfg(windows)]
fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> Result<usize, String> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]).map_err(|e| e.to_string())? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

#[cfg(not(windows))]
fn write_usb(_: &std::path::Path, _: &Usb, _: bool, _: &Arc<Mutex<Job>>, _: &AtomicBool, _: &egui::Context) -> Result<(), String> {
    Err("Disponível apenas no Windows.".into())
}

pub(super) fn open_url(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
}

/// From here on the drive is erased. Cancel uses the same lock, so either it came first and this refuses,
/// or it finds step 1 and waits for the worker.
fn enter_erase(job: &Mutex<Job>, stop: &AtomicBool) -> Result<(), String> {
    let mut j = lk(job);
    if stop.load(Relaxed) {
        return Err("Gravação cancelada.".into());
    }
    j.step = 1;
    Ok(())
}

/// The worker's last act. A canceled job never ends as done, even if the work got to the end.
fn finish(job: &Mutex<Job>, stop: &AtomicBool, res: Result<(), String>, download_only: bool) {
    let mut j = lk(job);
    if let Err(e) = &res {
        j.log.push(format!("ERRO: {e}"));
    }
    j.error = match res {
        _ if stop.load(Relaxed) && j.step == 0 => Some("Cancelado.".into()),
        _ if stop.load(Relaxed) => Some("Cancelado. O pendrive pode ter ficado incompleto: formate-o antes de usar.".into()),
        res => res.err(),
    };
    if j.error.is_none() && !download_only {
        j.step = 3;
    }
    j.finished = true;
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

impl UsbTab {
    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|(j, ..)| !lk(j).finished)
    }

    /// A drive is being written, or will be as soon as the download of the same job ends.
    pub(super) fn writing(&self) -> bool {
        self.job.as_ref().is_some_and(|(j, .., download_only, _)| !download_only && !lk(j).finished)
    }

    /// Is there everything needed to create the drive? `allowed`: on Windows, as administrator.
    fn can_create(&self, allowed: bool) -> bool {
        let ready = self.iso.is_some() || matches!(self.source, Source::Linux(_));
        allowed && ready && self.usb.is_some() && !self.backup_running
    }

    fn start(&mut self, ctx: &egui::Context, download_only: bool) {
        // Whatever the screen allows, never two jobs on the same drive, nor a write over a backup.
        if self.busy() || (self.backup_running && !download_only) {
            return;
        }
        let job = Arc::new(Mutex::new(Job { iso: self.iso.clone(), ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (j, s, c) = (job.clone(), stop.clone(), ctx.clone());
        let (source, usb, gpt) = (self.source, self.usb.clone(), self.gpt);
        std::thread::spawn(move || {
            let work = || -> Result<(), String> {
                // Copy the path out first: holding the lock while download() locks again froze the app.
                let known = lk(&j).iso.clone();
                let iso = match (source, known) {
                    (_, Some(p)) => p,
                    (Source::Linux(i), None) => download(&DISTROS[i], &j, &s, &c)?,
                    _ => return Err("Escolha a imagem ISO primeiro.".to_string()),
                };
                lk(&j).iso = Some(iso.clone());
                if download_only {
                    return Ok(());
                }
                let usb = usb.as_ref().ok_or("Escolha o pendrive.")?;
                precheck_write(&iso, usb)?;
                enter_erase(&j, &s)?;
                write_usb(&iso, usb, gpt, &j, &s, &c)
            };
            // A bug in the worker becomes an error message instead of closing the program.
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|p| {
                let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
                Err(format!("Erro interno inesperado: {why}"))
            });
            finish(&j, &s, res, download_only);
            c.request_repaint();
        });
        self.job = Some((job, stop, Instant::now(), download_only, source));
    }

    /// The program is closing without waiting any longer: ends the write script and everything it started.
    /// Gives up after a few seconds, because this can't hold the window either.
    pub(super) fn stop_now(&self) {
        let Some((j, s, ..)) = &self.job else { return };
        s.store(true, Relaxed);
        let (finished, script) = {
            let j = lk(j);
            (j.finished, j.script)
        };
        let Some((id, since)) = script.filter(|_| !finished) else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            kill_family(id, since);
            let _ = tx.send(());
        });
        let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
    }

    fn refresh(&mut self) {
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        std::thread::spawn(move || *lk(&s) = Some(list_usbs()));
        self.listing = Some(slot);
    }

    /// Asks the worker to stop. Only a download frees the screen right away.
    pub(super) fn cancel(&self) {
        let Some((j, s, ..)) = &self.job else { return };
        let mut j = lk(j);
        if j.finished {
            return;
        }
        s.store(true, Relaxed);
        // Still downloading: the screen doesn't wait for a stalled network read, because `enter_erase` stops the
        // worker before it touches the drive. After that only the worker knows when the drive is free.
        if j.step == 0 {
            j.error = Some("Cancelado.".into());
            j.finished = true;
        }
    }

    /// Takes the ISO of the finished job, but only while the system it was started for is still the chosen one.
    fn adopt_iso(&mut self) {
        if let Some((j, .., source)) = &self.job {
            let j = lk(j);
            if j.finished && j.error.is_none() && self.iso.is_none() && *source == self.source {
                self.iso = j.iso.clone();
            }
        }
    }

    /// What `start` will write: the ISO file, or the system still to be downloaded.
    fn image_name(&self) -> Option<String> {
        match (&self.iso, self.source) {
            (Some(iso), _) => Some(file_name(iso)),
            (None, Source::Linux(i)) => Some(format!("{} (ainda será baixado)", DISTROS[i].name)),
            _ => None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // Collect finished background work.
        if let Some(found) = self.listing.as_ref().and_then(|l| lk(l).take()) {
            if self.usb.as_ref().is_some_and(|u| !found.contains(u)) {
                self.usb = None;
            }
            self.usbs = Some(found);
            self.listing = None;
        }
        // What isn't on the list can't stay chosen.
        if !self.show_external && self.usb.as_ref().is_some_and(|u| !u.removable) {
            self.usb = None;
        }
        if self.usbs.is_none() && self.listing.is_none() && cfg!(windows) {
            self.refresh();
        }
        if self.listing.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        let busy = self.busy();
        let canceling = busy && self.job.as_ref().is_some_and(|(_, s, ..)| s.load(Relaxed));
        self.adopt_iso();

        let mut create = false;
        let mut cancel = false;
        tema::page_header(ui, "Pendrive de instalação", "Baixe o Windows ou Linux e crie um pendrive bootável (UEFI e Legacy)", |ui| {
            if busy {
                cancel = ui.add_enabled(!canceling, tema::danger("stop", if canceling { "Cancelando..." } else { "Cancelar" })).clicked();
            } else {
                create = ui.add_enabled(self.can_create(cfg!(windows) && super::is_admin()), tema::danger("usb", "Criar pendrive bootável")).clicked();
            }
        });
        if !cfg!(windows) {
            super::notice(ui, "A gravação do pendrive funciona apenas no Windows. Neste computador dá para baixar a ISO.");
        } else if !super::is_admin() {
            super::admin_notice(ui, "Para formatar e gravar o pendrive é preciso permissão de administrador.", 4);
        }
        if self.backup_running {
            super::notice(ui, "Há um backup em andamento. Para não apagar um disco que ele está usando, o pendrive só pode ser criado quando o backup terminar.");
            self.confirm = false;
        }
        if cancel {
            self.cancel();
        }
        if create {
            self.confirm = true;
            self.agree = false;
        }

        egui::ScrollArea::vertical().id_salt("usb").show(ui, |ui| {
            self.progress(ui);
            ui.add_enabled_ui(!busy, |ui| {
                ui.columns(2, |c| {
                    // Plain top-down layout: the columns' justified layout would stretch the wrapped text.
                    let top = egui::Layout::top_down(egui::Align::Min);
                    c[0].with_layout(top, |ui| self.iso_card(ui));
                    c[1].with_layout(top, |ui| self.usb_card(ui));
                });
            });
        });

        if self.confirm {
            self.confirm_modal(ui);
        }
    }

    /// Step 1: which system, and the ISO file.
    fn iso_card(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        tema::label(ui, "1 · Sistema");
        tema::card(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let opts = [(Source::Windows11, "Windows 11"), (Source::Windows10, "Windows 10")]
                    .into_iter()
                    .chain(DISTROS.iter().enumerate().map(|(i, d)| (Source::Linux(i), d.name)))
                    .chain([(Source::File, "Arquivo ISO")]);
                for (s, name) in opts {
                    if tema::choice(ui, self.source == s, name) && self.source != s {
                        self.source = s;
                        self.iso = None;
                    }
                }
            });
            ui.add_space(12.0);
            match self.source {
                Source::Windows11 | Source::Windows10 => {
                    let (url, v) = if self.source == Source::Windows11 {
                        ("https://www.microsoft.com/pt-br/software-download/windows11", "11")
                    } else {
                        ("https://www.microsoft.com/pt-br/software-download/windows10ISO", "10")
                    };
                    ui.add(egui::Label::new(RichText::new(format!("A Microsoft só entrega a ISO do Windows {v} pela página oficial. Baixe por lá (opção \"Baixar imagem de disco ISO\") e depois escolha o arquivo aqui.")).color(p.muted)).wrap());
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(tema::secondary("external-link", "Abrir página da Microsoft")).clicked() {
                            open_url(url);
                        }
                        self.pick_button(ui);
                    });
                }
                Source::Linux(i) => {
                    ui.label(RichText::new(DISTROS[i].desc).family(tema::semi()));
                    ui.add(egui::Label::new(RichText::new("Baixada do site oficial e conferida pelo SHA-256 publicado. Fica salva em Downloads.").color(p.muted)).wrap());
                    ui.add_space(8.0);
                    if self.iso.is_none() && ui.add(tema::secondary("cloud-download", "Baixar ISO agora")).clicked() {
                        self.start(ui.ctx(), true);
                    }
                }
                Source::File => {
                    ui.add(egui::Label::new(RichText::new("Use uma ISO que já está no computador (Windows ou Linux).").color(p.muted)).wrap());
                    ui.add_space(8.0);
                    self.pick_button(ui);
                }
            }
            if let Some(iso) = &self.iso {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    tema::inline(ui, "circle-check", p.success);
                    ui.add(egui::Label::new(RichText::new(file_name(iso)).family(tema::semi())).truncate());
                });
            }
        });
    }

    fn pick_button(&mut self, ui: &mut egui::Ui) {
        if ui.add(tema::secondary("folder-open", "Escolher arquivo ISO")).clicked() {
            if let Some(f) = rfd::FileDialog::new().add_filter("Imagem ISO", &["iso"]).set_directory(downloads_dir()).pick_file() {
                self.iso = Some(f);
            }
        }
    }

    /// Step 2: the USB drive and the partition scheme.
    fn usb_card(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        tema::label(ui, "2 · Pendrive");
        tema::card(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Pendrives conectados").family(tema::semi()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.listing.is_some() {
                        ui.add(egui::Spinner::new().color(p.accent));
                    } else if ui.add_enabled(cfg!(windows), tema::ghost("rotate-right", "Atualizar")).clicked() {
                        self.refresh();
                    }
                });
            });
            ui.add_space(6.0);
            let mut list = self.usbs.clone().unwrap_or_default();
            let found = list.len();
            list.retain(|u| u.removable || self.show_external);
            let hidden = found - list.len();
            if list.is_empty() {
                ui.add(egui::Label::new(RichText::new(if self.usbs.is_none() && cfg!(windows) { "Procurando..." } else { "Nenhum pendrive encontrado. Conecte um (8 GB ou mais) e clique em Atualizar." }).color(p.muted)).wrap());
            }
            for u in list {
                let sel = self.usb.as_ref() == Some(&u);
                let fill = if sel { p.accent.gamma_multiply(0.12) } else { p.surface2 };
                let r = egui::Frame::new()
                    .fill(fill)
                    .stroke(egui::Stroke::new(1.0, if sel { p.accent } else { p.border }))
                    .corner_radius(tema::R_MD)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            tema::icon(ui, if u.removable { "usb" } else { "hard-drive" }, p.accent_text, 34.0);
                            ui.vertical(|ui| {
                                let letter = if u.letters.is_empty() { "sem letra".into() } else { u.letters.clone() };
                                let label = if u.labels.is_empty() { String::new() } else { format!(" · {}", u.labels) };
                                ui.label(RichText::new(format!("{letter}{label}")).family(tema::semi()));
                                ui.label(RichText::new(format!("{} · {}", u.name, gb(u.size as u64))).size(13.0).color(p.muted));
                                if !u.removable {
                                    tema::badge(ui, "HD/SSD externo", p.warning);
                                }
                            });
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.usb = Some(u.clone());
                }
                ui.add_space(6.0);
            }
            if hidden > 0 {
                let msg = if hidden == 1 {
                    "1 disco USB está oculto porque parece ser um HD ou SSD externo. Se for o seu pendrive, marque a opção abaixo.".to_string()
                } else {
                    format!("{hidden} discos USB estão ocultos porque parecem ser HDs ou SSDs externos. Se um deles for o seu pendrive, marque a opção abaixo.")
                };
                ui.add(egui::Label::new(RichText::new(msg).size(13.0).color(p.muted)).wrap());
            }
            ui.checkbox(&mut self.show_external, "Mostrar também HDs e SSDs externos");
            ui.add_space(8.0);
            ui.label(RichText::new("Tipo de inicialização (para ISOs do Windows)").size(13.0).color(p.muted));
            ui.horizontal(|ui| {
                if tema::choice(ui, !self.gpt, "UEFI + Legacy (MBR)") {
                    self.gpt = false;
                }
                if tema::choice(ui, self.gpt, "Só UEFI (GPT)") {
                    self.gpt = true;
                }
            });
            ui.add(egui::Label::new(RichText::new("MBR funciona na maioria dos computadores. Linux é gravado como imagem completa e já serve para os dois.").size(12.5).color(p.muted)).wrap());
        });
    }

    /// Stepper, progress bar and log of the running (or last) job.
    fn progress(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        let Some((job, stop, t0, download_only, _)) = &self.job else { return };
        let j = lk(job);
        tema::card(true).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !download_only {
                tema::stepper(ui, &["Baixar ISO", "Formatar pendrive", "Gravar arquivos", "Concluído"], j.step);
                ui.add_space(10.0);
            }
            ui.horizontal(|ui| {
                if let Some(e) = &j.error {
                    tema::inline(ui, "triangle-warning", p.danger);
                    ui.add(egui::Label::new(RichText::new(e).color(p.danger).family(tema::semi())).wrap());
                } else if j.finished {
                    tema::inline(ui, "circle-check", p.success);
                    let msg = if *download_only {
                        // The person may have chosen another system since.
                        let next = if j.iso == self.iso { " Agora escolha o pendrive." } else { "" };
                        format!("ISO pronta: {}.{next}", j.iso.as_deref().map(file_name).unwrap_or_default())
                    } else {
                        "Pendrive bootável pronto! Já pode remover e usar.".into()
                    };
                    ui.add(egui::Label::new(RichText::new(msg).family(tema::bold())).wrap());
                } else {
                    ui.add(egui::Spinner::new().color(p.accent));
                    let now = if stop.load(Relaxed) { "Cancelando..." } else { j.log.last().map_or("Iniciando...", |l| l) };
                    ui.label(RichText::new(now).family(tema::semi()));
                }
            });
            if !j.finished && j.total > 0 && (j.step == 0 || j.step == 2) {
                let secs = t0.elapsed().as_secs_f64().max(1.0);
                ui.add_space(8.0);
                ui.add(egui::ProgressBar::new(j.done as f32 / j.total as f32).fill(p.accent).corner_radius(6).show_percentage());
                ui.label(RichText::new(format!("{} de {} · {:.1} MB/s", gb(j.done), gb(j.total), j.done as f64 / secs / 1_048_576.0)).size(13.0).color(p.muted));
            }
            if j.log.len() > 1 {
                ui.add_space(8.0);
                egui::CollapsingHeader::new(RichText::new("Detalhes").size(13.0).color(p.muted)).id_salt("usb-log").show(ui, |ui| {
                    for l in &j.log {
                        ui.label(RichText::new(l).monospace().size(12.0).color(p.muted));
                    }
                });
            }
        });
        ui.add_space(16.0);
    }

    /// Explicit "this erases everything" confirmation.
    fn confirm_modal(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        let (Some(u), Some(image)) = (self.usb.clone(), self.image_name()) else {
            self.confirm = false;
            return;
        };
        let kind = if u.removable { "pendrive" } else { "HD/SSD externo" };
        let mut go = false;
        let mut close = false;
        egui::Modal::new(egui::Id::unique("usb-confirm")).frame(tema::card(false).inner_margin(24)).show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                tema::icon(ui, "triangle-warning", p.danger, 40.0);
                ui.label(RichText::new(format!("Apagar o {kind}?")).size(20.0).family(tema::bold()));
            });
            ui.add_space(10.0);
            if !u.removable {
                super::notice(ui, "Este disco parece ser um HD ou SSD externo, não um pendrive. Ele pode ser o disco do backup: confira antes de apagar.");
            }
            let letter = if u.letters.is_empty() { String::new() } else { format!(" ({})", u.letters) };
            ui.add(egui::Label::new(RichText::new(format!("Todos os arquivos de \"{}\"{letter}, {}, serão apagados para sempre e não poderão ser recuperados.", u.name, gb(u.size as u64)))).wrap());
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(format!("Será gravado: {image}")).family(tema::semi())).wrap());
            ui.add_space(12.0);
            ui.checkbox(&mut self.agree, format!("Entendo que todos os dados deste {kind} serão apagados"));
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                go = ui.add_enabled(self.agree, tema::danger("usb", "Apagar e criar")).clicked();
                close = ui.add(tema::ghost("stop", "Cancelar")).clicked();
            });
        });
        if close || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.confirm = false;
        }
        if go {
            self.confirm = false;
            self.start(ui.ctx(), false);
        }
    }
}



/// Regression: starting a Linux download used to lock the job state forever (the window froze).
#[test]
fn download_does_not_freeze_the_job_state() {
    let ctx = egui::Context::default();
    let mut t = UsbTab::default();
    t.source = Source::Linux(0);
    t.start(&ctx, true);
    let (job, stop, ..) = t.job.as_ref().unwrap();
    let t0 = Instant::now();
    let logged = loop {
        if let Ok(j) = job.try_lock() {
            if !j.log.is_empty() {
                break true;
            }
        }
        if t0.elapsed().as_secs() >= 5 {
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    stop.store(true, Relaxed);
    assert!(logged, "the worker kept the job locked");
}

#[cfg(test)]
fn tab_after_job(source: Source, iso: &str, error: Option<&str>) -> UsbTab {
    let job = Job { finished: true, iso: Some(iso.into()), error: error.map(String::from), ..Default::default() };
    UsbTab { source, job: Some((Arc::new(Mutex::new(job)), Arc::default(), Instant::now(), true, source)), ..Default::default() }
}

/// Regression: after downloading Ubuntu, choosing Debian or Windows still wrote the Ubuntu ISO.
#[test]
fn iso_is_only_adopted_by_the_system_it_was_downloaded_for() {
    let ubuntu = Some(PathBuf::from("ubuntu.iso"));
    let mut t = tab_after_job(Source::Linux(0), "ubuntu.iso", None);
    t.adopt_iso();
    assert_eq!(t.iso, ubuntu);
    // What clicking on another system does, then the next frame.
    for (source, want) in [(Source::Linux(2), None), (Source::Windows11, None), (Source::File, None), (Source::Linux(0), ubuntu)] {
        (t.source, t.iso) = (source, None);
        t.adopt_iso();
        assert_eq!(t.iso, want);
    }
}

/// Draws a screen without a window and returns every text on it, one per line.
#[cfg(test)]
pub(super) fn screen_texts(mut screen: impl FnMut(&mut egui::Ui)) -> String {
    let ctx = egui::Context::default();
    tema::apply(&ctx);
    let mut out = String::new();
    // A modal measures itself on the first frame and only paints on the next ones.
    for _ in 0..3 {
        let mut frame = ctx.run_ui(egui::RawInput::default(), &mut screen);
        frame.textures_delta.clear();
        out = frame.shapes.iter().filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x.galley.text().to_string() + "\n") } else { None }).collect();
    }
    out
}

/// The texts of the real screen with the confirmation open.
#[cfg(test)]
fn confirm_texts(t: &mut UsbTab) -> String {
    (t.usbs, t.usb, t.confirm) = (Some(vec![pendrive()]), Some(pendrive()), true);
    screen_texts(|ui| t.ui(ui))
}

#[cfg(test)]
fn pendrive() -> Usb {
    Usb { n: 1, name: "Kingston".into(), size: 8 << 30, letters: "E:".into(), labels: String::new(), removable: true }
}

#[cfg(test)]
fn external_hd() -> Usb {
    Usb { n: 2, name: "Seagate Expansion".into(), size: 1 << 40, letters: "F:".into(), labels: "BACKUP".into(), removable: false }
}

#[test]
fn a_drive_is_a_pendrive_only_if_the_list_says_so() {
    let drives = parse_usbs(concat!(
        r#"[{"n":1,"name":"Kingston","size":8589934592,"letters":"E:","labels":"","removable":true},"#,
        r#"{"n":2,"name":"Seagate","size":1099511627776,"letters":"F:","labels":"BACKUP","removable":false},"#,
        r#"{"n":3,"name":"Antigo","size":8589934592,"letters":"G:","labels":""}]"#
    ));
    assert_eq!(drives.iter().map(|u| (u.n, u.removable)).collect::<Vec<_>>(), [(1, true), (2, false), (3, false)]);
}

/// Regression: external HDs were offered as pendrives, even the one that had just received the backup.
#[test]
fn external_disks_are_hidden_until_asked_for() {
    let mut t = UsbTab { usbs: Some(vec![pendrive(), external_hd()]), ..Default::default() };
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("Kingston") && !texts.contains("Seagate"), "{texts}");
    assert!(texts.contains("1 disco USB está oculto"), "{texts}");
    t.usbs = Some(vec![external_hd(), Usb { n: 3, ..external_hd() }]);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("Nenhum pendrive encontrado") && texts.contains("2 discos USB estão ocultos"), "{texts}");
    t.usbs = Some(vec![pendrive()]);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(!texts.contains("oculto") && !texts.lines().any(|l| l == "HD/SSD externo"), "{texts}");
    (t.usbs, t.show_external) = (Some(vec![pendrive(), external_hd()]), true);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("Kingston") && texts.contains("Seagate") && !texts.contains("oculto"), "{texts}");
    assert_eq!(texts.lines().filter(|l| *l == "HD/SSD externo").count(), 1, "{texts}");
}

#[test]
fn hiding_external_disks_unselects_only_them() {
    let mut t = UsbTab { usbs: Some(vec![pendrive(), external_hd()]), usb: Some(external_hd()), show_external: true, ..Default::default() };
    screen_texts(|ui| t.ui(ui));
    assert!(t.usb == Some(external_hd()));
    t.show_external = false;
    screen_texts(|ui| t.ui(ui));
    assert!(t.usb.is_none());
    t.usb = Some(pendrive());
    screen_texts(|ui| t.ui(ui));
    assert!(t.usb == Some(pendrive()));
}

#[test]
fn confirmation_warns_about_an_external_disk() {
    let mut t = tab_after_job(Source::Linux(0), "ubuntu.iso", None);
    let texts = confirm_texts(&mut t);
    assert!(texts.contains("Apagar o pendrive?") && !texts.contains("disco do backup"), "{texts}");
    (t.usbs, t.usb, t.show_external) = (Some(vec![external_hd()]), Some(external_hd()), true);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("Apagar o HD/SSD externo?") && texts.contains("disco do backup"), "{texts}");
}

/// The script checks the media again before erasing, so it must be told what the person was shown.
#[test]
fn write_script_knows_what_was_shown() {
    let iso = std::path::Path::new("/x/d'água.iso");
    assert!(write_script(iso, &pendrive(), false).starts_with("$Disk = 1; $Size = 8589934592; $Removable = $true; $Iso = '/x/d''água.iso'; $Style = 'MBR'\n"));
    assert!(write_script(iso, &external_hd(), true).contains("; $Removable = $false; "));
}

/// Windows refuses Initialize-Disk on an erased pendrive that kept an empty partition table ("already initialized").
#[test]
fn write_script_only_initializes_a_raw_disk() {
    let s = write_script(std::path::Path::new("/x/win.iso"), &pendrive(), false);
    // In this order: erase, read the disk again (not from the cache), initialize only if RAW, stop if there are still
    // partitions, convert if the style is another, partition.
    let mut rest = s.as_str();
    for step in [
        "Clear-Disk -Number $Disk ",
        "try { Update-Disk -Number $Disk } catch {}",
        "$after = Get-CheckedDisk; $now = $after.PartitionStyle",
        "if ($now -eq 'RAW') {",
        "Initialize-Disk -Number $Disk -PartitionStyle $Style",
        "try { Update-Disk -Number $Disk } catch {}",
        "$after = Get-CheckedDisk; $now = $after.PartitionStyle",
        "if ($now -eq 'RAW') { throw $failed }",
        "if ($after.PartitionStyle -ne 'RAW' -and $after.NumberOfPartitions -ne 0) {",
        "throw \"O pendrive ainda tem partições (quantidade: $($after.NumberOfPartitions))",
        "if ($now -ne $Style) { Set-Disk -Number $Disk -PartitionStyle $Style }",
        "New-Partition -DiskNumber $Disk ",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("fora do lugar: {step}")).1;
    }
    assert_eq!((s.matches("Initialize-Disk -").count(), s.matches("Set-Disk -").count()), (1, 1));
}

#[test]
fn confirmation_names_the_image_to_be_written() {
    let mut t = tab_after_job(Source::Linux(0), "/x/ubuntu-26.04-desktop-amd64.iso", None);
    assert!(confirm_texts(&mut t).contains("Será gravado: ubuntu-26.04-desktop-amd64.iso"));
    // Same finished job, but now Debian is chosen and still has to be downloaded.
    (t.source, t.iso) = (Source::Linux(2), None);
    let texts = confirm_texts(&mut t);
    assert!(texts.contains("Será gravado: Debian"), "{texts}");
}

#[test]
fn iso_of_a_failed_job_is_never_adopted() {
    let mut t = tab_after_job(Source::Linux(0), "ubuntu.iso", Some("Cancelado."));
    t.adopt_iso();
    assert_eq!(t.iso, None);
}

#[test]
fn iso_of_an_unfinished_job_is_never_adopted() {
    let mut t = tab_after_job(Source::Linux(0), "ubuntu.iso", None);
    lk(&t.job.as_ref().unwrap().0).finished = false;
    t.adopt_iso();
    assert_eq!(t.iso, None);
}

#[test]
fn start_remembers_the_chosen_system() {
    // No ISO chosen: the worker ends right away, without touching the network.
    let mut t = UsbTab { source: Source::Windows10, ..Default::default() };
    t.start(&egui::Context::default(), true);
    assert!(t.job.as_ref().unwrap().4 == Source::Windows10);
}

/// The running job of a tab, in the given step, with nobody working on it.
#[cfg(test)]
fn tab_in_step(step: usize) -> UsbTab {
    let t = tab_after_job(Source::Linux(0), "ubuntu.iso", None);
    {
        let mut j = lk(&t.job.as_ref().unwrap().0);
        (j.finished, j.step) = (false, step);
    }
    t
}

/// Regression: a download canceled on the screen went on to erase the drive.
#[test]
fn canceled_download_never_erases_the_drive() {
    let t = tab_in_step(0);
    t.cancel();
    let (job, stop, ..) = t.job.as_ref().unwrap();
    assert!(lk(job).finished, "a stalled download must not hold the screen");
    assert!(enter_erase(job, stop).is_err());
    assert_eq!(lk(job).step, 0);
    // The worker ends later, even with good news: still canceled.
    finish(job, stop, Ok(()), false);
    {
        let j = lk(job);
        assert_eq!((j.step, j.error.as_deref()), (0, Some("Cancelado.")));
    }
    // Without Cancel it goes on.
    let t = tab_in_step(0);
    let (job, stop, ..) = t.job.as_ref().unwrap();
    assert!(enter_erase(job, stop).is_ok());
    assert_eq!(lk(job).step, 1);
}

/// Regression: Cancel released the screen with the old write still running on the drive.
#[test]
fn canceled_write_holds_the_screen_until_the_worker_ends() {
    for (step, res) in [(1, Ok(())), (2, Err("Erro ao gravar no pendrive".to_string()))] {
        let mut t = tab_in_step(step);
        t.cancel();
        let texts = screen_texts(|ui| t.ui(ui));
        assert!(texts.contains("Cancelando..."), "{texts}");
        // Nothing else may start meanwhile.
        let running = t.job.as_ref().unwrap().0.clone();
        t.start(&egui::Context::default(), true);
        let (job, stop, ..) = t.job.as_ref().unwrap();
        assert!(Arc::ptr_eq(job, &running) && !lk(job).finished);
        finish(job, stop, res, false);
        let j = lk(job);
        assert!(j.finished && j.step != 3 && j.error.as_ref().unwrap().starts_with("Cancelado."), "{:?}", j.error);
    }
}

#[test]
fn canceling_a_finished_job_changes_nothing() {
    let t = tab_after_job(Source::Linux(0), "ubuntu.iso", None);
    t.cancel();
    assert_eq!(lk(&t.job.as_ref().unwrap().0).error, None);
}

/// Regression: a silent DISM hid the cancel for minutes. The surviving "sleep" keeps the pipes open, like a
/// grandchild that escaped the kill: it must not lock the worker either.
#[cfg(unix)]
#[test]
fn cancel_ends_a_silent_program() {
    let sh = |script: &str| std::process::Command::new("sh").args(["-c", script]).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let mut lines = vec![];
    assert!(follow(&mut sh("echo a; echo b"), &stop, |l| lines.push(l)));
    assert_eq!(lines, ["a", "b"]);
    let mut child = sh("echo a; sleep 10; echo b");
    let (s, t0) = (stop.clone(), Instant::now());
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        s.store(true, Relaxed);
    });
    assert!(!follow(&mut child, &stop, |_| {}));
    assert!(t0.elapsed().as_secs() < 3, "{:?}", t0.elapsed());
    assert!(child.try_wait().unwrap().is_some(), "still running");
}

#[test]
fn downloads_never_share_the_partial_file() {
    let iso = std::path::Path::new("/x/ubuntu-26.04-desktop-amd64.iso");
    let (a, b) = (partial_path(iso), partial_path(iso));
    assert_ne!(a, b);
    assert!([a, b].iter().all(|p| p.parent() == iso.parent() && p.extension().unwrap() == "parcial"));
}

/// The "ISO pronta" card said "now choose the drive" even after another system was chosen.
#[test]
fn ready_card_names_the_iso() {
    let mut t = tab_after_job(Source::Linux(0), "/x/ubuntu-26.04-desktop-amd64.iso", None);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("ISO pronta: ubuntu-26.04-desktop-amd64.iso. Agora escolha o pendrive."), "{texts}");
    (t.source, t.iso) = (Source::Linux(2), None);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("ISO pronta: ubuntu-26.04-desktop-amd64.iso") && !texts.contains("escolha o pendrive"), "{texts}");
}

#[test]
fn verbatim_prefix_is_removed() {
    for (from, to) in [
        (r"\\?\C:\x", r"C:\x"),
        (r"\\?\C:\", r"C:\"),
        (r"\\?\UNC\srv\share\x", r"\\srv\share\x"),
        (r"\\?\Volume{1a2b}\x", r"\\?\Volume{1a2b}\x"),
        (r"\\?\é", r"\\?\é"),
        (r"C:\x", r"C:\x"),
        (r"\\srv\share", r"\\srv\share"),
        ("/home/x", "/home/x"),
    ] {
        assert_eq!(strip_verbatim(from), to);
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn free_space_of_the_temp_folder_is_known() {
    assert!(free_space(&std::env::temp_dir()).is_some());
}

/// Puts in `t` a job that only ends when the second function returned is called; the first tells if it was canceled.
#[cfg(test)]
pub(super) fn fake_job(t: &mut UsbTab, step: usize, download_only: bool) -> (impl Fn() -> bool + use<>, impl Fn() + use<>) {
    let (job, stop) = (Arc::new(Mutex::new(Job { step, ..Default::default() })), Arc::new(AtomicBool::new(false)));
    t.job = Some((job.clone(), stop.clone(), Instant::now(), download_only, t.source));
    let s = stop.clone();
    (move || s.load(Relaxed), move || finish(&job, &stop, Ok(()), download_only))
}

/// Regression: the drive receiving the backup could be erased.
#[test]
fn a_running_backup_blocks_the_drive_but_not_the_download() {
    let ctx = egui::Context::default();
    // This ISO doesn't exist: the worker gives up before touching any drive.
    let mut t = UsbTab { iso: Some("/x/nao-existe.iso".into()), usbs: Some(vec![pendrive()]), usb: Some(pendrive()), ..Default::default() };
    assert!(t.can_create(true));
    t.backup_running = true;
    assert!(!t.can_create(true));
    // The confirmation was already open.
    (t.confirm, t.agree) = (true, true);
    let texts = screen_texts(|ui| t.ui(ui));
    assert!(texts.contains("Há um backup em andamento") && !texts.contains("Apagar e criar"), "{texts}");
    t.start(&ctx, false);
    assert!(t.job.is_none(), "started over a running backup");
    t.start(&ctx, true);
    assert!(t.job.is_some(), "a download touches no drive");
    t.job = None;
    t.backup_running = false;
    assert!(!screen_texts(|ui| t.ui(ui)).contains("Há um backup"));
    t.start(&ctx, false);
    assert!(t.job.is_some());
}

#[test]
fn a_job_that_will_write_counts_from_the_download_on() {
    let mut t = UsbTab::default();
    assert!(!t.writing());
    for step in [0, 1, 2] {
        let (_, end) = fake_job(&mut t, step, false);
        assert!(t.writing(), "step {step}");
        if step > 0 {
            t.cancel();
            assert!(t.writing(), "still canceling, step {step}");
        }
        end();
        assert!(!t.writing(), "step {step}");
    }
    let _job = fake_job(&mut t, 0, true);
    assert!(!t.writing(), "only a download");
}

#[test]
fn family_finds_orphans_but_not_older_processes() {
    // 10 is the script, already dead: robocopy (11) and DISM (12) still have it as parent; 13 is DISM's.
    // 20 is an old program whose dead parent had the same id 10; 21 is its child, and 1 is unrelated.
    let all = [(1, None, 5), (13, Some(12), 102), (11, Some(10), 100), (12, Some(10), 101), (20, Some(10), 50), (21, Some(20), 200)];
    assert_eq!(family(&all, 10, 100), [11, 12, 13]);
    // Alive, it comes first, so it can't start anything else.
    assert_eq!(family(&[&all[..], &[(10, Some(1), 100)]].concat(), 10, 100), [10, 11, 12, 13]);
    // DISM (11) got the id of a dead program whose child (30) is older than DISM, though newer than the script.
    assert_eq!(family(&[(10, Some(1), 100), (11, Some(10), 200), (30, Some(11), 150)], 10, 100), [10, 11]);
    // The system's clock for processes may be a little behind ours: that spares nobody but the script.
    assert_eq!(family(&[(10, None, 99), (11, Some(10), 100), (12, Some(10), 99)], 10, 100), [10, 11]);
    // The id now belongs to an older process, or to nobody.
    assert_eq!(family(&[(10, None, 7)], 10, 100), Vec::<u32>::new());
}

/// The last resort of closing: the script and what it started die, even if the worker is stuck.
#[cfg(unix)]
#[test]
fn stop_now_ends_the_script_and_what_it_started() {
    use std::io::BufRead;
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 1;
    let mut child = std::process::Command::new("sh").args(["-c", "sleep 30 & echo $!; wait"]).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut grandchild = String::new();
    out.read_line(&mut grandchild).unwrap();
    let mut t = UsbTab::default();
    let (canceled, end) = fake_job(&mut t, 2, false);
    lk(&t.job.as_ref().unwrap().0).script = Some((child.id(), since));
    // Whatever way the window closes, the program ends by dropping `App`.
    let mut app = super::App::new(None, 0);
    app.usb = t;
    drop(app);
    assert!(canceled());
    child.wait().unwrap();
    // The "sleep" held the other end of the pipe: it closes only when that one is gone too.
    let t0 = Instant::now();
    out.read_line(&mut grandchild).unwrap();
    assert!(t0.elapsed().as_secs() < 5, "the grandchild outlived it");
    end();
    // A finished job has nothing to kill: its process id may already be somebody else's.
    let mut t = UsbTab::default();
    let (_, end) = fake_job(&mut t, 2, false);
    let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    lk(&t.job.as_ref().unwrap().0).script = Some((other.id(), since));
    end();
    t.stop_now();
    assert!(other.try_wait().unwrap().is_none());
    let _ = other.kill();
    let _ = other.wait();
}
