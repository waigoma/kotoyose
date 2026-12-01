use crate::RuntimeError;
use kotoyose_protocol::{ArchiveFormat, InstallPin, PlatformPin, ProviderDeclaration};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Cursor, Read, Write},
    path::{Component, Path, PathBuf},
};

const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_TOTAL: u64 = 768 * 1024 * 1024;
const MAX_MEMBERS: usize = 20_000;
#[derive(Serialize, Deserialize)]
struct Manifest {
    artifact: String,
    version: String,
    executable: String,
    #[serde(default)]
    entrypoint_arg_digests: BTreeMap<String, String>,
}
fn invalid() -> RuntimeError {
    RuntimeError::ProviderError("unsafe or corrupt provider artifact".into())
}
/// ホストの絶対パスを含み得る本文は捨て、失敗した工程と OS エラーだけを残す。
fn io_failure(step: &'static str) -> impl Fn(std::io::Error) -> RuntimeError {
    move |error| {
        let code = error
            .raw_os_error()
            .map(|code| format!(" (os error {code})"))
            .unwrap_or_default();
        RuntimeError::ProviderError(format!("install {step} failed: {}{code}", error.kind()))
    }
}
fn relative(path: &str) -> Result<PathBuf, RuntimeError> {
    if path.is_empty() || path.contains(['\\', ':', '\0']) || path.split('/').any(|p| p == "..") {
        return Err(invalid());
    }
    let path = Path::new(path);
    if path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(invalid());
    }
    Ok(path.to_owned())
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn file_hash(path: &Path) -> Result<String, RuntimeError> {
    let info = fs::symlink_metadata(path).map_err(io_failure("verify"))?;
    if !info.is_file() || info.len() > MAX_FILE {
        return Err(invalid());
    }
    let mut file = File::open(path).map_err(io_failure("verify"))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(io_failure("verify"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}
pub(crate) fn platform(declaration: &ProviderDeclaration) -> Result<&PlatformPin, RuntimeError> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        v => v,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        v => v,
    };
    declaration
        .platforms
        .iter()
        .find(|p| p.os == os && p.arch == arch)
        .ok_or_else(|| RuntimeError::ProviderError("unsupported platform".into()))
}
fn pinned_install(declaration: &ProviderDeclaration) -> Result<&InstallPin, RuntimeError> {
    platform(declaration)?
        .install
        .as_ref()
        .ok_or_else(|| RuntimeError::ProviderError("no pinned install for this platform".into()))
}
fn release(
    declaration: &ProviderDeclaration,
    pin: &InstallPin,
    root: &Path,
) -> Result<PathBuf, RuntimeError> {
    Ok(root
        .join(relative(&declaration.id)?)
        .join(relative(&pin.version)?)
        .join(relative(&pin.sha256)?))
}
/// ホストに対応する pin を検証し、一時ディレクトリから原子的に公開する。
/// 既存 release は置換せず、整合性を再検証する。
pub fn install_bytes(
    declaration: &ProviderDeclaration,
    payload: &[u8],
    root: &Path,
) -> Result<PathBuf, RuntimeError> {
    let pin = pinned_install(declaration)?;
    let target = release(declaration, pin, root)?;
    install_pin(pin, payload, &target)
}
/// pin を指定してオフラインでインストールする。target は新規 release ディレクトリ。
pub fn install_pin(
    pin: &InstallPin,
    payload: &[u8],
    target: &Path,
) -> Result<PathBuf, RuntimeError> {
    if payload.is_empty() || payload.len() as u64 > MAX_FILE || hash(payload) != pin.sha256 {
        return Err(invalid());
    }
    if target.exists() {
        return verify_install(pin, target);
    }
    let parent = target.parent().ok_or_else(invalid)?;
    fs::create_dir_all(parent).map_err(io_failure("create_dir"))?;
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(parent)
        .map_err(io_failure("create_dir"))?;
    let binary = relative(pin.entrypoint.as_deref().unwrap_or(&pin.binary))?;
    let mut budget = Budget::default();
    match pin.format {
        ArchiveFormat::Raw => {
            budget.copy(
                &binary,
                payload.len() as u64,
                &mut Cursor::new(payload),
                stage.path(),
            )?;
        }
        ArchiveFormat::TarGz => {
            let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(payload)));
            // raw モードで拡張ヘッダも数え、非通常 member を展開前に拒否する。
            // tar の暗黙的な長名 / PAX 読み込みによる上限外の割当を防ぐ。
            for member in archive.entries().map_err(|_| invalid())?.raw(true) {
                let mut member = member.map_err(|_| invalid())?;
                let name = member
                    .path()
                    .map_err(|_| invalid())?
                    .to_str()
                    .ok_or_else(invalid)?
                    .to_owned();
                let path = relative(&name)?;
                let kind = member.header().entry_type();
                if !kind.is_file() && !kind.is_dir() {
                    return Err(invalid());
                }
                let size = member.size();
                budget.count(size)?;
                if let Some(dest) = destination(pin, &path, &binary)? {
                    if kind.is_dir() {
                        fs::create_dir_all(stage.path().join(dest))
                            .map_err(io_failure("extract"))?;
                    } else {
                        budget.write(&dest, size, &mut member, stage.path())?;
                    }
                }
            }
        }
        ArchiveFormat::Zip => {
            let mut archive = zip::ZipArchive::new(Cursor::new(payload)).map_err(|_| invalid())?;
            if archive.len() > MAX_MEMBERS {
                return Err(invalid());
            }
            for i in 0..archive.len() {
                let mut member = archive.by_index(i).map_err(|_| invalid())?;
                let path = relative(member.name())?;
                let mode = member.unix_mode().unwrap_or(0) & 0o170000;
                if !matches!(mode, 0 | 0o100000 | 0o040000) {
                    return Err(invalid());
                }
                let size = member.size();
                budget.count(size)?;
                if let Some(dest) = destination(pin, &path, &binary)? {
                    if member.is_dir() {
                        fs::create_dir_all(stage.path().join(dest))
                            .map_err(io_failure("extract"))?;
                    } else {
                        budget.write(&dest, size, &mut member, stage.path())?;
                    }
                }
            }
        }
    }
    // 展開対象の選別が終わった後も元の pin を確認する。
    if hash(payload) != pin.sha256 {
        return Err(invalid());
    }
    let executable = stage.path().join(&binary);
    let digest = file_hash(&executable)?;
    if fs::metadata(&executable)
        .map_err(io_failure("verify"))?
        .len()
        == 0
    {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o500))
            .map_err(io_failure("extract"))?;
    }
    let mut args = BTreeMap::new();
    for arg in &pin.entrypoint_args {
        args.insert(
            arg.clone(),
            file_hash(
                &executable
                    .parent()
                    .ok_or_else(invalid)?
                    .join(relative(arg)?),
            )?,
        );
    }
    let manifest = Manifest {
        artifact: pin.sha256.clone(),
        version: pin.version.clone(),
        executable: digest,
        entrypoint_arg_digests: args,
    };
    let record = serde_json::to_vec(&manifest)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(stage.path().join("manifest.json"))
        .map_err(io_failure("write_manifest"))?;
    file.write_all(&record)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(io_failure("write_manifest"))?;
    // Windows は開いたファイルを含むディレクトリの改名を拒否する。
    drop(file);
    verify_install(pin, stage.path())?;
    if let Err(error) = rename_stage(stage.path(), target) {
        // 並行インストールが先に公開した release は置換せず、再検証して使う。
        if target.exists() {
            return verify_install(pin, target);
        }
        return Err(io_failure("rename")(error));
    }
    // 移動済みの path を TempDir の Drop に削除させない。
    let _ = stage.keep();
    verify_install(pin, target)
}
/// staging を公開先へ改名する。Windows では Defender / EDR の走査などによる
/// 一時的なロックに限り、合計約 5 秒の待機を挟んで 15 回まで再試行する。
fn rename_stage(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    for attempt in 1..=15 {
        match fs::rename(from, to) {
            // 5: ACCESS_DENIED、32: SHARING_VIOLATION、33: LOCK_VIOLATION。
            Err(error)
                if !to.exists()
                    && (error.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(error.raw_os_error(), Some(5 | 32 | 33))) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(100 * attempt.min(4)));
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}
fn destination(
    pin: &InstallPin,
    path: &Path,
    binary: &Path,
) -> Result<Option<PathBuf>, RuntimeError> {
    if let Some(directory) = &pin.directory {
        let directory = relative(directory)?;
        let Ok(rel) = path.strip_prefix(directory) else {
            return Ok(None);
        };
        if rel
            .components()
            .next()
            .is_some_and(|c| c.as_os_str() == "manifest.json")
        {
            return Err(invalid());
        }
        Ok(Some(rel.to_owned()))
    } else if pin
        .member
        .as_ref()
        .map(|m| relative(m))
        .transpose()?
        .as_deref()
        == Some(path)
    {
        Ok(Some(binary.to_owned()))
    } else {
        Ok(None)
    }
}
#[derive(Default)]
struct Budget {
    members: usize,
    total: u64,
}
impl Budget {
    fn count(&mut self, size: u64) -> Result<(), RuntimeError> {
        self.members += 1;
        self.total = self.total.checked_add(size).ok_or_else(invalid)?;
        if self.members > MAX_MEMBERS || size > MAX_FILE || self.total > MAX_TOTAL {
            return Err(invalid());
        }
        Ok(())
    }
    fn copy(
        &mut self,
        path: &Path,
        size: u64,
        reader: &mut impl Read,
        root: &Path,
    ) -> Result<(), RuntimeError> {
        self.count(size)?;
        self.write(path, size, reader, root)
    }
    fn write(
        &mut self,
        path: &Path,
        size: u64,
        reader: &mut impl Read,
        root: &Path,
    ) -> Result<(), RuntimeError> {
        let dest = root.join(path);
        fs::create_dir_all(dest.parent().ok_or_else(invalid)?).map_err(io_failure("extract"))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .map_err(io_failure("extract"))?;
        let copied =
            std::io::copy(&mut reader.take(size + 1), &mut file).map_err(io_failure("extract"))?;
        if copied != size {
            return Err(invalid());
        }
        file.flush().map_err(io_failure("extract"))?;
        Ok(())
    }
}
/// manifest と executable / 固定ファイル引数のハッシュを毎回検証する。
pub fn verify_install(pin: &InstallPin, root: &Path) -> Result<PathBuf, RuntimeError> {
    let info = fs::symlink_metadata(root).map_err(io_failure("verify"))?;
    if info.file_type().is_symlink() {
        return Err(invalid());
    }
    let root = root.canonicalize().map_err(io_failure("verify"))?;
    let m = root.join("manifest.json");
    let info = fs::symlink_metadata(&m).map_err(io_failure("verify"))?;
    if info.file_type().is_symlink() || info.len() > 65536 {
        return Err(invalid());
    }
    let file = File::open(m).map_err(io_failure("verify"))?;
    let manifest: Manifest = serde_json::from_reader(file)?;
    if manifest
        .artifact
        .strip_prefix("sha256:")
        .unwrap_or(&manifest.artifact)
        != pin.sha256
        || manifest.version != pin.version
    {
        return Err(invalid());
    }
    let binary = root.join(relative(pin.entrypoint.as_deref().unwrap_or(&pin.binary))?);
    check_containment(&binary, &root)?;
    if file_hash(&binary)? != manifest.executable
        || (pin.format == ArchiveFormat::Raw && manifest.executable != pin.sha256)
    {
        return Err(invalid());
    }
    for arg in &pin.entrypoint_args {
        let path = binary.parent().ok_or_else(invalid)?.join(relative(arg)?);
        check_containment(&path, &root)?;
        if manifest.entrypoint_arg_digests.get(arg) != Some(&file_hash(&path)?) {
            return Err(invalid());
        }
    }
    Ok(binary)
}
fn check_containment(path: &Path, root: &Path) -> Result<(), RuntimeError> {
    let rel = path.strip_prefix(root).map_err(|_| invalid())?;
    let mut current = root.to_owned();
    for part in rel.components() {
        current.push(part);
        let info = fs::symlink_metadata(&current).map_err(io_failure("verify"))?;
        if info.file_type().is_symlink() {
            return Err(invalid());
        }
    }
    let resolved = path.canonicalize().map_err(io_failure("verify"))?;
    if !resolved.starts_with(root) {
        return Err(invalid());
    }
    Ok(())
}
/// ホストに対応する managed executable と固定ファイル引数を絶対パスで返す。
pub fn managed_command(
    declaration: &ProviderDeclaration,
    root: &Path,
) -> Result<Vec<String>, RuntimeError> {
    let pin = pinned_install(declaration)?;
    let current = release(declaration, pin, root)?;
    let legacy = root
        .join(relative(&declaration.profile_id)?)
        .join(relative(&pin.sha256)?);
    let mut candidates = vec![current, legacy];
    if root
        .file_name()
        .is_some_and(|name| name == "provider-data-v2")
    {
        candidates.push(
            root.with_file_name("provider-data")
                .join(relative(&declaration.profile_id)?)
                .join(relative(&pin.sha256)?),
        );
    }
    let target = candidates
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(invalid)?;
    let path = verify_install(pin, &target)?;
    let mut command = vec![path.to_string_lossy().into_owned()];
    for arg in &pin.entrypoint_args {
        command.push(
            path.parent()
                .ok_or_else(invalid)?
                .join(relative(arg)?)
                .to_string_lossy()
                .into_owned(),
        );
    }
    Ok(command)
}
