//! Trust store, tree hash, and the private execution snapshot.
//!
//! SPEC-plugins FR-4506, FR-4507, FR-4510..FR-4512, FR-4557.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::manifest::Permissions;

pub const TRUST_FILE: &str = "trusted-plugins.json";
pub const TRUST_DIGEST: &str = "trusted-plugins.json.sha256";
pub const MAX_TREE_FILES: usize = 4096;
pub const MAX_TREE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustRecord {
    pub name: String,
    pub manifest_sha256: String,
    pub exec_sha256: String,
    pub tree_sha256: String,
    pub permissions: Permissions,
    pub trusted_at: u64,
    pub origin: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TrustFile {
    version: u32,
    plugins: BTreeMap<String, TrustRecord>,
    /// Unix seconds when this store was last written by the CLI (FR-4906).
    #[serde(default)]
    written_at: u64,
    /// SHA-256 of the canonical plugin map. Empty on legacy stores (FR-4906).
    #[serde(default)]
    digest: String,
}

#[derive(Clone, Debug)]
pub struct TrustStore {
    pub path: PathBuf,
    pub digest_path: PathBuf,
    pub plugins: BTreeMap<String, TrustRecord>,
    pub digest_mismatch: bool,
}

impl TrustStore {
    pub fn get(&self, name: &str) -> Option<&TrustRecord> {
        self.plugins.get(name)
    }
}

pub fn load(state_dir: &Path) -> Result<TrustStore, String> {
    let path = state_dir.join(TRUST_FILE);
    let digest_path = state_dir.join(TRUST_DIGEST);
    if !path.exists() {
        // A leftover sidecar with no store means the pair was edited (FR-4507).
        let digest_mismatch = digest_path.is_file();
        return Ok(TrustStore {
            path,
            digest_path,
            plugins: BTreeMap::new(),
            digest_mismatch,
        });
    }
    let bytes =
        fs::read(&path).map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let actual = sha256_hex(&bytes);
    let sidecar = fs::read_to_string(&digest_path).unwrap_or_default();
    if sidecar.trim() != actual {
        return Ok(TrustStore {
            path,
            digest_path,
            plugins: BTreeMap::new(),
            digest_mismatch: true,
        });
    }
    let file: TrustFile = serde_json::from_slice(&bytes)
        .map_err(|error| format!("trusted-plugins.json is not valid JSON: {error}"))?;
    if !file.digest.is_empty() {
        let expected = plugins_digest(&file.plugins)?;
        if expected != file.digest {
            return Ok(TrustStore {
                path,
                digest_path,
                plugins: BTreeMap::new(),
                digest_mismatch: true,
            });
        }
    }
    Ok(TrustStore {
        path,
        digest_path,
        plugins: file.plugins,
        digest_mismatch: false,
    })
}

fn plugins_digest(plugins: &BTreeMap<String, TrustRecord>) -> Result<String, String> {
    let bytes = serde_json::to_vec(plugins)
        .map_err(|error| format!("failed to encode the trust store: {error}"))?;
    Ok(sha256_hex(&bytes))
}

pub fn save(store: &TrustStore) -> Result<(), String> {
    let file = TrustFile {
        version: 1,
        plugins: store.plugins.clone(),
        written_at: now_secs(),
        digest: plugins_digest(&store.plugins)?,
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|error| format!("failed to encode the trust store: {error}"))?;
    let mut with_newline = bytes;
    if !with_newline.ends_with(b"\n") {
        with_newline.push(b'\n');
    }
    write_private(&store.path, &with_newline, 0o600)?;
    let digest = format!("{}\n", sha256_hex(&with_newline));
    write_private(&store.digest_path, digest.as_bytes(), 0o600)?;
    Ok(())
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// SHA-256 over the plugin tree. Directory modes are not hashed so a 0700
/// snapshot matches the tree that was trusted. File modes are included.
pub fn tree_sha256(root: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect_tree(root, root, &mut files, &mut 0usize, &mut 0u64)?;
    files.sort_by(|left, right| left.rel.cmp(&right.rel));
    let mut hasher = Sha256::new();
    for entry in &files {
        update_len_str(&mut hasher, &entry.rel);
        hasher.update([entry.kind]);
        if entry.kind == b'f' {
            hasher.update(entry.mode.to_be_bytes());
            hash_file(&mut hasher, &entry.path)?;
        } else {
            update_len_str(&mut hasher, &entry.link);
        }
    }
    Ok(hex(hasher.finalize()))
}

struct TreeEntry {
    rel: String,
    path: PathBuf,
    kind: u8,
    mode: u32,
    link: String,
}

fn collect_tree(
    root: &Path,
    dir: &Path,
    out: &mut Vec<TreeEntry>,
    count: &mut usize,
    bytes: &mut u64,
) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|error| format!("failed to read {}: {error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("failed to read {}: {error}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        *count += 1;
        if *count > MAX_TREE_FILES {
            return Err(format!(
                "plugin tree has more than {MAX_TREE_FILES} entries"
            ));
        }
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|_| format!("path {} is outside the plugin", path.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        let meta = fs::symlink_metadata(&path)
            .map_err(|error| format!("failed to stat {}: {error}", path.display()))?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&path)
                .map_err(|error| format!("failed to read link {}: {error}", path.display()))?;
            if symlink_escapes(root, &path, &target) {
                return Err(format!(
                    "symlink {} escapes the plugin directory",
                    path.display()
                ));
            }
            out.push(TreeEntry {
                rel,
                path,
                kind: b'l',
                mode: 0,
                link: target.to_string_lossy().into_owned(),
            });
        } else if meta.is_dir() {
            collect_tree(root, &path, out, count, bytes)?;
        } else if meta.is_file() {
            *bytes += meta.len();
            if *bytes > MAX_TREE_BYTES {
                return Err(format!("plugin tree is larger than {MAX_TREE_BYTES} bytes"));
            }
            let mode = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    meta.permissions().mode() & 0o777
                }
                #[cfg(not(unix))]
                {
                    0o644
                }
            };
            out.push(TreeEntry {
                rel,
                path,
                kind: b'f',
                mode,
                link: String::new(),
            });
        } else {
            return Err(format!("unsupported file type at {}", path.display()));
        }
    }
    Ok(())
}

pub fn symlink_escapes(root: &Path, link: &Path, target: &Path) -> bool {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        link.parent().unwrap_or(root).join(target)
    };
    match (lexical_normalize(&joined), lexical_normalize(root)) {
        (Some(path), Some(root)) => !path.starts_with(&root),
        _ => true,
    }
}

fn lexical_normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) => return None,
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    Some(out)
}

fn hash_file(hasher: &mut Sha256, path: &Path) -> Result<(), String> {
    let mut file =
        File::open(path).map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut buf = [0u8; 8192];
    let mut len = 0u64;
    let mut chunks = Vec::new();
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        len += read as u64;
        chunks.push(buf[..read].to_vec());
    }
    hasher.update(len.to_be_bytes());
    for chunk in chunks {
        hasher.update(&chunk);
    }
    Ok(())
}

fn update_len_str(hasher: &mut Sha256, text: &str) {
    let bytes = text.as_bytes();
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut file =
        File::open(path).map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut buf = [0u8; 8192];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex(hasher.finalize()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes))
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = bytes.as_ref();
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

/// Copies `src` into a fresh 0700 directory. File modes are preserved.
/// Escaping or absolute symlinks are refused.
pub fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        fs::remove_dir_all(dst)
            .map_err(|error| format!("failed to replace {}: {error}", dst.display()))?;
    }
    if let Some(parent) = dst.parent() {
        ensure_private_dir(parent)?;
    }
    fs::create_dir(dst).map_err(|error| format!("failed to create {}: {error}", dst.display()))?;
    set_mode(dst, 0o700)?;
    copy_children(src, dst, src)?;
    Ok(())
}

fn copy_children(root: &Path, dst_root: &Path, dir: &Path) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|error| format!("failed to read {}: {error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("failed to read {}: {error}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .map_err(|_| format!("path {} is outside the plugin", path.display()))?;
        let dest = dst_root.join(rel);
        let meta = fs::symlink_metadata(&path)
            .map_err(|error| format!("failed to stat {}: {error}", path.display()))?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&path)
                .map_err(|error| format!("failed to read link {}: {error}", path.display()))?;
            if symlink_escapes(root, &path, &target) {
                return Err(format!(
                    "symlink {} escapes the plugin directory",
                    path.display()
                ));
            }
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &dest)
                .map_err(|error| format!("failed to copy link {}: {error}", path.display()))?;
            #[cfg(not(unix))]
            {
                let _ = target;
                return Err("plugin snapshots require unix symlinks".to_owned());
            }
        } else if meta.is_dir() {
            fs::create_dir(&dest)
                .map_err(|error| format!("failed to create {}: {error}", dest.display()))?;
            set_mode(&dest, 0o700)?;
            copy_children(root, dst_root, &path)?;
        } else if meta.is_file() {
            fs::copy(&path, &dest)
                .map_err(|error| format!("failed to copy {}: {error}", path.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                set_mode(&dest, meta.permissions().mode() & 0o777)?;
            }
        } else {
            return Err(format!("unsupported file type at {}", path.display()));
        }
    }
    Ok(())
}

/// Makes a copied snapshot read-only. Directories are `0o500`. Files with an
/// execute bit become `0o500`; other files become `0o400`. Symlinks are left
/// unchanged. Hash the tree before sealing: file modes are part of the hash.
pub fn seal_snapshot(root: &Path) -> Result<(), String> {
    seal_entry(root)
}

fn seal_entry(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|error| format!("failed to stat {}: {error}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        let mut entries = fs::read_dir(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            seal_entry(&entry.path())?;
        }
        set_mode(path, 0o500)?;
    } else if meta.is_file() {
        let mode = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode()
            }
            #[cfg(not(unix))]
            {
                0o644
            }
        };
        let sealed = if mode & 0o111 != 0 { 0o500 } else { 0o400 };
        set_mode(path, sealed)?;
    }
    Ok(())
}

/// Restores directory write permission so the snapshot can be removed.
pub fn unseal_snapshot(root: &Path) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    unseal_dirs(root)
}

fn unseal_dirs(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|error| format!("failed to stat {}: {error}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(());
    }
    set_mode(path, 0o700)?;
    let entries = fs::read_dir(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    for entry in entries {
        unseal_dirs(&entry.path())?;
    }
    Ok(())
}

pub fn ensure_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|error| format!("failed to create {}: {error}", path.display()))?;
    set_mode(path, 0o700)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|error| format!("failed to stat {}: {error}", path.display()))?
            .permissions();
        perms.set_mode(mode);
        fs::set_permissions(path, perms)
            .map_err(|error| format!("failed to set permissions on {}: {error}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let temp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode);
        }
        let mut file = options
            .open(&temp)
            .map_err(|error| format!("failed to create {}: {error}", temp.display()))?;
        file.write_all(bytes)
            .map_err(|error| format!("failed to write {}: {error}", temp.display()))?;
        file.sync_all()
            .map_err(|error| format!("failed to sync {}: {error}", temp.display()))?;
        drop(file);
        fs::rename(&temp, path)
            .map_err(|error| format!("failed to replace {}: {error}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Agent context that must not approve trust (FR-4507).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AgentContext {
    pub run_id: bool,
    pub plugin_name: bool,
    pub agent_pty: bool,
}

impl AgentContext {
    pub fn from_vars(vars: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            run_id: nonempty(vars("DMUXAI_RUN_ID")),
            plugin_name: nonempty(vars("DMUXAI_PLUGIN_NAME")),
            agent_pty: nonempty(vars("DMUXAI_AGENT_PTY")),
        }
    }

    pub fn from_process() -> Self {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    pub fn block_message(self) -> Option<String> {
        self.blocked_because("plugin trust")
    }

    /// FR-4507 / FR-4904: trust, install, and untrust share this guard.
    pub fn blocked_because(self, action: &str) -> Option<String> {
        let mut names = Vec::new();
        if self.run_id {
            names.push("DMUXAI_RUN_ID");
        }
        if self.plugin_name {
            names.push("DMUXAI_PLUGIN_NAME");
        }
        if self.agent_pty {
            names.push("DMUXAI_AGENT_PTY");
        }
        if names.is_empty() {
            None
        } else {
            Some(format!(
                "{action} is refused while {} is set",
                names.join(", ")
            ))
        }
    }
}

/// Drops one plugin from the trust store and refreshes the sidecar digest.
///
/// Uses [`load`]. A sidecar mismatch is an empty store (FR-4507) and is not
/// written back: saving would bless a hand-edited `trusted-plugins.json`.
/// JSON parse errors propagate. Does not apply the agent-context guard
/// (`untrust_plugin` does).
pub fn remove_record(state_dir: &Path, name: &str) -> Result<(), String> {
    let mut store = load(state_dir)?;
    if store.digest_mismatch {
        return Ok(());
    }
    if store.plugins.remove(name).is_none() {
        return Ok(());
    }
    save(&store)
}

fn nonempty(value: Option<String>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

/// Injected reader so tests can approve without a terminal.
pub struct TrustPrompt<'a> {
    pub is_tty: bool,
    pub read_line: &'a mut dyn FnMut(&str) -> std::io::Result<String>,
}

pub fn answers_yes(line: &str) -> bool {
    line.trim() == "yes"
}
