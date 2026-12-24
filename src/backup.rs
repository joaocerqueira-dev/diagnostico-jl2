//! Backup before formatting: user folders → a folder mirror or .zip on another drive, or to the cloud with rclone.
use super::tema;
use super::usb::{free_space, gb, lk};
use eframe::egui::{self, RichText};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CHUNK: usize = 4 << 20;

// ---------- sources ----------

#[derive(Default)]
struct Scan {
    files: u64,
    bytes: u64,
    done: bool,
}

struct Folder {
    name: String,
    path: PathBuf,
    on: bool,
    custom: bool,
    scan: Arc<Mutex<Scan>>,
}

impl Folder {
    fn new(name: String, path: PathBuf, custom: bool) -> Self {
        let scan = Arc::new(Mutex::new(Scan::default()));
        let (s, p) = (scan.clone(), path.clone());
        std::thread::spawn(move || {
            let (mut files, mut bytes) = (0, 0);
            walk(&p, &[], &AtomicBool::new(false), &mut |_, len| {
                files += 1;
                bytes += len;
                if files % 500 == 0 {
                    let mut g = lk(&s);
                    (g.files, g.bytes) = (files, bytes);
                }
            }, &mut |_, _| {});
            *lk(&s) = Scan { files, bytes, done: true };
        });
        Self { name, path, on: true, custom, scan }
    }
}

/// One destination name per source: "Fotos", "Fotos (2)", "Fotos (3)". Case is ignored, like Windows does,
/// and a source really called "Fotos (2)" keeps its name.
fn unique_names(names: &[String]) -> Vec<String> {
    use std::collections::HashSet;
    let mut taken: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let mut seen = HashSet::new();
    names
        .iter()
        .map(|n| {
            if seen.insert(n.to_lowercase()) {
                return n.clone();
            }
            let mut i = 2;
            while !taken.insert(format!("{n} ({i})").to_lowercase()) {
                i += 1;
            }
            format!("{n} ({i})")
        })
        .collect()
}

/// The path with links resolved and the real upper/lower case, or as given when that fails.
fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Adds a folder picked by the person. One already in the list is ticked instead of repeated.
fn add_folder(folders: &mut Vec<Folder>, path: PathBuf) {
    let new = real(&path);
    if let Some(f) = folders.iter_mut().find(|f| real(&f.path) == new) {
        f.on = true;
        return;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("Pasta".into());
    folders.push(Folder::new(name, path, true));
}

/// The person's standard folders (Windows asks the shell, so folders moved to OneDrive or another drive are found).
fn standard_folders() -> Vec<(String, PathBuf)> {
    #[cfg(windows)]
    {
        let ps = r#"[Console]::OutputEncoding = [Text.Encoding]::UTF8
$d = (New-Object -ComObject Shell.Application).NameSpace('shell:Downloads').Self.Path
@(
  @('Área de Trabalho', [Environment]::GetFolderPath('Desktop')),
  @('Documentos', [Environment]::GetFolderPath('MyDocuments')),
  @('Downloads', $d),
  @('Imagens', [Environment]::GetFolderPath('MyPictures')),
  @('Vídeos', [Environment]::GetFolderPath('MyVideos')),
  @('Músicas', [Environment]::GetFolderPath('MyMusic'))
) | ForEach-Object { "$($_[0])|$($_[1])" }"#;
        let out = super::run_ps(ps).unwrap_or_default();
        let found: Vec<_> = out.lines().filter_map(|l| l.trim().split_once('|')).filter(|(_, p)| !p.is_empty() && Path::new(p).is_dir()).map(|(n, p)| (n.to_string(), PathBuf::from(p))).collect();
        if !found.is_empty() {
            return found;
        }
    }
    let home = PathBuf::from(std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or(".".into()));
    [("Área de Trabalho", "Desktop"), ("Documentos", "Documents"), ("Downloads", "Downloads"), ("Imagens", "Pictures"), ("Vídeos", "Videos"), ("Vídeos", "Movies"), ("Músicas", "Music")]
        .into_iter()
        .map(|(n, d)| (n.to_string(), home.join(d)))
        .filter(|(_, p)| p.is_dir())
        .collect()
}

/// What must not be followed or read: links/junctions (loops, duplicates) and cloud-only files.
/// On Windows `is_symlink` covers junctions too, but not OneDrive's own reparse points, which hold real data.
fn skip_reason(meta: &std::fs::Metadata) -> Option<&'static str> {
    if meta.file_type().is_symlink() {
        return Some("link ou junção: o conteúdo de destino não foi copiado");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let a = meta.file_attributes();
        // FILE_ATTRIBUTE_OFFLINE / RECALL_ON_OPEN / RECALL_ON_DATA_ACCESS: the file lives only in the cloud.
        // Folders are walked anyway: what they hold may be on the disk.
        if meta.is_file() && a & (0x1000 | 0x40000 | 0x400000) != 0 {
            return Some("só existe na nuvem (OneDrive), já está salvo lá");
        }
    }
    None
}

/// The link's target is saved anyway, because `walk` reaches it from one of `sources` (already resolved by `real`).
/// Windows' hidden "My Pictures"-like junctions in Documents are the usual case.
fn in_backup(link: &Path, sources: &[PathBuf]) -> bool {
    let Ok(target) = std::fs::canonicalize(link) else { return false };
    // A disk mounted in a folder resolves to its own path inside the source, but `walk` doesn't enter it:
    // no step between the source and the target may be a link.
    sources.iter().any(|s| target.starts_with(s) && target.ancestors().take_while(|a| a != s).all(|a| std::fs::symlink_metadata(a).is_ok_and(|m| !m.file_type().is_symlink())))
}

/// Walks `root` without following links; calls `file` for each regular file and `fail` for everything left out,
/// except links to what `sources` already saves.
fn walk(root: &Path, sources: &[PathBuf], stop: &AtomicBool, file: &mut dyn FnMut(&Path, u64), fail: &mut dyn FnMut(&Path, String)) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if stop.load(Relaxed) {
            return;
        }
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) => {
                fail(&dir, format!("pasta sem acesso: {e}"));
                continue;
            }
        };
        for ent in rd {
            let p = match ent {
                Ok(e) => e.path(),
                Err(e) => {
                    fail(&dir, format!("pasta lida só em parte: {e}"));
                    continue;
                }
            };
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                fail(&p, "não foi possível ler".into());
                continue;
            };
            if let Some(why) = skip_reason(&meta) {
                if !(meta.file_type().is_symlink() && in_backup(&p, sources)) {
                    fail(&p, why.into());
                }
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                file(&p, meta.len());
            } else {
                fail(&p, "tipo de arquivo que não pode ser copiado".into());
            }
        }
    }
}

// ---------- destination ----------

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Local,
    Cloud,
}

#[derive(PartialEq, Clone, Copy)]
enum Provider {
    OneDrive,
    Drive,
    S3,
}

impl Provider {
    fn remote(self) -> &'static str {
        match self {
            Provider::OneDrive => "jl2-onedrive",
            Provider::Drive => "jl2-gdrive",
            Provider::S3 => "jl2-s3",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Provider::OneDrive => "OneDrive",
            Provider::Drive => "Google Drive",
            Provider::S3 => "S3 compatível",
        }
    }
}

#[derive(Default, Clone)]
struct S3 {
    endpoint: String,
    region: String,
    key: String,
    secret: String,
    bucket: String,
    /// Own Google OAuth app (avoids the shared rclone client's 403 rate_limit_exceeded). Empty = rclone's.
    gid: String,
    gsecret: String,
}

/// Google OAuth credentials, in order: environment variables, a `.env` beside the program, then the
/// `.env` this app saves in its own folder. Never stored in the code or the repository.
fn google_creds() -> (String, String) {
    let mut files = vec![app_dir().join(".env")];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        files.insert(0, d.join(".env"));
    }
    let get = |key: &str| {
        std::env::var(key).ok().filter(|v| !v.trim().is_empty()).or_else(|| {
            files.iter().find_map(|f| {
                let t = std::fs::read_to_string(f).ok()?;
                t.lines().find_map(|l| {
                    let (k, v) = l.trim().trim_start_matches("export ").split_once('=')?;
                    (k.trim() == key).then(|| v.trim().trim_matches(['"', '\'']).to_string()).filter(|v| !v.is_empty())
                })
            })
        })
    };
    (get("GOOGLE_DRIVE_CLIENT_ID").unwrap_or_default(), get("GOOGLE_DRIVE_CLIENT_SECRET").unwrap_or_default())
}

/// Remembers credentials typed in the screen, in this computer's app folder only.
fn save_google_creds(id: &str, secret: &str) {
    let _ = std::fs::create_dir_all(app_dir());
    let _ = std::fs::write(app_dir().join(".env"), format!("GOOGLE_DRIVE_CLIENT_ID={}\nGOOGLE_DRIVE_CLIENT_SECRET={}\n", id.trim(), secret.trim()));
}

/// Where Craft keeps rclone and its settings (never inside the folders being backed up).
fn app_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or(".".into())).join(if cfg!(target_os = "macos") { "Library/Application Support" } else { ".config" })
    });
    base.join("FichaTecnicaJL2")
}

fn rclone_path() -> PathBuf {
    app_dir().join(if cfg!(windows) { "rclone.exe" } else { "rclone" })
}

fn rclone_conf() -> PathBuf {
    app_dir().join("rclone.conf")
}

/// The account is usable: its section exists and holds a sign-in token (or S3 keys). A sign-in
/// that was interrupted leaves the section without a token, which doesn't count.
fn connected(p: Provider) -> bool {
    std::fs::read_to_string(rclone_conf()).is_ok_and(|t| section_ready(&t, p))
}

fn section_ready(conf: &str, p: Provider) -> bool {
    let head = format!("[{}]", p.remote());
    let Some(start) = conf.lines().position(|l| l.trim() == head) else { return false };
    let need = if p == Provider::S3 { "access_key_id" } else { "token" };
    conf.lines().skip(start + 1).take_while(|l| !l.trim_start().starts_with('[')).any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == need && !v.trim().is_empty()))
}

#[test]
fn interrupted_sign_in_is_not_connected() {
    let conf = "[jl2-gdrive]\ntype = drive\nscope = drive\ntoken = \n\n[jl2-onedrive]\ntype = onedrive\ntoken = {\"access_token\":\"x\"}\n";
    assert!(!section_ready(conf, Provider::Drive));
    assert!(section_ready(conf, Provider::OneDrive));
    assert!(!section_ready(conf, Provider::S3));
}

fn rclone() -> Command {
    let mut c = Command::new(rclone_path());
    c.arg("--config").arg(rclone_conf());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Downloads the official rclone for this computer and checks it against rclone's published SHA-256.
fn install_rclone() -> Result<(), String> {
    use sha2::Digest;
    let plat = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-amd64",
        ("windows", "aarch64") => "windows-arm64",
        ("windows", "x86") => "windows-386",
        ("macos", "aarch64") => "osx-arm64",
        ("macos", _) => "osx-amd64",
        ("linux", "aarch64") => "linux-arm64",
        _ => "linux-amd64",
    };
    let a = super::usb::agent();
    // rclone 1.64+ is built with Go 1.21, which no longer runs on Windows 7: use the last one that does.
    let ver = if super::is_win7() {
        "v1.63.1".to_string()
    } else {
        let ver = super::usb::get_text(&a, "https://downloads.rclone.org/version.txt")?;
        ver.split_whitespace().last().filter(|v| v.starts_with('v')).ok_or("Resposta inesperada do site do rclone")?.to_string()
    };
    let name = format!("rclone-{ver}-{plat}.zip");
    let sums = super::usb::get_text(&a, &format!("https://downloads.rclone.org/{ver}/SHA256SUMS"))?;
    let want = sums.lines().find(|l| l.ends_with(&name)).and_then(|l| l.split_whitespace().next()).ok_or("O rclone não publicou o código de conferência")?.to_lowercase();
    let mut resp = a.get(&format!("https://downloads.rclone.org/{ver}/{name}")).call().map_err(|e| format!("Falha ao baixar o rclone: {e}"))?;
    let mut zip_bytes = Vec::new(); // ~25 MB, fine in memory
    resp.body_mut().with_config().limit(200 << 20).reader().read_to_end(&mut zip_bytes).map_err(|e| format!("Falha ao baixar o rclone: {e}"))?;
    let mut h = sha2::Sha256::new();
    h.update(&zip_bytes);
    if super::usb::sha256_hex(h) != want {
        return Err("O rclone baixado não confere com o oficial (SHA-256). Tente de novo.".into());
    }
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).map_err(|e| e.to_string())?;
    let exe = if cfg!(windows) { "/rclone.exe" } else { "/rclone" };
    let idx = (0..z.len()).find(|i| z.by_index(*i).is_ok_and(|f| f.name().is_ok_and(|n| n.ends_with(exe)))).ok_or("rclone não encontrado no pacote")?;
    std::fs::create_dir_all(app_dir()).map_err(|e| e.to_string())?;
    let tmp = rclone_path().with_extension("novo");
    let mut out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    std::io::copy(&mut z.by_index(idx).map_err(|e| e.to_string())?, &mut out).map_err(|e| e.to_string())?;
    drop(out);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&tmp, rclone_path()).map_err(|e| e.to_string())
}

/// The rclone processes this app runs, kept globally so Cancel, a new attempt or closing the app can always end them.
static AUTH: Mutex<Option<std::process::Child>> = Mutex::new(None);
static UPLOAD: Mutex<Option<std::process::Child>> = Mutex::new(None);
static AUTH_CANCEL: AtomicBool = AtomicBool::new(false);
/// rclone's sign-in page listens here while it waits for the browser.
const AUTH_PORT: u16 = 53682;
/// An abandoned browser login gives up after this long instead of holding the port forever.
const AUTH_TIMEOUT: Duration = Duration::from_secs(300);

/// Kills and reaps the process in `slot`, if any.
fn kill_slot(slot: &Mutex<Option<std::process::Child>>) {
    if let Some(mut ch) = lk(slot).take() {
        let _ = ch.kill();
        let _ = ch.wait();
    }
}

/// Ends the sign-in in progress (Cancel button, a new attempt, the app closing).
pub(super) fn stop_auth() {
    AUTH_CANCEL.store(true, Relaxed);
    kill_slot(&AUTH);
}

/// Ends every rclone this app started. Called when the app closes.
pub(super) fn stop_all() {
    stop_auth();
    kill_slot(&UPLOAD);
}

fn port_free() -> bool {
    std::net::TcpListener::bind(("127.0.0.1", AUTH_PORT)).is_ok()
}

/// Frees the sign-in port from an rclone left over by an earlier run (crash, forced close).
/// Only processes named rclone are stopped; returns the name of anything else holding the port.
fn free_auth_port() -> Option<String> {
    if port_free() {
        return None;
    }
    let mut other = None;
    #[cfg(windows)]
    {
        // netstat instead of Get-NetTCPConnection, which Windows 7 doesn't have. A listener's remote
        // address is 0.0.0.0:0 (the state word is translated, e.g. ESCUTANDO, so it isn't matched).
        let ps = format!(
            "netstat -ano -p TCP | Where-Object {{ $_ -match ':{AUTH_PORT}\\s+0\\.0\\.0\\.0:0\\s+\\S+\\s+(\\d+)' }} | ForEach-Object {{ $p = Get-Process -Id ([int]$Matches[1]) -ErrorAction SilentlyContinue; if ($p -and $p.ProcessName -eq 'rclone') {{ Stop-Process -Id $p.Id -Force }} elseif ($p) {{ \"BUSY|$($p.ProcessName)\" }} }}"
        );
        other = super::run_ps(&ps).and_then(|o| o.lines().find_map(|l| l.trim().strip_prefix("BUSY|").map(String::from)));
    }
    #[cfg(unix)]
    {
        let out = Command::new("lsof").args(["-nP", &format!("-iTCP:{AUTH_PORT}"), "-sTCP:LISTEN", "-Fpc"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut pid = None;
        for l in out.lines() {
            if let Some(v) = l.strip_prefix('p') {
                pid = Some(v.to_string());
            } else if let (Some(name), Some(id)) = (l.strip_prefix('c'), &pid) {
                if name == "rclone" {
                    let _ = Command::new("kill").arg(id).status();
                } else {
                    other = Some(name.to_string());
                }
            }
        }
    }
    for _ in 0..20 {
        if port_free() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Some(other.unwrap_or_else(|| "outro programa".into()))
}

fn port_busy_msg(who: &str) -> String {
    format!("A porta {AUTH_PORT}, usada para o login no navegador, está ocupada por \"{who}\". Feche esse programa (ou reinicie o computador) e tente de novo.")
}

/// Creates the rclone remote. OneDrive and Google Drive open the browser to sign in (rclone's own app, no keys here).
fn connect(p: Provider, s3: &S3) -> Result<(), String> {
    // Never two sign-ins at once: end any earlier one before starting.
    kill_slot(&AUTH);
    AUTH_CANCEL.store(false, Relaxed);
    if !rclone_path().exists() {
        install_rclone()?;
    }
    let oauth = p != Provider::S3;
    let mut attempt = 0;
    let err = loop {
        attempt += 1;
        if oauth {
            if let Some(who) = free_auth_port() {
                return Err(port_busy_msg(&who));
            }
        }
        if AUTH_CANCEL.load(Relaxed) {
            return Err("Conexão cancelada.".into());
        }
        let mut c = rclone();
        c.args(["config", "create", p.remote()]);
        match p {
            Provider::OneDrive => c.args(["onedrive"]),
            Provider::Drive => {
                c.args(["drive", "scope=drive"]);
                // Written into this remote in rclone.conf, so token refreshes during uploads use the same app.
                if !s3.gid.trim().is_empty() {
                    c.arg(format!("client_id={}", s3.gid.trim())).arg(format!("client_secret={}", s3.gsecret.trim()));
                }
                &mut c
            }
            Provider::S3 => c.args(["s3", "provider=Other", "env_auth=false"]).arg(format!("endpoint={}", s3.endpoint.trim())).arg(format!("region={}", s3.region.trim())).arg(format!("access_key_id={}", s3.key.trim())).arg(format!("secret_access_key={}", s3.secret.trim())),
        };
        let mut child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Não foi possível abrir o rclone: {e}"))?;
        // Read rclone's messages as they come, so a full pipe can never stall it.
        let err = Arc::new(Mutex::new(String::new()));
        let reader = child.stderr.take().map(|mut e| {
            let err = err.clone();
            std::thread::spawn(move || {
                let mut t = String::new();
                let _ = e.read_to_string(&mut t);
                *lk(&err) = t;
            })
        });
        *lk(&AUTH) = Some(child);
        let t0 = Instant::now();
        let status = loop {
            let mut g = lk(&AUTH);
            let Some(ch) = g.as_mut() else { break None }; // Cancel took and killed it
            if let Ok(Some(st)) = ch.try_wait() {
                g.take();
                break Some(st);
            }
            drop(g);
            if t0.elapsed() > AUTH_TIMEOUT {
                kill_slot(&AUTH);
                if let Some(r) = reader {
                    let _ = r.join();
                }
                let _ = rclone().args(["config", "delete", p.remote()]).status();
                return Err("O login não foi concluído em 5 minutos. Clique em Conectar para tentar de novo.".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        if let Some(r) = reader {
            let _ = r.join();
        }
        let err = lk(&err).clone();
        match status {
            None => {
                let _ = rclone().args(["config", "delete", p.remote()]).status();
                return Err("Conexão cancelada.".into());
            }
            Some(st) if st.success() && connected(p) => break None,
            Some(_) => {
                let _ = rclone().args(["config", "delete", p.remote()]).status();
                let lower = err.to_lowercase();
                // "address already in use" (Unix) / "only one usage of each socket address" (Windows).
                if oauth && (lower.contains("address already in use") || lower.contains("only one usage")) {
                    if attempt < 2 {
                        continue; // clean the stale rclone and try once more
                    }
                    break Some(port_busy_msg("um rclone que não fechou"));
                }
                if lower.contains("rate_limit_exceeded") || lower.contains("rate limit") {
                    break Some("O Google recusou o login (limite do app compartilhado do rclone). Abra \"Avançado · credenciais OAuth próprias\" e use um Client ID seu.".into());
                }
                break Some(format!("Não foi possível conectar a conta. {}", err.trim().lines().last().unwrap_or("")));
            }
        }
    };
    if let Some(e) = err {
        return Err(e);
    }
    // A quick listing proves the login works before anything is uploaded.
    let root = if p == Provider::S3 { format!("{}:{}", p.remote(), s3.bucket.trim()) } else { format!("{}:", p.remote()) };
    let out = rclone().args(["lsf", "--max-depth", "1", "--contimeout", "15s", "--timeout", "30s", "--retries", "1", &root]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let _ = rclone().args(["config", "delete", p.remote()]).status();
        Err(format!("A conta foi criada mas não respondeu: {}", String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("")))
    }
}

/// Puts the technical sheet PDF in the connected Google Drive or OneDrive and returns a public
/// "anyone with the link" address, so the label's QR code opens that same PDF on any phone.
pub(super) fn publish_pdf(bytes: &[u8], name: &str) -> Result<String, String> {
    // S3 links expire within a week, so only Drive/OneDrive give a label that keeps working.
    let p = [Provider::Drive, Provider::OneDrive]
        .into_iter()
        .find(|p| connected(*p))
        .ok_or("Para o QR code abrir o PDF, ele precisa ficar na nuvem. Conecte o Google Drive ou o OneDrive na aba Backup (opção Nuvem) e gere a etiqueta de novo.")?;
    if !rclone_path().exists() {
        install_rclone()?;
    }
    std::fs::create_dir_all(app_dir()).map_err(|e| e.to_string())?;
    let tmp = app_dir().join(name);
    std::fs::write(&tmp, bytes).map_err(|e| format!("Não foi possível preparar o PDF: {e}"))?;
    let dest = format!("{}:JL2-Fichas/{name}", p.remote());
    let net = ["--contimeout", "15s", "--timeout", "60s", "--retries", "3"];
    let up = rclone().arg("copyto").arg(&tmp).arg(&dest).args(net).stdin(Stdio::null()).output();
    let _ = std::fs::remove_file(&tmp);
    let up = up.map_err(|e| format!("Não foi possível iniciar o envio: {e}"))?;
    if !up.status.success() {
        return Err(format!("Não foi possível enviar o PDF para o {}: {}", p.label(), String::from_utf8_lossy(&up.stderr).trim().lines().last().unwrap_or("")));
    }
    let link = rclone().arg("link").arg(&dest).args(net).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let url = String::from_utf8_lossy(&link.stdout).trim().to_string();
    if !link.status.success() || !url.starts_with("https://") {
        return Err(format!("O PDF foi enviado, mas o {} não criou o link público: {}", p.label(), String::from_utf8_lossy(&link.stderr).trim().lines().last().unwrap_or("")));
    }
    Ok(url)
}

// ---------- the job ----------

#[derive(Default)]
struct Job {
    phase: String,
    current: String,
    done_bytes: u64,
    total_bytes: u64,
    done_files: u64,
    total_files: u64,
    skipped: Vec<(String, String)>,
    finished: bool,
    error: Option<String>,
    dest: String,
    report: Option<PathBuf>,
}

struct Plan {
    sources: Vec<(String, PathBuf)>,
    total_bytes: u64,
    total_files: u64,
    mode: Mode,
    dest: Option<PathBuf>,
    zip: bool,
    provider: Provider,
    bucket: String,
}

fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, m, d) = super::civil((secs / 86400) as i64);
    format!("{y}-{m:02}-{d:02} {:02}h{:02}", secs % 86400 / 3600, secs % 3600 / 60)
}

fn fmt_n(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Copies `r` into `w` 4 MiB at a time, counting bytes into the job and stopping on cancel.
fn pump(r: &mut impl Read, w: &mut impl Write, buf: &mut [u8], job: &Mutex<Job>, stop: &AtomicBool, ctx: &egui::Context) -> std::io::Result<u64> {
    let mut n_total = 0;
    loop {
        if stop.load(Relaxed) {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelado"));
        }
        let n = r.read(buf)?;
        if n == 0 {
            return Ok(n_total);
        }
        w.write_all(&buf[..n])?;
        n_total += n as u64;
        lk(job).done_bytes += n as u64;
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// Already-compressed formats are stored as is: deflating them again only costs time.
fn stored(p: &Path) -> bool {
    let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    matches!(e.as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "mp4" | "mov" | "mkv" | "avi" | "mp3" | "aac" | "m4a" | "flac" | "ogg" | "zip" | "rar" | "7z" | "gz" | "iso" | "docx" | "xlsx" | "pptx" | "pdf")
}

fn zip_time(p: &Path) -> Option<zip::DateTime> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let (y, m, d) = super::civil((t / 86400) as i64);
    zip::DateTime::from_date_and_time(y as u16, m as u8, d as u8, (t % 86400 / 3600) as u8, (t % 3600 / 60) as u8, (t % 60) as u8).ok()
}

fn run_local(plan: &Plan, job: &Arc<Mutex<Job>>, stop: &AtomicBool, ctx: &egui::Context) -> Result<(), String> {
    let dest = plan.dest.clone().ok_or("Escolha onde salvar o backup.")?;
    for (_, src) in &plan.sources {
        if dest.starts_with(src) {
            return Err(format!("O destino fica dentro de \"{}\", que está sendo salva. Escolha outro disco ou pasta.", src.display()));
        }
    }
    if let Some(free) = free_space(&dest) {
        if free < plan.total_bytes + (200 << 20) {
            return Err(format!("Espaço insuficiente no destino: o backup tem {} e há {} livres.", gb(plan.total_bytes), gb(free)));
        }
    }
    let base = format!("Backup JL2 - {} - {}", super::host_name(), stamp());
    let mut buf = vec![0u8; CHUNK];
    let real_sources: Vec<PathBuf> = plan.sources.iter().map(|(_, s)| real(s)).collect();
    let skip = |p: &Path, why: String| lk(job).skipped.push((p.display().to_string(), why));
    let report_at;

    if plan.zip {
        let path = dest.join(format!("{base}.zip"));
        let tmp = dest.join(format!("{base}.zip.parcial"));
        let f = std::fs::File::create(&tmp).map_err(|e| format!("Não foi possível criar o arquivo no destino: {e}"))?;
        let mut z = zip::ZipWriter::new(std::io::BufWriter::with_capacity(CHUNK, f));
        let mut written = 0u64;
        let res = (|| -> Result<(), String> {
            for (name, src) in &plan.sources {
                let mut files = Vec::new();
                walk(src, &real_sources, stop, &mut |p, len| files.push((p.to_path_buf(), len)), &mut |p, w| skip(p, w));
                for (p, len) in files {
                    if stop.load(Relaxed) {
                        return Err("Backup cancelado.".into());
                    }
                    lk(job).current = p.display().to_string();
                    let before = lk(job).done_bytes;
                    let mut r = match std::fs::File::open(&p) {
                        Ok(r) => r,
                        Err(e) => {
                            skip(&p, format!("em uso ou sem permissão: {e}"));
                            lk(job).done_bytes += len;
                            continue;
                        }
                    };
                    let rel = p.strip_prefix(src).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                    let mut opt = zip::write::SimpleFileOptions::default()
                        .large_file(len >= 0xFFFF_0000)
                        .compression_method(if stored(&p) { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated });
                    if let Some(t) = zip_time(&p) {
                        opt = opt.last_modified_time(t);
                    }
                    z.start_file(format!("{name}/{rel}"), opt).map_err(|e| format!("Erro no arquivo .zip: {e}"))?;
                    match pump(&mut r, &mut z, &mut buf, job, stop, ctx) {
                        Ok(_) => {
                            written += 1;
                            lk(job).done_files += 1;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Err("Backup cancelado.".into()),
                        Err(e) => {
                            // A read failure mid-file: drop the half entry and carry on.
                            let _ = z.abort_file();
                            skip(&p, format!("erro de leitura: {e}"));
                            let mut j = lk(job);
                            j.done_bytes = before + len;
                        }
                    }
                }
            }
            lk(job).phase = "Verificando o arquivo .zip".into();
            let f = z.finish().map_err(|e| format!("Erro ao fechar o .zip (disco cheio?): {e}"))?;
            f.into_inner().map_err(|e| format!("Erro ao gravar no destino: {e}"))?.sync_all().map_err(|e| e.to_string())?;
            let check = zip::ZipArchive::new(std::fs::File::open(&tmp).map_err(|e| e.to_string())?).map_err(|e| format!("O .zip gerado não abriu na verificação: {e}"))?;
            if check.len() as u64 != written {
                return Err(format!("Verificação falhou: o .zip tem {} arquivos, eram esperados {written}.", check.len()));
            }
            Ok(())
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        lk(job).dest = path.display().to_string();
        report_at = dest.join(format!("{base} - relatório.txt"));
    } else {
        let root = dest.join(&base);
        for (name, src) in &plan.sources {
            let mut files = Vec::new();
            walk(src, &real_sources, stop, &mut |p, len| files.push((p.to_path_buf(), len)), &mut |p, w| skip(p, w));
            for (p, len) in files {
                if stop.load(Relaxed) {
                    return Err("Backup cancelado.".into());
                }
                lk(job).current = p.display().to_string();
                let before = lk(job).done_bytes;
                let to = root.join(name).join(p.strip_prefix(src).unwrap_or(&p));
                let res = (|| -> std::io::Result<()> {
                    let mut r = std::fs::File::open(&p)?;
                    if let Some(d) = to.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    let mut w = std::fs::File::create(&to)?;
                    let n = pump(&mut r, &mut w, &mut buf, job, stop, ctx)?;
                    // Verification: what was written is what was there.
                    if n != len || w.metadata()?.len() != n {
                        return Err(std::io::Error::other("o arquivo mudou durante a cópia"));
                    }
                    if let Ok(t) = std::fs::metadata(&p).and_then(|m| m.modified()) {
                        let _ = w.set_modified(t);
                    }
                    Ok(())
                })();
                match res {
                    Ok(()) => lk(job).done_files += 1,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                        let _ = std::fs::remove_file(&to);
                        return Err("Backup cancelado. O que já foi copiado ficou no destino.".into());
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&to);
                        skip(&p, format!("em uso ou sem permissão: {e}"));
                        lk(job).done_bytes = before + len;
                    }
                }
            }
        }
        lk(job).dest = root.display().to_string();
        report_at = root.join("Relatório do backup.txt");
    }
    let text = report(&lk(job));
    std::fs::write(&report_at, text).map_err(|e| format!("Backup feito, mas o relatório não foi salvo: {e}"))?;
    lk(job).report = Some(report_at);
    Ok(())
}

/// One rclone JSON log line → progress, current file, or a failed file.
fn parse_rclone(line: &str, job: &Mutex<Job>, before: u64, folder_total: u64) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return };
    let mut j = lk(job);
    if let Some(st) = v.get("stats") {
        let b = st.get("bytes").and_then(|x| x.as_u64()).unwrap_or(0);
        j.done_bytes = before + b.min(folder_total.max(b));
        if let Some(name) = st.get("transferring").and_then(|t| t.get(0)).and_then(|t| t.get("name")).and_then(|n| n.as_str()) {
            j.current = name.to_string();
        }
    } else if v.get("level").and_then(|l| l.as_str()) == Some("error") {
        let obj = v.get("object").and_then(|o| o.as_str()).unwrap_or("");
        let msg = v.get("msg").and_then(|m| m.as_str()).unwrap_or("").to_string();
        if !obj.is_empty() {
            j.skipped.push((obj.to_string(), msg));
        }
    } else if v.get("msg").and_then(|m| m.as_str()).is_some_and(|m| m.starts_with("Copied")) {
        j.done_files += 1;
    }
}

fn run_cloud(plan: &Plan, job: &Arc<Mutex<Job>>, stop: &AtomicBool, ctx: &egui::Context) -> Result<(), String> {
    use std::io::BufRead;
    if !connected(plan.provider) {
        return Err(format!("Conecte a conta {} primeiro.", plan.provider.label()));
    }
    let base = format!("Backup JL2 - {} - {}", super::host_name(), stamp());
    let bucket = if plan.provider == Provider::S3 { format!("{}/", plan.bucket.trim().trim_matches('/')) } else { String::new() };
    let root = format!("{}:{bucket}JL2-Backup/{base}", plan.provider.remote());
    let real_sources: Vec<PathBuf> = plan.sources.iter().map(|(_, s)| real(s)).collect();
    let mut before = 0u64;
    for (name, src) in &plan.sources {
        // Folder size from the same walk, so the bar is right even before rclone's first stats line.
        let (mut size, mut _n) = (0u64, 0u64);
        walk(src, &real_sources, stop, &mut |_, l| {
            size += l;
            _n += 1;
        }, &mut |p, w| lk(job).skipped.push((p.display().to_string(), w)));
        let mut attempt = 0;
        loop {
            attempt += 1;
            lk(job).phase = format!("Enviando {name}{}", if attempt > 1 { format!(" (tentativa {attempt})") } else { String::new() });
            let mut child = rclone()
                .arg("copy")
                .arg(src)
                .arg(format!("{root}/{name}"))
                .args(["--retries", "5", "--retries-sleep", "10s", "--low-level-retries", "20", "--skip-links"])
                .args(["--stats", "1s", "--stats-log-level", "NOTICE", "--use-json-log", "-v"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Não foi possível iniciar o envio: {e}"))?;
            let mut r = std::io::BufReader::new(child.stderr.take().ok_or("sem saída do rclone")?);
            // Held globally so closing the app ends the upload too.
            *lk(&UPLOAD) = Some(child);
            let mut bytes = Vec::new();
            let mut last_err = String::new();
            while r.read_until(b'\n', &mut bytes).unwrap_or(0) > 0 {
                let line = String::from_utf8_lossy(&bytes).to_string();
                bytes.clear();
                if line.contains("\"level\":\"error\"") {
                    last_err = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|v| v.get("msg")?.as_str().map(String::from)).unwrap_or_default();
                }
                parse_rclone(&line, job, before, size);
                ctx.request_repaint_after(Duration::from_millis(200));
                if stop.load(Relaxed) {
                    kill_slot(&UPLOAD);
                    break;
                }
            }
            let child = lk(&UPLOAD).take();
            let code = child.and_then(|mut c| c.wait().ok()).and_then(|s| s.code()).unwrap_or(-1);
            if stop.load(Relaxed) {
                return Err("Backup cancelado. O que já foi enviado ficou na nuvem; rodar de novo continua de onde parou.".into());
            }
            match code {
                0 | 9 => break,
                // 6/2/4: some files failed (already listed); the rest went up.
                2 | 4 | 6 => break,
                // 5: temporary error after rclone's own retries (connection lost): wait and try again.
                5 | -1 if attempt < 3 => {
                    lk(job).phase = format!("Sem conexão. Tentando de novo em 30 s... ({last_err})");
                    for _ in 0..30 {
                        if stop.load(Relaxed) {
                            return Err("Backup cancelado.".into());
                        }
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
                _ => return Err(format!("O envio falhou (rclone {code}). {last_err}")),
            }
        }
        before += size;
        lk(job).done_bytes = before;
    }
    let local_report = app_dir().join(format!("{base} - relatório.txt"));
    lk(job).dest = format!("{} › JL2-Backup/{base}", plan.provider.label());
    std::fs::create_dir_all(app_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&local_report, report(&lk(job))).map_err(|e| e.to_string())?;
    let _ = rclone().arg("copyto").arg(&local_report).arg(format!("{root}/Relatório do backup.txt")).status();
    lk(job).report = Some(local_report);
    Ok(())
}

fn report(j: &Job) -> String {
    let mut s = format!(
        "RELATÓRIO DO BACKUP - JL2 Solutions\nComputador: {}\nData: {}\nDestino: {}\n\nArquivos salvos: {}\nTamanho total: {}\nArquivos não copiados: {}\n",
        super::host_name(),
        super::now(),
        j.dest,
        fmt_n(j.done_files),
        gb(j.total_bytes),
        j.skipped.len()
    );
    if !j.skipped.is_empty() {
        s += "\nARQUIVOS NÃO COPIADOS (confira antes de formatar):\n";
        for (p, why) in &j.skipped {
            s += &format!("- {p}  ->  {why}\n");
        }
    }
    s
}

// ---------- screen ----------

pub struct Backup {
    folders: Option<Vec<Folder>>,
    loading: Option<Arc<Mutex<Option<Vec<(String, PathBuf)>>>>>,
    mode: Mode,
    zip: bool,
    dest: Option<PathBuf>,
    provider: Provider,
    s3: S3,
    conn: Option<Arc<Mutex<Option<Result<(), String>>>>>,
    conn_msg: Option<Result<String, String>>,
    job: Option<(Arc<Mutex<Job>>, Arc<AtomicBool>, Instant)>,
}

impl Default for Backup {
    fn default() -> Self {
        Self { folders: None, loading: None, mode: Mode::Local, zip: false, dest: None, provider: Provider::OneDrive, s3: { let (gid, gsecret) = google_creds(); S3 { gid, gsecret, ..Default::default() } }, conn: None, conn_msg: None, job: None }
    }
}

/// Closing the app ends any sign-in or upload still running, so no rclone is left holding the port.
impl Drop for Backup {
    fn drop(&mut self) {
        if let Some((_, stop, _)) = &self.job {
            stop.store(true, Relaxed);
        }
        stop_all();
    }
}

impl Backup {
    fn totals(&self) -> (u64, u64, bool) {
        let mut t = (0, 0, true);
        for f in self.folders.iter().flatten().filter(|f| f.on) {
            let s = lk(&f.scan);
            t.0 += s.bytes;
            t.1 += s.files;
            t.2 &= s.done;
        }
        t
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (bytes, files, _) = self.totals();
        let on: Vec<&Folder> = self.folders.iter().flatten().filter(|f| f.on).collect();
        let names = unique_names(&on.iter().map(|f| f.name.clone()).collect::<Vec<_>>());
        let plan = Plan {
            sources: names.into_iter().zip(on.iter().map(|f| f.path.clone())).collect(),
            total_bytes: bytes,
            total_files: files,
            mode: self.mode,
            dest: self.dest.clone(),
            zip: self.zip,
            provider: self.provider,
            bucket: self.s3.bucket.clone(),
        };
        let job = Arc::new(Mutex::new(Job { total_bytes: plan.total_bytes, total_files: plan.total_files, phase: "Copiando".into(), ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (j, s, c) = (job.clone(), stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            let work = || if plan.mode == Mode::Local { run_local(&plan, &j, &s, &c) } else { run_cloud(&plan, &j, &s, &c) };
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|p| {
                Err(format!("Erro interno inesperado: {}", p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default()))
            });
            let mut jj = lk(&j);
            if let Err(e) = res {
                jj.error = Some(e);
            }
            jj.finished = true;
            c.request_repaint();
        });
        self.job = Some((job, stop, Instant::now()));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        // Discover the standard folders once, in the background.
        if self.folders.is_none() && self.loading.is_none() {
            let slot = Arc::new(Mutex::new(None));
            let s = slot.clone();
            std::thread::spawn(move || *lk(&s) = Some(standard_folders()));
            self.loading = Some(slot);
        }
        if let Some(found) = self.loading.as_ref().and_then(|l| lk(l).take()) {
            self.folders = Some(found.into_iter().map(|(n, p)| Folder::new(n, p, false)).collect());
            self.loading = None;
        }
        if let Some(r) = self.conn.as_ref().and_then(|r| lk(r).take()) {
            self.conn_msg = Some(r.map(|()| format!("Conta {} conectada.", self.provider.label())));
            self.conn = None;
        }
        let (bytes, files, scanned) = self.totals();
        if !scanned || self.loading.is_some() || self.conn.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        let busy = self.job.as_ref().is_some_and(|(j, ..)| !lk(j).finished);
        let any = self.folders.iter().flatten().any(|f| f.on);
        let ready_dest = match self.mode {
            Mode::Local => self.dest.is_some(),
            Mode::Cloud => connected(self.provider) && (self.provider != Provider::S3 || !self.s3.bucket.trim().is_empty()),
        };

        let mut go = false;
        let mut cancel = false;
        tema::page_header(ui, "Backup antes de formatar", "Salve seus arquivos em outro disco, pendrive ou na nuvem", |ui| {
            if busy {
                cancel = ui.add(tema::danger("stop", "Cancelar")).clicked();
            } else {
                go = ui.add_enabled(any && ready_dest && scanned && self.conn.is_none(), tema::primary("cloud-upload", "Iniciar backup")).clicked();
            }
        });
        if go {
            self.start(ui.ctx());
        }
        if cancel {
            if let Some((j, s, _)) = &self.job {
                s.store(true, Relaxed);
                let mut j = lk(j);
                j.error = Some("Backup cancelado.".into());
                j.finished = true;
            }
        }

        egui::ScrollArea::vertical().id_salt("backup").show(ui, |ui| {
            self.progress(ui);
            ui.add_enabled_ui(!busy, |ui| {
                ui.columns(2, |c| {
                    let top = egui::Layout::top_down(egui::Align::Min);
                    c[0].with_layout(top, |ui| self.sources_card(ui, bytes, files, scanned));
                    c[1].with_layout(top, |ui| self.dest_card(ui, bytes));
                });
            });
        });
        let _ = p;
    }

    fn sources_card(&mut self, ui: &mut egui::Ui, bytes: u64, files: u64, scanned: bool) {
        let p = tema::c();
        tema::label(ui, "1 · O que salvar");
        tema::card(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(folders) = self.folders.as_mut() else {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().color(p.accent));
                    ui.label(RichText::new("Procurando suas pastas...").color(p.muted));
                });
                return;
            };
            let mut remove = None;
            for (i, f) in folders.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut f.on, "");
                    tema::icon(ui, if f.custom { "folder-plus" } else { "folder" }, p.accent_text, 32.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&f.name).family(tema::semi()));
                            let s = lk(&f.scan);
                            let txt = if s.done { format!("{} · {} arquivos", gb(s.bytes), fmt_n(s.files)) } else { format!("calculando... {}", gb(s.bytes)) };
                            ui.label(RichText::new(txt).size(13.0).color(if s.done { p.accent_text } else { p.muted }));
                        });
                        ui.add(egui::Label::new(RichText::new(f.path.display().to_string()).size(12.0).color(p.muted)).truncate());
                    });
                    if f.custom {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::image(tema::img("close", p.muted, 14.0)).frame(false)).on_hover_text("Remover").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                });
                ui.add_space(4.0);
            }
            if let Some(i) = remove {
                folders.remove(i);
            }
            ui.add_space(4.0);
            if ui.add(tema::ghost("folder-plus", "Adicionar pasta")).clicked() {
                if let Some(d) = rfd::FileDialog::new().set_title("Escolha uma pasta para incluir no backup").pick_folder() {
                    add_folder(folders, d);
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Total selecionado").color(p.muted));
                ui.label(RichText::new(format!("{} · {} arquivos{}", gb(bytes), fmt_n(files), if scanned { "" } else { " (calculando)" })).family(tema::bold()));
            });
        });
    }

    fn dest_card(&mut self, ui: &mut egui::Ui, bytes: u64) {
        let p = tema::c();
        tema::label(ui, "2 · Onde salvar");
        tema::card(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if tema::choice(ui, self.mode == Mode::Local, "Disco ou pendrive") {
                    self.mode = Mode::Local;
                }
                if tema::choice(ui, self.mode == Mode::Cloud, "Nuvem") {
                    self.mode = Mode::Cloud;
                }
            });
            ui.add_space(12.0);
            match self.mode {
                Mode::Local => self.local_ui(ui, bytes),
                Mode::Cloud => self.cloud_ui(ui),
            }
            let _ = p;
        });
    }

    fn local_ui(&mut self, ui: &mut egui::Ui, bytes: u64) {
        let p = tema::c();
        if ui.add(tema::secondary("folder-open", if self.dest.is_some() { "Trocar destino" } else { "Escolher disco ou pasta" })).clicked() {
            if let Some(d) = rfd::FileDialog::new().set_title("Onde salvar o backup (de preferência um disco externo)").pick_folder() {
                self.dest = Some(d);
            }
        }
        if let Some(d) = &self.dest {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(d.display().to_string()).family(tema::semi())).wrap());
            match free_space(d) {
                Some(free) if free >= bytes + (200 << 20) => tema::badge(ui, &format!("{} livres · cabe", gb(free)), p.success),
                Some(free) => tema::badge(ui, &format!("{} livres · não cabe ({} necessários)", gb(free), gb(bytes)), p.danger),
                None => {}
            }
            // Saving on the disk that is about to be formatted would lose the backup.
            #[cfg(windows)]
            if let Ok(sys) = std::env::var("SystemDrive") {
                if d.to_string_lossy().to_uppercase().starts_with(&sys.to_uppercase()) {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new("Atenção: este destino fica no disco do Windows. Se ele for formatado, o backup será apagado junto.").color(p.warning)).wrap());
                }
            }
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Formato").size(13.0).color(p.muted));
        ui.horizontal_wrapped(|ui| {
            if tema::choice(ui, !self.zip, "Pasta (cópia direta)") {
                self.zip = false;
            }
            if tema::choice(ui, self.zip, "Arquivo .zip") {
                self.zip = true;
            }
        });
        ui.add(egui::Label::new(RichText::new(if self.zip { "Um único arquivo compactado. Fotos e vídeos não diminuem; documentos sim." } else { "Os arquivos ficam como estão, prontos para abrir e copiar de volta." }).size(12.5).color(p.muted)).wrap());
    }

    fn cloud_ui(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        // Switching account type mid-login would leave the first login running: locked until it ends.
        let idle = self.conn.is_none();
        ui.add_enabled_ui(idle, |ui| ui.horizontal_wrapped(|ui| {
            for pr in [Provider::OneDrive, Provider::Drive, Provider::S3] {
                if tema::choice(ui, self.provider == pr, pr.label()) && self.provider != pr {
                    self.provider = pr;
                    self.conn_msg = None;
                }
            }
        }));
        ui.add_space(10.0);
        if self.provider == Provider::Drive {
            ui.add_enabled_ui(idle, |ui| {
                egui::CollapsingHeader::new(RichText::new("Avançado · credenciais OAuth próprias").size(13.0).color(p.muted)).id_salt("g-oauth").default_open(!self.s3.gid.is_empty()).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new("Se o Google recusar com \"403 rate_limit_exceeded\", crie um ID do cliente OAuth (tipo \"App para computador\") no Google Cloud Console e cole aqui. Também pode vir das variáveis GOOGLE_DRIVE_CLIENT_ID e GOOGLE_DRIVE_CLIENT_SECRET ou de um arquivo .env. Fica salvo só neste computador.").size(12.5).color(p.muted)).wrap());
                    ui.add_space(6.0);
                    egui::Grid::new("g-oauth-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                        ui.label(RichText::new("Client ID").size(13.0).color(p.muted));
                        ui.add(egui::TextEdit::singleline(&mut self.s3.gid).hint_text("...apps.googleusercontent.com").desired_width(f32::INFINITY));
                        ui.end_row();
                        ui.label(RichText::new("Client secret").size(13.0).color(p.muted));
                        ui.add(egui::TextEdit::singleline(&mut self.s3.gsecret).password(true).desired_width(f32::INFINITY));
                        ui.end_row();
                    });
                });
            });
            ui.add_space(8.0);
        }
        if self.provider == Provider::S3 {
            egui::Grid::new("s3").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                for (label, v, pw) in [("Endereço (endpoint)", &mut self.s3.endpoint, false), ("Região", &mut self.s3.region, false), ("Chave de acesso", &mut self.s3.key, false), ("Chave secreta", &mut self.s3.secret, true), ("Bucket", &mut self.s3.bucket, false)] {
                    ui.label(RichText::new(label).size(13.0).color(p.muted));
                    ui.add(egui::TextEdit::singleline(v).password(pw).desired_width(f32::INFINITY));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
        }
        let is_on = connected(self.provider);
        let connecting = self.conn.is_some();
        ui.horizontal_wrapped(|ui| {
            if is_on {
                tema::badge(ui, &format!("{} conectado", self.provider.label()), p.success);
                if ui.add_enabled(!connecting, tema::ghost("close", "Desconectar")).clicked() {
                    let _ = rclone().args(["config", "delete", self.provider.remote()]).status();
                    self.conn_msg = None;
                }
            } else if connecting {
                ui.add(egui::Spinner::new().color(p.accent));
                ui.label(if self.provider == Provider::S3 { "Testando o acesso..." } else { "Faça o login na janela do navegador que abriu..." });
                if ui.add(tema::ghost("stop", "Cancelar")).clicked() {
                    stop_auth(); // the worker sees it and reports "Conexão cancelada"
                }
            } else {
                let s3_ok = (self.provider != Provider::Drive || self.s3.gid.trim().is_empty() == self.s3.gsecret.trim().is_empty()) && self.provider != Provider::S3 || [&self.s3.endpoint, &self.s3.key, &self.s3.secret, &self.s3.bucket].iter().all(|v| !v.trim().is_empty());
                if ui.add_enabled(s3_ok, tema::primary("cloud-check", &format!("Conectar {}", self.provider.label()))).clicked() {
                    let res = Arc::new(Mutex::new(None));
                    let (r, pr, s3, ctx) = (res.clone(), self.provider, self.s3.clone(), ui.ctx().clone());
                    std::thread::spawn(move || {
                        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| connect(pr, &s3))).unwrap_or(Err("Erro interno ao conectar.".into()));
                        if out.is_ok() && pr == Provider::Drive && !s3.gid.trim().is_empty() {
                            save_google_creds(&s3.gid, &s3.gsecret);
                        }
                        *lk(&r) = Some(out);
                        ctx.request_repaint();
                    });
                    self.conn = Some(res);
                    self.conn_msg = None;
                }
            }
        });
        if let Some(m) = &self.conn_msg {
            ui.add_space(6.0);
            let (t, c) = match m {
                Ok(t) => (t.as_str(), p.success),
                Err(e) => (e.as_str(), p.danger),
            };
            ui.add(egui::Label::new(RichText::new(t).color(c)).wrap());
        }
        ui.add_space(8.0);
        let how = match self.provider {
            Provider::S3 => "Use as chaves de um bucket S3 (AWS, Backblaze B2, Wasabi, Cloudflare R2...). Elas ficam só neste computador.",
            _ => "Usamos o rclone (gratuito, código aberto) para enviar: ao conectar, o login é feito no navegador, sem senha aqui. Envios interrompidos continuam de onde pararam.",
        };
        ui.add(egui::Label::new(RichText::new(how).size(12.5).color(p.muted)).wrap());
    }

    fn progress(&mut self, ui: &mut egui::Ui) {
        let p = tema::c();
        let Some((job, _, t0)) = &self.job else { return };
        let j = lk(job);
        tema::card(true).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !j.finished {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().color(p.accent));
                    ui.label(RichText::new(&j.phase).family(tema::bold()));
                });
                ui.add_space(8.0);
                let frac = if j.total_bytes > 0 { j.done_bytes as f32 / j.total_bytes as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac.min(1.0)).fill(p.accent).corner_radius(6).show_percentage());
                let secs = t0.elapsed().as_secs_f64().max(1.0);
                let speed = j.done_bytes as f64 / secs;
                let eta = if speed > 0.0 { (j.total_bytes.saturating_sub(j.done_bytes)) as f64 / speed } else { 0.0 };
                let hms = |s: f64| format!("{}:{:02}:{:02}", s as u64 / 3600, s as u64 % 3600 / 60, s as u64 % 60);
                ui.label(RichText::new(format!("{} de {} · {} de {} arquivos · {:.1} MB/s · {} decorrido · faltam ~{}", gb(j.done_bytes), gb(j.total_bytes), fmt_n(j.done_files), fmt_n(j.total_files), speed / 1_048_576.0, hms(secs), hms(eta))).size(13.0).color(p.muted));
                ui.add(egui::Label::new(RichText::new(&j.current).monospace().size(12.0).color(p.muted)).truncate());
                return;
            }
            // Summary report.
            ui.horizontal(|ui| {
                match &j.error {
                    Some(e) => {
                        tema::inline(ui, "triangle-warning", p.danger);
                        ui.add(egui::Label::new(RichText::new(e).color(p.danger).family(tema::semi())).wrap());
                    }
                    None => {
                        tema::inline(ui, "circle-check", p.success);
                        ui.label(RichText::new("Backup concluído").size(18.0).family(tema::bold()));
                    }
                }
            });
            ui.add_space(10.0);
            egui::Grid::new("bk-sum").num_columns(2).spacing([20.0, 8.0]).show(ui, |ui| {
                for (k, v) in [
                    ("Arquivos salvos", fmt_n(j.done_files)),
                    ("Tamanho", gb(j.total_bytes)),
                    ("Destino", if j.dest.is_empty() { "-".into() } else { j.dest.clone() }),
                    ("Não copiados", fmt_n(j.skipped.len() as u64)),
                ] {
                    ui.label(RichText::new(k).color(p.muted));
                    ui.add(egui::Label::new(RichText::new(v).family(tema::semi())).wrap());
                    ui.end_row();
                }
            });
            if j.error.is_none() {
                ui.add_space(8.0);
                let msg = if j.skipped.is_empty() { ("Todos os arquivos foram salvos. Pode formatar com segurança.", p.success) } else { ("Alguns arquivos não foram copiados (lista abaixo). Confira antes de formatar.", p.warning) };
                ui.add(egui::Label::new(RichText::new(msg.0).color(msg.1)).wrap());
            }
            if let Some(r) = &j.report {
                ui.add_space(8.0);
                if ui.add(tema::secondary("clipboard-list", "Abrir relatório")).clicked() {
                    super::usb::open_url(&r.display().to_string());
                }
            }
            if !j.skipped.is_empty() {
                ui.add_space(8.0);
                egui::CollapsingHeader::new(RichText::new(format!("Arquivos não copiados ({})", j.skipped.len())).color(p.warning)).id_salt("bk-skip").show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                        for (f, why) in j.skipped.iter().take(500) {
                            ui.label(RichText::new(format!("{f} — {why}")).monospace().size(12.0).color(p.muted));
                        }
                        if j.skipped.len() > 500 {
                            ui.label(RichText::new("... lista completa no relatório").color(p.muted));
                        }
                    });
                });
            }
        });
        ui.add_space(16.0);
    }
}

#[test]
fn backup_mirror_and_zip_skip_unreadable() {
    let root = std::env::temp_dir().join(format!("jl2-bk-{}", std::process::id()));
    let src = root.join("src");
    let dst = root.join("dst");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    std::fs::write(src.join("sub/b.bin"), vec![7u8; CHUNK + 10]).unwrap();
    for zip in [false, true] {
        let plan = Plan { sources: vec![("Docs".into(), src.clone())], total_bytes: (CHUNK + 15) as u64, total_files: 2, mode: Mode::Local, dest: Some(dst.clone()), zip, provider: Provider::OneDrive, bucket: String::new() };
        let job = Arc::new(Mutex::new(Job { total_bytes: plan.total_bytes, ..Default::default() }));
        run_local(&plan, &job, &AtomicBool::new(false), &egui::Context::default()).unwrap();
        let j = lk(&job);
        assert_eq!(j.done_files, 2, "zip={zip}");
        assert_eq!(j.done_bytes, plan.total_bytes);
        assert!(j.report.as_ref().unwrap().exists());
        if zip {
            let z = zip::ZipArchive::new(std::fs::File::open(&j.dest).unwrap()).unwrap();
            assert_eq!(z.len(), 2);
        } else {
            assert_eq!(std::fs::read(Path::new(&j.dest).join("Docs/sub/b.bin")).unwrap().len(), CHUNK + 10);
        }
    }
    // The destination inside a source is refused (it would copy itself forever).
    let plan = Plan { sources: vec![("Src".into(), root.clone())], total_bytes: 0, total_files: 0, mode: Mode::Local, dest: Some(dst.clone()), zip: false, provider: Provider::OneDrive, bucket: String::new() };
    assert!(run_local(&plan, &Arc::new(Mutex::new(Job::default())), &AtomicBool::new(false), &egui::Context::default()).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

/// Runs a local backup of `folders` the way the "Iniciar backup" button does.
#[cfg(test)]
fn run_backup(folders: Vec<Folder>, dest: &Path, zip: bool) -> Job {
    std::fs::create_dir_all(dest).unwrap();
    let mut b = Backup::default();
    (b.folders, b.dest, b.zip) = (Some(folders), Some(dest.to_path_buf()), zip);
    b.start(&egui::Context::default());
    let job = b.job.as_ref().unwrap().0.clone();
    let t0 = Instant::now();
    while !lk(&job).finished {
        assert!(t0.elapsed() < Duration::from_secs(30), "backup did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::mem::take(&mut *lk(&job))
}

/// A link to a folder: a symlink here, a junction on Windows (needs no administrator rights).
#[cfg(test)]
fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).status().unwrap().success());
}

#[test]
fn same_named_sources_keep_both_contents() {
    let root = std::env::temp_dir().join(format!("jl2-bk-same-{}", std::process::id()));
    let (a, b) = (root.join("d/Fotos"), root.join("e/Fotos"));
    for (dir, text) in [(&a, "from d"), (&b, "from e")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("1.txt"), text).unwrap();
    }
    for zip in [false, true] {
        let folders = [&a, &b].map(|p| Folder::new("Fotos".into(), p.clone(), true)).into();
        let j = run_backup(folders, &root.join(format!("dst-{zip}")), zip);
        assert_eq!((j.error, j.skipped, j.done_files), (None, vec![], 2), "zip={zip}");
        for (name, text) in [("Fotos/1.txt", "from d"), ("Fotos (2)/1.txt", "from e")] {
            let mut got = String::new();
            if zip {
                let mut z = zip::ZipArchive::new(std::fs::File::open(&j.dest).unwrap()).unwrap();
                z.by_name(name).unwrap().read_to_string(&mut got).unwrap();
            } else {
                got = std::fs::read_to_string(Path::new(&j.dest).join(name)).unwrap();
            }
            assert_eq!(got, text, "zip={zip}");
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn skipped_links_are_reported_unless_already_in_the_backup() {
    let root = std::env::temp_dir().join(format!("jl2-bk-link-{}", std::process::id()));
    let (docs, pics, out) = (root.join("Documents"), root.join("Pictures"), root.join("outside"));
    for d in [&docs, &pics.join("2024"), &out] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("x.txt"), "x").unwrap();
    }
    link_dir(&out, &docs.join("to-outside"));
    link_dir(&pics, &docs.join("My Pictures")); // like Windows' own hidden junctions in Documents
    link_dir(&pics.join("2024"), &docs.join("to-2024"));
    let gone = root.join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    link_dir(&gone, &docs.join("broken"));
    std::fs::remove_dir(&gone).unwrap();
    let mut want = vec![docs.join("to-outside"), docs.join("broken")];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(out.join("x.txt"), docs.join("file-outside")).unwrap();
        std::os::unix::fs::symlink(docs.join("x.txt"), docs.join("file-inside")).unwrap();
        want.push(docs.join("file-outside"));
    }
    want.sort();
    for zip in [false, true] {
        let folders = vec![Folder::new("Documentos".into(), docs.clone(), false), Folder::new("Imagens".into(), pics.clone(), false)];
        let j = run_backup(folders, &root.join(format!("dst-{zip}")), zip);
        let mut got: Vec<PathBuf> = j.skipped.iter().map(|(p, _)| p.into()).collect();
        got.sort();
        assert_eq!((j.error, got, j.done_files), (None, want.clone(), 2), "zip={zip}");
    }
    // A folder left out of the backup doesn't count as saved.
    let mut pictures = Folder::new("Imagens".into(), pics.clone(), false);
    pictures.on = false;
    let j = run_backup(vec![Folder::new("Documentos".into(), docs.clone(), false), pictures], &root.join("dst-off"), false);
    assert!(j.skipped.iter().any(|(p, _)| Path::new(p) == docs.join("My Pictures")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn destination_names_are_unique() {
    let u = |n: &[&str]| unique_names(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(u(&["Fotos", "Docs", "Fotos", "Fotos"]), ["Fotos", "Docs", "Fotos (2)", "Fotos (3)"]);
    // A source really called "Fotos (2)" keeps its name, wherever it is in the list.
    assert_eq!(u(&["Fotos", "Fotos", "Fotos (2)"]), ["Fotos", "Fotos (3)", "Fotos (2)"]);
    assert_eq!(u(&["Fotos (2)", "Fotos", "Fotos"]), ["Fotos (2)", "Fotos", "Fotos (3)"]);
    // Windows doesn't tell upper from lower case.
    assert_eq!(u(&["Vídeos", "VÍDEOS", "vídeos (2)"]), ["Vídeos", "VÍDEOS (3)", "vídeos (2)"]);
}

#[test]
fn adding_a_listed_folder_does_not_repeat_it() {
    let root = std::env::temp_dir().join(format!("jl2-bk-add-{}", std::process::id()));
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    let mut f = vec![Folder::new("Documentos".into(), root.join("a"), false)];
    f[0].on = false;
    add_folder(&mut f, root.join("b/../a"));
    assert_eq!(f.len(), 1);
    assert!(f[0].on, "picking an unticked folder must select it");
    add_folder(&mut f, root.join("b"));
    assert_eq!(f.len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stale_auth_process_is_killed_and_port_check_works() {
    // A held port is seen as busy; once released it's free again.
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    assert!(std::net::TcpListener::bind(l.local_addr().unwrap()).is_err());
    drop(l);
    // stop_auth kills and reaps whatever sign-in process is tracked.
    *lk(&AUTH) = Some(Command::new("sleep").arg("30").spawn().unwrap());
    stop_auth();
    assert!(lk(&AUTH).is_none());
    assert!(AUTH_CANCEL.load(Relaxed));
}
