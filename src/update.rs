//! Update check: on launch, ask GitHub for the latest Develop release; when it is newer than
//! this build, offer to download its installer and install it.
//!
//! - Windows: the setup .exe is downloaded and started, and Develop closes so the installer
//!   can replace it.
//! - macOS: the .dmg (or the small package) is downloaded and the new Develop.app takes this one's
//!   place while Develop still runs, so that what goes wrong is said in the dialog. Then this one
//!   quits and the new version starts.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use eframe::egui;

use crate::theme;

/// Where releases are published.
pub const REPOSITORY: &str = "miguelolfindo/develop";

/// This build's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The version to compare against: this build's, unless DEVELOP_PRETEND_VERSION is set (for
/// trying the update dialog).
pub fn current() -> String {
    std::env::var("DEVELOP_PRETEND_VERSION").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| CURRENT.to_owned())
}

#[derive(Clone, Debug)]
pub struct Release {
    /// "0.2.2"
    pub version: String,
    /// The release notes (Markdown).
    pub notes: String,
    /// The installer for this system.
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    /// The small update (everything but the AI models, which this computer has already).
    pub small: bool,
}

/// Download progress, sent from the download thread.
pub enum Progress {
    /// Fraction done, 0..1 (or negative when the size is unknown).
    Downloading(f32),
    /// Downloaded; being put in place.
    Installing,
    Ready(PathBuf),
    Failed(String),
}

/// "v0.2.10" -> [0, 2, 10]
fn parse_version(text: &str) -> Vec<u32> {
    text.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse::<u32>().ok()).collect()
}

/// True when `candidate` is a later version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, b) = (parse_version(candidate), parse_version(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// The installer for this system among a release's files.
fn pick_asset(name: &str) -> bool {
    let name = name.to_lowercase();
    if cfg!(windows) {
        name.ends_with("-setup.exe") && name.contains("x64")
    } else if cfg!(target_os = "macos") {
        name.ends_with(".dmg") && (name.contains("aarch64") || name.contains("arm64"))
    } else {
        false
    }
}

/// The small update package for this system: everything but the AI models.
fn pick_small(name: &str) -> bool {
    let name = name.to_lowercase();
    if cfg!(windows) {
        name.ends_with("-update.zip") && name.contains("x64")
    } else if cfg!(target_os = "macos") {
        name.ends_with("-update.zip") && (name.contains("aarch64") || name.contains("arm64"))
    } else {
        false
    }
}

/// The installed models folder that a small update keeps: `models` beside develop.exe, or the
/// app's `Contents/Resources/models` on a Mac.
fn kept_models() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    if cfg!(target_os = "macos") {
        Some(dir.parent()?.join("Resources").join("models"))
    } else {
        Some(dir.join("models"))
    }
}

/// Whether this computer has the AI model files a release lists (`models.tsv`: name and size
/// per line), so the small update (without them) is enough.
pub fn models_match(list: &str) -> bool {
    let mut any = false;
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let Some((name, size)) = line.trim().split_once('\t') else { return false };
        let have = kept_models().and_then(|d| std::fs::metadata(d.join(name)).ok()).map(|m| m.len());
        if have != size.trim().parse::<u64>().ok() {
            return false;
        }
        any = true;
    }
    any
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into()
}

/// Ask GitHub for the latest release. `Ok(None)` when this build is up to date.
pub fn check() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let mut response = agent()
        .get(&url)
        .header("User-Agent", &format!("Develop/{CURRENT}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    let text = response.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let tag = json["tag_name"].as_str().unwrap_or_default();
    if tag.is_empty() || !is_newer(tag, &current()) || json["draft"].as_bool() == Some(true) || json["prerelease"].as_bool() == Some(true) {
        return Ok(None);
    }
    let asset = json["assets"].as_array().and_then(|assets| assets.iter().find(|a| a["name"].as_str().is_some_and(pick_asset)));
    // Only offer an update that can be installed with one click: while a release is still
    // being built (or has no installer for this system) say nothing and check next time.
    if asset.and_then(|a| a["browser_download_url"].as_str()).map_or(true, str::is_empty) {
        return Ok(None);
    }
    let mut release = Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        notes: json["body"].as_str().unwrap_or_default().replace("\r\n", "\n"),
        asset_name: asset.and_then(|a| a["name"].as_str()).unwrap_or_default().to_owned(),
        asset_url: asset.and_then(|a| a["browser_download_url"].as_str()).unwrap_or_default().to_owned(),
        asset_size: asset.and_then(|a| a["size"].as_u64()).unwrap_or(0),
        small: false,
    };
    // When this computer already has the AI models the release uses (they rarely change), the
    // small package is enough: a fraction of the download.
    let assets = json["assets"].as_array().cloned().unwrap_or_default();
    let small = assets.iter().find(|a| a["name"].as_str().is_some_and(pick_small));
    let list = assets.iter().find(|a| a["name"].as_str() == Some("models.tsv")).and_then(|a| a["browser_download_url"].as_str());
    if let (Some(small), Some(list)) = (small, list) {
        let text = agent().get(list).header("User-Agent", &format!("Develop/{CURRENT}")).call().ok().and_then(|mut r| r.body_mut().read_to_string().ok());
        if text.is_some_and(|t| models_match(&t)) {
            release.asset_name = small["name"].as_str().unwrap_or_default().to_owned();
            release.asset_url = small["browser_download_url"].as_str().unwrap_or_default().to_owned();
            release.asset_size = small["size"].as_u64().unwrap_or(0);
            release.small = true;
        }
    }
    Ok(Some(release))
}

/// Download the release's installer into a temporary folder, reporting progress, and on a Mac put
/// the new version in place.
pub fn download(release: &Release, progress: &Sender<Progress>) {
    let result = (|| -> Result<PathBuf, String> {
        let dir = std::env::temp_dir().join("develop-update");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(&release.asset_name);
        let response = ureq::get(&release.asset_url)
            .header("User-Agent", &format!("Develop/{CURRENT}"))
            .call()
            .map_err(|e| format!("Download failed: {e}"))?;
        let total = response.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(release.asset_size);
        let mut reader = response.into_body().into_reader();
        let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        let mut buffer = vec![0u8; 1 << 16];
        let (mut done, mut last) = (0u64, 0u64);
        loop {
            let n = reader.read(&mut buffer).map_err(|e| format!("Download failed: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            if done - last > (1 << 20) {
                last = done;
                let _ = progress.send(Progress::Downloading(if total > 0 { done as f32 / total as f32 } else { -1.0 }));
            }
        }
        file.flush().map_err(|e| e.to_string())?;
        if total > 0 && done != total {
            return Err(format!("Download incomplete ({done} of {total} bytes)"));
        }
        drop(file);
        let _ = progress.send(Progress::Installing);
        put_in_place(&path)?;
        Ok(path)
    })();
    let _ = progress.send(match result {
        Ok(path) => Progress::Ready(path),
        Err(e) => Progress::Failed(e),
    });
}

/// Start installing the downloaded file. On success the caller closes Develop.
pub fn install(installer: &Path) -> Result<(), String> {
    if installer.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        return install_small(installer);
    }
    #[cfg(windows)]
    {
        // Start the installer once this copy has quit, so it does not find Develop still
        // running and ask to close it. (A hidden PowerShell waits for this process.)
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let path = installer.display().to_string().replace('\'', "''");
        let script = format!("Wait-Process -Id {} -ErrorAction SilentlyContinue; Start-Process -FilePath '{path}'", std::process::id());
        let waited = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        if waited.is_err() {
            // No PowerShell: start it straight away (it may ask to close Develop).
            std::process::Command::new(installer).spawn().map_err(|e| format!("Could not start the installer: {e}"))?;
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        restart()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = installer;
        Err("Automatic updates are not available on this system".into())
    }
}

/// Install the small update package once this copy has quit: its files replace the program's,
/// the AI models (not in it) stay; then the new version starts.
fn install_small(package: &Path) -> Result<(), String> {
    // "develop_0.5.0_x64-update.zip" -> "0.5.0" (for Windows' list of installed apps).
    let version = package.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('_').nth(1)).unwrap_or("").to_owned();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("Could not find where Develop is installed")?.to_path_buf();
        if !can_write(&dir) {
            return shared::install_small(package, &version, &exe, &dir);
        }
        let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
        let staging = std::env::temp_dir().join("develop-update-files");
        let script = format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; \
             Remove-Item -LiteralPath {staging} -Recurse -Force -ErrorAction SilentlyContinue; \
             Expand-Archive -LiteralPath {zip} -DestinationPath {staging} -Force; \
             Copy-Item -Path (Join-Path {staging} '*') -Destination {dir} -Recurse -Force; \
             Get-ChildItem 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall' -ErrorAction SilentlyContinue | \
               Where-Object {{ $p = Get-ItemProperty $_.PSPath; $p.DisplayName -eq 'Develop' -and ([string]$p.UninstallString).Trim('\"').StartsWith({dir_text}) }} | \
               ForEach-Object {{ if ('{version}') {{ Set-ItemProperty $_.PSPath -Name DisplayVersion -Value '{version}' }} }}; \
             Remove-Item -LiteralPath {staging} -Recurse -Force -ErrorAction SilentlyContinue; \
             Start-Process -FilePath {exe}",
            pid = std::process::id(),
            staging = q(&staging),
            zip = q(package),
            dir = q(&dir),
            dir_text = q(&dir),
            exe = q(&exe),
            version = version.replace('\'', ""),
        );
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Could not start the update: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let _ = version;
        restart()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (package, version);
        Err("Automatic updates are not available on this system".into())
    }
}

/// Whether this account may change what is in `dir`. A copy for everyone on the computer is in a
/// folder that only an administrator may change.
fn can_write(dir: &Path) -> bool {
    let probe = dir.join(format!(".develop-{}.tmp", std::process::id()));
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Whether updating this copy needs an administrator (for the dialog).
pub fn needs_administrator() -> bool {
    static NEEDS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NEEDS.get_or_init(|| cfg!(windows) && std::env::current_exe().ok().and_then(|e| Some(!can_write(e.parent()?))).unwrap_or(false))
}

/// The small update of a copy that is there for everyone: an administrator's PowerShell puts the
/// files in place, and Develop is started again as the person who had it open.
#[cfg(windows)]
mod shared {
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};

    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::System::Threading::GetProcessId;
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

    fn quoted(p: &Path) -> String {
        format!("'{}'", p.display().to_string().replace('\'', "''"))
    }

    fn powershell() -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
    }

    /// What the administrator's PowerShell does. The download is in a folder that other programs of
    /// this account can write to: so it is first copied to where only an administrator can, and used
    /// only when it is still the one that was downloaded (`sha256`).
    pub fn script(package: &Path, sha256: &str, version: &str, dir: &Path, wait_for: u32) -> String {
        format!(
            "$ErrorActionPreference = 'Stop'; $dir = {dir}; $work = Join-Path $dir '.update'; \
             try {{ \
             if (Test-Path -LiteralPath $work) {{ Remove-Item -LiteralPath $work -Recurse -Force }}; \
             $null = New-Item -ItemType Directory -Path $work; $zip = Join-Path $work 'package.zip'; $new = Join-Path $work 'new'; \
             Copy-Item -LiteralPath {package} -Destination $zip; \
             if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne '{sha256}') {{ exit 2 }}; \
             Expand-Archive -LiteralPath $zip -DestinationPath $new; \
             if (-not (Test-Path -LiteralPath (Join-Path $new 'develop.exe'))) {{ exit 3 }}; \
             Wait-Process -Id {wait_for} -Timeout 60 -ErrorAction SilentlyContinue; \
             $own = {{ Get-Process develop, develop-server -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -and (Split-Path $_.Path) -eq $dir }} }}; \
             & $own | Stop-Process -Force -ErrorAction SilentlyContinue; \
             for ($i = 0; $i -lt 40 -and (& $own); $i++) {{ Start-Sleep -Milliseconds 250 }}; \
             Copy-Item -Path (Join-Path $new '*') -Destination $dir -Recurse -Force; \
             $key = 'HKLM:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Develop'; \
             if (([string](Get-ItemProperty $key -ErrorAction SilentlyContinue).UninstallString).Trim('\"').StartsWith($dir + '\\', 'OrdinalIgnoreCase')) {{ Set-ItemProperty $key -Name DisplayVersion -Value '{version}' }} \
             }} finally {{ Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }}",
            dir = quoted(dir),
            package = quoted(package),
            version = version.replace('\'', ""),
        )
    }

    /// PowerShell's `-EncodedCommand`: UTF-16 in Base64, so that nothing in it needs quoting.
    pub fn encoded(script: &str) -> String {
        const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                out.push(if i > c.len() { '=' } else { DIGITS[(n >> (18 - 6 * i)) as usize & 63] as char });
            }
        }
        out
    }

    /// Windows asks for an administrator while Develop is still open: when nobody approves, all stays
    /// as it is and the dialog says so.
    pub fn install_small(package: &Path, version: &str, exe: &Path, dir: &Path) -> Result<(), String> {
        let bytes = std::fs::read(package).map_err(|e| e.to_string())?;
        let sha256: String = hmac_sha256::Hash::hash(&bytes).iter().map(|b| format!("{b:02X}")).collect();
        let script = script(package, &sha256, version, dir, std::process::id());
        let program = HSTRING::from(powershell().as_os_str());
        let parameters = HSTRING::from(format!("-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -EncodedCommand {}", encoded(&script)));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(program.as_ptr()),
            lpParameters: PCWSTR(parameters.as_ptr()),
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut info) }.map_err(|_| "This copy of Develop is for everyone on this computer, and an administrator has to approve the update. Nothing has changed.".to_owned())?;
        let updating = unsafe { GetProcessId(info.hProcess) };
        // (Asked for by number: this account may not wait for an administrator's program itself.)
        let again = format!(
            "Wait-Process -Id {} -ErrorAction SilentlyContinue; while (Get-Process -Id {updating} -ErrorAction SilentlyContinue) {{ Start-Sleep -Milliseconds 300 }}; Start-Process -FilePath {}",
            std::process::id(),
            quoted(exe)
        );
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(powershell())
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &again])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Could not start the update: {e}"))?;
        Ok(())
    }
}

/// Put the new app in the place of the one at `bundle`. The old one goes to `aside`, and comes back
/// when the new one can't take its place.
#[cfg(any(target_os = "macos", test))]
fn swap(new: &Path, bundle: &Path, aside: &Path) -> std::io::Result<()> {
    std::fs::rename(bundle, aside)?;
    std::fs::rename(new, bundle).inspect_err(|_| {
        let _ = std::fs::rename(aside, bundle);
    })
}

/// Elsewhere than on a Mac the installer does this once Develop has quit.
#[cfg(not(target_os = "macos"))]
pub fn put_in_place(_package: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub use mac::put_in_place;
#[cfg(target_os = "macos")]
use mac::restart;

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::process::Command;

    /// The app this copy runs from (…/Develop.app/Contents/MacOS/develop).
    fn bundle() -> Option<PathBuf> {
        std::env::current_exe().ok()?.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
    }

    /// Where the new app is made ready: beside this one, so that changing places is one step.
    fn workplace(bundle: &Path) -> PathBuf {
        bundle.with_file_name(".Develop-update")
    }

    /// Put the downloaded version in this one's place, while this one runs. What went wrong is for
    /// the person to read; the app is then as it was. `update.log`, beside the download, has the steps.
    pub fn put_in_place(package: &Path) -> Result<(), String> {
        let bundle = bundle().ok_or("This copy of Develop is not an app that can be updated.")?;
        // macOS runs an app that was opened from where it was downloaded from a read-only copy.
        if bundle.starts_with("/Volumes") || bundle.components().any(|c| c.as_os_str() == "AppTranslocation") {
            return Err("Develop was opened from where it was downloaded, and can't be updated there. Quit it, drag Develop into Applications and open it from there. From then on updates work.".into());
        }
        let work = workplace(&bundle);
        let mut log = std::fs::File::create(package.with_file_name("update.log")).ok();
        let result = replace(package, &bundle, &work, &mut |line| {
            if let Some(f) = &mut log {
                let _ = writeln!(f, "{line}");
            }
        });
        let Err(why) = result else { return Ok(()) };
        let _ = std::fs::remove_dir_all(&work);
        if let Some(f) = &mut log {
            let _ = writeln!(f, "failed: {}", why.0);
        }
        Err(if why.1 {
            format!("macOS didn't let Develop replace itself. Allow Develop in System Settings, under Privacy & Security > App Management, and try again. Or download it yourself and drag it into Applications. ({})", why.0)
        } else {
            format!("The new version could not be put in place: {}. Nothing has changed. You can download it yourself and drag it into Applications.", why.0)
        })
    }

    /// What went wrong, and whether macOS refused it.
    struct Why(String, bool);

    fn refused(what: &str, e: std::io::Error) -> Why {
        Why(format!("{what}: {e}"), e.kind() == std::io::ErrorKind::PermissionDenied)
    }

    fn run(log: &mut dyn FnMut(&str), program: &str, args: &[&std::ffi::OsStr]) -> Result<String, Why> {
        let out = Command::new(program).args(args).output().map_err(|e| refused(program, e))?;
        let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        log(&format!("{program} {args:?}: {} {said}", out.status));
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
        }
        let not_allowed = said.contains("Operation not permitted") || said.contains("Permission denied");
        Err(Why(if said.is_empty() { format!("{program} failed") } else { said.lines().last().unwrap_or_default().trim_end_matches('.').to_owned() }, not_allowed))
    }

    fn app_in(dir: &Path) -> Result<PathBuf, Why> {
        let found = std::fs::read_dir(dir).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "app") && p.is_dir()));
        found.ok_or_else(|| Why("the download has no app in it".into(), false))
    }

    fn replace(package: &Path, bundle: &Path, work: &Path, log: &mut dyn FnMut(&str)) -> Result<(), Why> {
        log(&format!("{} -> {}", package.display(), bundle.display()));
        if work.exists() {
            std::fs::remove_dir_all(work).map_err(|e| refused("an earlier update is in the way", e))?;
        }
        std::fs::create_dir(work).map_err(|e| refused("the folder Develop is in can't be written to", e))?;
        let ready = work.join("new");
        std::fs::create_dir(&ready).map_err(|e| refused("preparing", e))?;
        if package.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            run(log, "/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), package.as_ref(), ready.as_ref()])?;
            // The small package has no AI models: this version's go along.
            let models = Path::new("Contents/Resources/models");
            let to = app_in(&ready)?.join(models);
            std::fs::create_dir_all(&to).map_err(|e| refused("the AI models", e))?;
            for f in std::fs::read_dir(bundle.join(models)).into_iter().flatten().flatten() {
                let to = to.join(f.file_name());
                if !to.exists() {
                    std::fs::copy(f.path(), to).map_err(|e| refused("the AI models", e))?;
                }
            }
        } else {
            let mount = work.join("disk");
            std::fs::create_dir(&mount).map_err(|e| refused("preparing", e))?;
            run(log, "/usr/bin/hdiutil", &["attach".as_ref(), "-nobrowse".as_ref(), "-readonly".as_ref(), "-mountpoint".as_ref(), mount.as_ref(), package.as_ref()])?;
            let copied = app_in(&mount).and_then(|app| run(log, "/usr/bin/ditto", &[app.as_ref(), ready.join("Develop.app").as_ref()]));
            let _ = run(log, "/usr/bin/hdiutil", &["detach".as_ref(), "-force".as_ref(), mount.as_ref()]);
            copied?;
        }
        let new = app_in(&ready)?;
        // Only the version that was offered, and complete.
        let plist = new.join("Contents/Info.plist");
        let version = run(log, "/usr/bin/plutil", &["-extract".as_ref(), "CFBundleShortVersionString".as_ref(), "raw".as_ref(), "-o".as_ref(), "-".as_ref(), plist.as_ref()])?;
        let wanted = package.file_name().and_then(|n| n.to_str()).and_then(|n| n.split('_').nth(1)).unwrap_or_default();
        if version != wanted || !new.join("Contents/MacOS/develop").is_file() {
            return Err(Why(format!("the download is version {version}, not a whole {wanted}"), false));
        }
        let _ = run(log, "/usr/bin/xattr", &["-cr".as_ref(), new.as_ref()]);
        swap(&new, bundle, &work.join("old.app")).map_err(|e| refused("replacing the app", e))?;
        log("in place");
        Ok(())
    }

    /// Start the new version once this copy has quit, and clear the old one away.
    pub fn restart() -> Result<(), String> {
        let bundle = bundle().ok_or("Could not find where Develop is installed")?;
        let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
        let script = format!(
            "while kill -0 {} 2>/dev/null; do sleep 0.2; done; open -n {}; rm -rf {}",
            std::process::id(),
            quote(&bundle),
            quote(&workplace(&bundle)),
        );
        Command::new("/bin/sh").arg("-c").arg(script).spawn().map_err(|e| format!("Could not start the new version: {e}"))?;
        Ok(())
    }
}

/// Draw Markdown release notes: headings, bullet and numbered lists, code blocks, links and
/// bold text (shown plainly). Enough for what the release notes use.
pub fn show_notes(ui: &mut egui::Ui, markdown: &str) {
    let plain = |text: &str| -> String {
        // [label](url) -> label; **bold** and `code` markers dropped.
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('[') {
            match (rest[start..].find("]("), rest[start..].find(')')) {
                (Some(mid), Some(end)) if mid < end => {
                    out.push_str(&rest[..start]);
                    out.push_str(&rest[start + 1..start + mid]);
                    rest = &rest[start + end + 1..];
                }
                _ => break,
            }
        }
        out.push_str(rest);
        out.replace("**", "").replace('`', "")
    };
    // A list item being collected (its marker, indent and text) or a plain paragraph.
    let mut item: Option<(String, f32, String)> = None;
    let mut paragraph = String::new();
    let flush = |ui: &mut egui::Ui, item: &mut Option<(String, f32, String)>, paragraph: &mut String| {
        if let Some((mark, indent, text)) = item.take() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(4.0 + indent * 6.0);
                ui.label(egui::RichText::new(mark).font(theme::font(12.5)).color(theme::FADED));
                ui.label(egui::RichText::new(text).font(theme::font(12.5)).color(theme::TEXT));
            });
        }
        if !paragraph.is_empty() {
            ui.label(egui::RichText::new(paragraph.trim()).font(theme::font(12.5)).color(theme::TEXT));
            paragraph.clear();
        }
    };
    let mut in_code = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            flush(ui, &mut item, &mut paragraph);
            in_code = !in_code;
            continue;
        }
        if in_code {
            ui.label(egui::RichText::new(line).monospace().color(theme::TEXT));
            continue;
        }
        if trimmed.is_empty() {
            flush(ui, &mut item, &mut paragraph);
            ui.add_space(4.0);
            continue;
        }
        let heading = trimmed.chars().take_while(|c| *c == '#').count();
        if heading > 0 && trimmed[heading..].starts_with(' ') {
            flush(ui, &mut item, &mut paragraph);
            let size = match heading {
                1 | 2 => 15.0,
                3 => 13.5,
                _ => 12.5,
            };
            ui.add_space(4.0);
            ui.label(egui::RichText::new(plain(trimmed[heading..].trim())).font(theme::bold(size)).color(theme::TEXT_HEADER));
            continue;
        }
        let indent = (line.len() - line.trim_start().len()) as f32;
        let bullet = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "));
        let numbered = trimmed.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if let Some(text) = bullet {
            flush(ui, &mut item, &mut paragraph);
            item = Some(("•".to_owned(), indent, plain(text)));
            continue;
        }
        if let Some((n, text)) = numbered {
            flush(ui, &mut item, &mut paragraph);
            item = Some((format!("{n}."), indent, plain(text)));
            continue;
        }
        // A continuation line of the list item or paragraph above.
        match &mut item {
            Some((_, _, text)) => {
                text.push(' ');
                text.push_str(&plain(trimmed));
            }
            None => {
                if !paragraph.is_empty() {
                    paragraph.push(' ');
                }
                paragraph.push_str(&plain(trimmed));
            }
        }
    }
    flush(ui, &mut item, &mut paragraph);
}

#[cfg(test)]
mod tests {
    use super::{is_newer, swap};

    #[test]
    fn versions() {
        assert!(is_newer("v0.2.2", "0.2.1"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("v0.2.1", "0.2.1"));
        assert!(!is_newer("0.2.0", "0.2.1"));
    }

    #[cfg(windows)]
    #[test]
    fn a_shared_copy_takes_only_the_update_that_was_downloaded() {
        use super::shared::{encoded, script};
        assert_eq!(encoded("a"), "YQA=");
        assert_eq!(encoded("dir"), "ZABpAHIA");
        let top = std::env::temp_dir().join(format!("develop it's shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (dir, new, package) = (top.join("Develop"), top.join("new"), top.join("develop_9.9.9_x64-update.zip"));
        for d in [dir.join("models"), new.join("models")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(dir.join("develop.exe"), "old").unwrap();
        std::fs::write(dir.join("models").join("big.onnx"), "kept").unwrap();
        std::fs::write(new.join("develop.exe"), "new").unwrap();
        std::fs::write(new.join("models").join("LICENSE.txt"), "text").unwrap();
        let run = |args: &[&str]| std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass"]).args(args).status().unwrap().code();
        let q = |p: &std::path::Path| p.display().to_string().replace('\'', "''");
        assert_eq!(run(&["-Command", &format!("Compress-Archive -Path '{}\\*' -DestinationPath '{}'", q(&new), q(&package))]), Some(0));
        let sum: String = hmac_sha256::Hash::hash(&std::fs::read(&package).unwrap()).iter().map(|b| format!("{b:02X}")).collect();
        let which = || std::fs::read_to_string(dir.join("develop.exe")).unwrap();
        let update = |sum: &str| run(&["-EncodedCommand", &encoded(&script(&package, sum, "9.9.9", &dir, 1_000_000_007))]);
        assert_eq!(update(&"0".repeat(64)), Some(2), "another file than the one downloaded");
        assert_eq!(which(), "old");
        assert_eq!(update(&sum), Some(0));
        assert_eq!(which(), "new");
        assert_eq!(std::fs::read_to_string(dir.join("models").join("big.onnx")).unwrap(), "kept");
        assert!(dir.join("models").join("LICENSE.txt").is_file() && !dir.join(".update").exists());
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn the_old_app_stays_unless_the_new_one_is_there() {
        let dir = std::env::temp_dir().join(format!("develop-swap-{}", std::process::id()));
        let (new, bundle, aside) = (dir.join("new.app"), dir.join("Develop.app"), dir.join("old.app"));
        let make = |p: &std::path::Path, text: &str| {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("which"), text).unwrap();
        };
        let which = |p: &std::path::Path| std::fs::read_to_string(p.join("which")).unwrap_or_default();
        make(&bundle, "old");
        assert!(swap(&new, &bundle, &aside).is_err());
        assert_eq!(which(&bundle), "old");
        assert!(!aside.exists());
        make(&new, "new");
        swap(&new, &bundle, &aside).unwrap();
        assert_eq!((which(&bundle), which(&aside), new.exists()), ("new".into(), "old".into(), false));
        let _ = std::fs::remove_dir_all(dir);
    }
}
