//! Installs what reads the processor's temperature: the LibreHardwareMonitor library (open source, MPL-2.0) and PawnIO, the
//! signed driver it reads the processor through. The program does it itself: as a hidden PowerShell with an encoded script,
//! Microsoft Defender blocked it, because that is how the "ClickFix" scams download and run things.
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

/// Only the exact files we tested: what comes from here runs as administrator.
struct Package {
    url: &'static str,
    sha256: &'static str,
}

/// This package is the .NET Framework one, which loads in Windows PowerShell.
const LIBRARY: Package = Package {
    url: "https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/releases/download/v0.9.6/LibreHardwareMonitor.zip",
    sha256: "086d9f1b5a99e643edc2cfaaac16051685b551e4c5ac0b32a57c58c0e529c001",
};
/// Never the 2.1.0 that comes inside LibreHardwareMonitor 0.9.6: it gives a blue screen at every start of Windows 10 1809 to 1909.
const DRIVER: Package = Package {
    url: "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe",
    sha256: "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032",
};
const DRIVER_VERSION: [u32; 3] = [2, 2, 0];
const DLL: &str = "LibreHardwareMonitorLib.dll";

impl Package {
    fn name(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(self.url)
    }

    fn verify(&self, bytes: &[u8]) -> Result<(), String> {
        if super::usb::sha256_hex(Sha256::new_with_prefix(bytes)) == self.sha256 {
            Ok(())
        } else {
            Err(format!("o arquivo {} veio diferente do original e não foi usado. Tente de novo em outra rede.", self.name()))
        }
    }

    fn download(&self) -> Result<Vec<u8>, String> {
        let failed = |e: String| format!("falha ao baixar {}: {e}", self.name());
        let mut answer = super::usb::agent().get(self.url).config().timeout_global(Some(Duration::from_secs(600))).build().call().map_err(|e| failed(e.to_string()))?;
        let mut bytes = Vec::new(); // a few MB
        answer.body_mut().with_config().limit(50 << 20).reader().read_to_end(&mut bytes).map_err(|e| failed(e.to_string()))?;
        self.verify(&bytes)?;
        Ok(bytes)
    }
}

/// What went wrong, in words the person can act on.
fn explain(what: &str, e: &io::Error) -> String {
    match e.raw_os_error() {
        // ERROR_VIRUS_INFECTED and ERROR_VIRUS_DELETED
        Some(225 | 226) if cfg!(any(windows, test)) => format!("{what}: o antivírus bloqueou o arquivo. O motivo está em Segurança do Windows > Histórico de proteção."),
        _ if e.kind() == io::ErrorKind::PermissionDenied => format!("{what}: sem permissão. Abra o programa como administrador e veja se o antivírus não bloqueou."),
        _ => format!("{what}: {e}"),
    }
}

/// The library is 64-bit; the driver doesn't open before Windows 10 1809 (build 17763).
fn supported(bits64: bool, build: u32) -> Result<(), String> {
    if bits64 && build >= 17763 { Ok(()) } else { Err("ele precisa do Windows 10 (versão 1809) ou mais novo, de 64 bits.".into()) }
}

fn needs_driver(installed: Option<&str>) -> bool {
    let version: Option<Vec<u32>> = installed.and_then(|v| v.trim().split('.').map(|n| n.parse().ok()).collect());
    version.is_none_or(|v| v.as_slice() < &DRIVER_VERSION[..])
}

/// The folder of the library inside the package, whole, goes to `to`, a folder that doesn't exist yet.
fn unpack(package: &[u8], to: &Path) -> Result<(), String> {
    let bad = |e: String| format!("o pacote do leitor não abriu: {e}");
    let mut zip = zip::ZipArchive::new(io::Cursor::new(package)).map_err(|e| bad(e.to_string()))?;
    let mut root = None;
    // `enclosed_name` leaves out paths that would end up outside the folder.
    let mut files = vec![];
    for i in 0..zip.len() {
        let f = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
        let Some(path) = f.enclosed_name() else { continue };
        if path.file_name().is_some_and(|n| n == DLL) && root.is_none() {
            root = path.parent().map(Path::to_path_buf);
        }
        if f.is_file() {
            files.push((i, path));
        }
    }
    let root = root.ok_or("o pacote baixado não contém a biblioteca de sensores.")?;
    for (i, path) in files {
        let Ok(inside) = path.strip_prefix(&root) else { continue };
        let target = to.join(inside);
        let saved = std::fs::create_dir_all(target.parent().unwrap_or(to))
            .and_then(|_| std::fs::File::create(&target))
            .and_then(|mut out| io::copy(&mut zip.by_index(i).map_err(io::Error::other)?, &mut out));
        saved.map_err(|e| explain("não foi possível gravar o leitor", &e))?;
    }
    Ok(())
}

/// `new` takes the place of `dest`. Never mixes the files of two versions: the old folder goes away whole, or stays whole when
/// one of its files is in use.
fn replace(new: &Path, dest: &Path) -> Result<(), String> {
    let old = dest.with_extension("velho");
    let in_use = |_| "o leitor antigo está em uso. Reinicie o computador e tente de novo.".to_string();
    if old.exists() {
        std::fs::remove_dir_all(&old).map_err(in_use)?;
    }
    if dest.exists() {
        std::fs::rename(dest, &old).map_err(in_use)?;
    }
    let moved = std::fs::create_dir_all(dest.parent().unwrap_or(dest)).and_then(|_| std::fs::rename(new, dest));
    if let Err(e) = moved {
        if old.exists() {
            let _ = std::fs::rename(&old, dest);
        }
        return Err(explain("não foi possível gravar o leitor", &e));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// What the driver's installer answered: whether Windows has to restart.
fn driver_answer(code: Option<i32>) -> Result<bool, String> {
    match code {
        Some(0) => Ok(false),
        Some(3010) => Ok(true),
        Some(1072) => Err("uma versão antiga do driver PawnIO está em uso. Feche outros programas de temperatura, reinicie o computador e tente de novo.".into()),
        Some(c) => Err(format!("o driver PawnIO não foi instalado (erro {c}).")),
        None => Err("o driver PawnIO não foi instalado.".into()),
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;
    use windows_sys::Win32::Security::WinTrust::*;
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        s.encode_wide().chain([0]).collect()
    }

    /// A text of the registry, for the whole computer.
    pub fn registry(key: &str, name: &str) -> Option<String> {
        let (key, name) = (wide(key.as_ref()), wide(name.as_ref()));
        let mut text = [0u16; 128];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: both names end in zero, and `size` is the size of `text` in bytes; all outlive the call.
        let error = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), text.as_mut_ptr().cast(), &mut size) };
        let len = text.iter().position(|c| *c == 0)?;
        (error == 0).then(|| String::from_utf16_lossy(&text[..len]))
    }

    /// Whether Windows trusts the signature inside this file.
    pub fn signed(file: &Path) -> Result<(), i32> {
        let path = wide(file.as_os_str());
        let mut info = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: path.as_ptr(), ..Default::default() };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
            dwStateAction: WTD_STATEACTION_VERIFY,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: the structures have their sizes, and they, the path and the action outlive both calls. No window: -1.
        unsafe {
            let error = WinVerifyTrust(-1isize as _, &mut action, (&raw mut data).cast());
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(-1isize as _, &mut action, (&raw mut data).cast());
            if error == 0 { Ok(()) } else { Err(error) }
        }
    }

    /// Erased when it goes out of use.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run_driver(setup: &Path) -> Result<bool, String> {
        let failed = |e: io::Error| explain("o driver PawnIO não foi instalado", &e);
        let mut child = std::process::Command::new(setup).args(["-install", "-silent"]).spawn().map_err(failed)?;
        let start = Instant::now();
        // Never killed: a driver installed by half is worse than waiting.
        while start.elapsed() < Duration::from_secs(180) {
            if let Some(status) = child.try_wait().map_err(failed)? {
                return driver_answer(status.code());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("o driver PawnIO está demorando demais para instalar. Reinicie o computador e tente de novo.".into())
    }

    /// Whether Windows has to restart. That it reads the processor, teste.rs finds out: with temperatura.ps1, in a new process.
    pub fn install() -> Result<bool, String> {
        let build = registry(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").and_then(|b| b.parse().ok()).unwrap_or(0);
        supported(cfg!(target_pointer_width = "64"), build)?;

        // In Program Files, where only administrators can write: nothing can swap a file between the check and its use.
        let programs = PathBuf::from(std::env::var_os("ProgramFiles").ok_or("o Windows não informou a pasta Arquivos de Programas.")?);
        let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let tmp = programs.join(format!("FichaTecnica-{id:x}"));
        std::fs::create_dir(&tmp).map_err(|e| explain("não foi possível criar uma pasta em Arquivos de Programas", &e))?;
        let tmp = Folder(tmp);

        let new = tmp.0.join("sensores");
        unpack(&LIBRARY.download()?, &new)?;

        let installed = registry(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO", "DisplayVersion");
        let setup = if needs_driver(installed.as_deref()) {
            let setup = tmp.0.join(DRIVER.name());
            std::fs::write(&setup, DRIVER.download()?).map_err(|e| explain("não foi possível gravar o driver PawnIO", &e))?;
            signed(&setup).map_err(|e| format!("o Windows não aceitou a assinatura do driver PawnIO (erro {e:#x})."))?;
            Some(setup)
        } else {
            None
        };

        replace(&new, &programs.join("FichaTecnica").join("sensores"))?;
        // Where it used to be: any program of the person could change it. This way of deleting doesn't follow links.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let _ = std::fs::remove_dir_all(PathBuf::from(local).join("FichaTecnica").join("sensores"));
        }
        setup.map_or(Ok(false), |s| run_driver(&s))
    }
}

#[cfg(windows)]
pub fn install() -> Result<bool, String> {
    system::install().map_err(|e| format!("Não foi possível instalar o leitor: {e}"))
}

#[cfg(test)]
fn folder(what: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("jl2-sensor-{what}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Fixed versions with their hashes (GitHub API): anything else is refused.
#[test]
fn only_the_exact_files_are_used() {
    let abc = Package { url: "https://example.com/a/abc.zip", sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" };
    assert_eq!(abc.verify(b"abc"), Ok(()));
    assert!(abc.verify(b"abd").unwrap_err().starts_with("o arquivo abc.zip veio diferente") && abc.verify(b"").is_err());
    for (p, version) in [(LIBRARY, "/v0.9.6/"), (DRIVER, "/2.2.0/")] {
        assert!(p.url.starts_with("https://github.com/") && p.url.contains(version) && !p.url.contains("latest"), "{}", p.url);
        assert!(p.sha256.len() == 64 && p.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{}", p.sha256);
    }
}

#[test]
fn the_right_windows_and_the_right_driver() {
    assert!(supported(true, 17763).is_ok() && supported(true, 26100).is_ok());
    assert!(supported(true, 17762).is_err() && supported(true, 0).is_err() && supported(false, 26100).is_err());
    for old in [None, Some(""), Some("2.1.0"), Some("2.1.9.9"), Some("1.10.0"), Some("x")] {
        assert!(needs_driver(old), "{old:?}");
    }
    for good in ["2.2.0", "2.2.0.0", "2.2.1", "2.10.0", "3.0.0"] {
        assert!(!needs_driver(Some(good)), "{good}");
    }
    assert_eq!((driver_answer(Some(0)), driver_answer(Some(3010))), (Ok(false), Ok(true)));
    assert!(driver_answer(Some(1072)).unwrap_err().contains("em uso") && driver_answer(Some(5)).unwrap_err().contains("erro 5") && driver_answer(None).is_err());
}

/// Regression: blocked by the antivirus, the installer only said "sem resposta".
#[test]
fn the_antivirus_is_named() {
    let said = |code| explain("não foi possível gravar", &io::Error::from_raw_os_error(code));
    assert!(said(225).contains("antivírus bloqueou") && said(226).contains("Histórico de proteção"));
    assert!(explain("x", &io::ErrorKind::PermissionDenied.into()).contains("administrador"));
    assert_eq!(explain("x", &io::Error::other("cheio")), "x: cheio");
}

#[test]
fn only_the_folder_of_the_library_is_unpacked() {
    use std::io::Write;
    let package = |names: &[&str]| {
        let mut z = zip::ZipWriter::new(io::Cursor::new(vec![]));
        for n in names {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(n.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    };
    let dir = folder("pacote");
    for (n, root) in ["", "net472/"].into_iter().enumerate() {
        let to = dir.join(n.to_string());
        let (dll, sub) = (format!("{root}{DLL}"), format!("{root}pt/recurso.dll"));
        unpack(&package(&[&sub, "outra/leia.txt", &dll]), &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join(DLL)).unwrap(), dll);
        assert_eq!(std::fs::read_to_string(to.join("pt").join("recurso.dll")).unwrap(), sub);
        assert_eq!(to.join("outra").exists(), root.is_empty());
    }
    assert!(unpack(&package(&["leia.txt"]), &dir.join("x")).unwrap_err().contains("não contém a biblioteca"));
    assert!(unpack(b"isto nao e um zip", &dir.join("y")).unwrap_err().contains("não abriu"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The files of two versions never mix, and a reader in use stays whole.
#[test]
fn the_old_reader_goes_away_whole_or_stays_whole() {
    let dir = folder("troca");
    let dest = dir.join("FichaTecnica").join("sensores");
    let version = |name: &str| {
        let new = dir.join("novo");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join(name), name).unwrap();
        new
    };
    let there = || {
        let mut names: Vec<_> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };
    replace(&version("a.dll"), &dest).unwrap();
    assert_eq!(there(), ["a.dll"]);
    // What an interrupted exchange left behind doesn't get in the way.
    std::fs::create_dir_all(dest.with_extension("velho")).unwrap();
    replace(&version("b.dll"), &dest).unwrap();
    assert_eq!(there(), ["b.dll"]);
    assert!(!dest.with_extension("velho").exists());
    // The new one is missing: the old one comes back.
    assert!(replace(&dir.join("nao-existe"), &dest).is_err());
    assert_eq!(there(), ["b.dll"]);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(dest.join("b.dll")).unwrap();
        assert!(replace(&version("c.dll"), &dest).unwrap_err().contains("em uso"));
        assert_eq!(there(), ["b.dll"]);
        drop(open);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Where the reader looks for it, and nothing any program of the person could write to.
#[test]
fn the_library_is_where_only_administrators_write() {
    let reader = include_str!("temperatura.ps1");
    assert!(reader.contains(&format!("$dll = Join-Path $env:ProgramFiles 'FichaTecnica\\sensores\\{DLL}'")));
    assert!(!["LOCALAPPDATA", "$env:APPDATA", "$env:TEMP", "$env:TMP"].iter().any(|v| reader.contains(v)));
}

/// Regression: Microsoft Defender blocks a hidden PowerShell that downloads and runs things, even ours.
#[test]
fn no_script_downloads_or_runs_programs() {
    for s in [include_str!("coletar.ps1"), include_str!("saude.ps1"), include_str!("temperatura.ps1"), include_str!("usb_gravar.ps1"), include_str!("usb_listar.ps1")] {
        for no in ["Invoke-WebRequest", "Net.WebClient", "Start-BitsTransfer", "Start-Process", "Invoke-Expression"] {
            assert!(!s.contains(no), "{no}");
        }
    }
}

#[cfg(windows)]
#[test]
fn the_registry_and_the_signatures_are_read() {
    let build = system::registry(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").unwrap();
    assert!(build.parse::<u32>().unwrap() >= 7600, "{build}");
    assert_eq!(system::registry(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "NaoExiste"), None);
    // This program has no signature.
    assert!(system::signed(&std::env::current_exe().unwrap()).is_err());
}

/// The real files, from the internet: `cargo test -- --ignored`. Installs nothing.
#[cfg(windows)]
#[test]
#[ignore = "baixa 10 MB da internet"]
fn the_real_files_are_accepted() {
    let dir = folder("real");
    unpack(&LIBRARY.download().unwrap(), &dir.join("sensores")).unwrap();
    assert!(dir.join("sensores").join(DLL).exists());
    let setup = dir.join(DRIVER.name());
    let mut bytes = DRIVER.download().unwrap();
    std::fs::write(&setup, &bytes).unwrap();
    assert_eq!(system::signed(&setup), Ok(()));
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&setup, &bytes).unwrap();
    assert!(DRIVER.verify(&bytes).is_err() && system::signed(&setup).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
