//! `dmuxai self-update` (SPEC-self-update FR-4400..FR-4409): replace the
//! running release binary with a checksum-verified GitHub release asset.
//!
//! Only [`fetch_release`] and [`download`] touch the network; every decision,
//! parser and the replace step take their inputs as parameters.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::agent_api::exit;

pub const RELEASES_URL: &str = "https://github.com/donggrri/dmuxai/releases";
pub const DOWNLOAD_PREFIX: &str = "https://github.com/donggrri/dmuxai/releases/download/";
const API_RELEASES_URL: &str = "https://api.github.com/repos/donggrri/dmuxai/releases";
pub const SUMS_ASSET: &str = "SHA256SUMS";
pub const MAX_ASSET_BYTES: usize = 256 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REDIRECTS: usize = 5;
/// Exit code of `--check` when a newer release exists (FR-4402).
pub const EXIT_UPDATE_AVAILABLE: i32 = 10;
/// reqwest is built without bundled roots, so TLS trusts the system bundle.
const CA_BUNDLES: [&str; 5] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/tls/cacert.pem",
    "/etc/ssl/cert.pem",
];

/// `MAJOR.MINOR.PATCH`; derived ordering compares the components numerically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Accepts an optional leading `v`; rejects zero-padding and suffixes (FR-4401).
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.strip_prefix('v').unwrap_or(raw);
        let mut parts = raw.split('.').map(|part| {
            let canonical = !part.is_empty()
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'));
            canonical.then(|| part.parse::<u64>().ok()).flatten()
        });
        let version = Self {
            major: parts.next()??,
            minor: parts.next()??,
            patch: parts.next()??,
        };
        parts.next().is_none().then_some(version)
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is MAJOR.MINOR.PATCH")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Parsed `dmuxai self-update` flags (FR-4400).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub check: bool,
    pub version: Option<Version>,
    pub force: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    UpToDate,
    Available,
    Updated,
    Reinstalled,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UpToDate => "up_to_date",
            Self::Available => "available",
            Self::Updated => "updated",
            Self::Reinstalled => "reinstalled",
        }
    }

    pub fn installs(self) -> bool {
        matches!(self, Self::Updated | Self::Reinstalled)
    }

    pub fn exit_code(self) -> i32 {
        match self {
            Self::Available => EXIT_UPDATE_AVAILABLE,
            _ => exit::OK,
        }
    }
}

/// FR-4402, FR-4407: `--check` never installs; without a pinned version a
/// newer current build is up to date; the same version installs only with
/// `--force`; a pinned older version is installed.
pub fn decide(current: Version, target: Version, pinned: bool, check: bool, force: bool) -> Action {
    let newer = current < target;
    if check {
        if newer {
            Action::Available
        } else {
            Action::UpToDate
        }
    } else if current == target {
        if force {
            Action::Reinstalled
        } else {
            Action::UpToDate
        }
    } else if newer || pinned {
        Action::Updated
    } else {
        Action::UpToDate
    }
}

/// FR-4403: only x86_64 Linux has a supported release asset.
pub fn check_platform(os: &str, arch: &str) -> Result<(), String> {
    if os == "linux" && arch == "x86_64" {
        Ok(())
    } else {
        Err(format!(
            "self-update supports only x86_64 Linux (this is {os}/{arch}); download a release from {RELEASES_URL}"
        ))
    }
}

pub fn asset_name(version: Version) -> String {
    format!("dmuxai-{version}-x86_64-linux-musl")
}

pub fn release_api_url(pinned: Option<Version>) -> String {
    match pinned {
        Some(version) => format!("{API_RELEASES_URL}/tags/v{version}"),
        None => format!("{API_RELEASES_URL}/latest"),
    }
}

fn release_tag(release: &Value) -> &str {
    release
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// FR-4401: the release's `tag_name` as a version.
pub fn release_version(release: &Value) -> Result<Version, String> {
    let tag = release_tag(release);
    Version::parse(tag)
        .ok_or_else(|| format!("release tag '{tag}' is not a MAJOR.MINOR.PATCH version"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAssets {
    pub asset_url: String,
    pub sums_url: String,
}

/// FR-4403, FR-4404: download URLs of `asset` and `SHA256SUMS`.
pub fn select_assets(release: &Value, asset: &str) -> Result<ReleaseAssets, String> {
    let tag = release_tag(release);
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let url_of = |name: &str| -> Result<String, String> {
        let url = assets
            .iter()
            .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|entry| entry.get("browser_download_url"))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("release {tag} has no asset {name}"))?;
        validate_download_url(url)?;
        Ok(url.to_owned())
    };
    Ok(ReleaseAssets {
        asset_url: url_of(asset)?,
        sums_url: url_of(SUMS_ASSET)?,
    })
}

/// FR-4404: only `https://github.com/donggrri/dmuxai/releases/download/...`,
/// checked on the raw and the normalized URL.
pub fn validate_download_url(raw: &str) -> Result<(), String> {
    let rejected =
        || format!("refusing download URL '{raw}': it must start with {DOWNLOAD_PREFIX}");
    if !raw.starts_with(DOWNLOAD_PREFIX) {
        return Err(rejected());
    }
    let url = reqwest::Url::parse(raw).map_err(|_| rejected())?;
    let trusted = url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.as_str().starts_with(DOWNLOAD_PREFIX);
    if trusted { Ok(()) } else { Err(rejected()) }
}

/// FR-4405: the lowercase digest listed for exactly `asset`.
pub fn expected_digest(sums: &str, asset: &str) -> Result<String, String> {
    for line in sums.lines() {
        let line = line.trim_end_matches('\r');
        let Some((digest, rest)) = line.split_once(' ') else {
            continue;
        };
        let name = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'));
        if name != Some(asset) {
            continue;
        }
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("{SUMS_ASSET} has a malformed digest for {asset}"));
        }
        return Ok(digest.to_ascii_lowercase());
    }
    Err(format!("{SUMS_ASSET} has no entry for {asset}"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes).iter() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// FR-4405: fail closed unless the bytes hash to the listed digest.
pub fn verify_digest(bytes: &[u8], expected: &str, asset: &str) -> Result<(), String> {
    let actual = sha256_hex(bytes);
    if actual == expected.to_ascii_lowercase() {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch for {asset}: expected {expected}, got {actual}; nothing was installed"
        ))
    }
}

/// FR-4406: write `bytes` next to the resolved `target`, fsync, chmod 0755
/// and rename over it. Returns the replaced path; the temp file never survives.
pub fn replace_executable(target: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let path = fs::canonicalize(target)
        .map_err(|error| format!("cannot resolve {}: {error}", target.display()))?;
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dmuxai".to_owned());
    let temp = dir.join(format!(".{name}.self-update-{}.tmp", std::process::id()));
    match write_temp(&temp, bytes).and_then(|()| fs::rename(&temp, &path)) {
        Ok(()) => {
            if let Ok(dir) = fs::File::open(dir) {
                let _ = dir.sync_all();
            }
            Ok(path)
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(match error.kind() {
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => format!(
                    "cannot write to {}: {error}; install dmuxai in a directory you can write \
                     (for example ~/.local/bin) or rerun with sudo",
                    dir.display()
                ),
                _ => format!("cannot replace {}: {error}", path.display()),
            })
        }
    }
}

fn write_temp(temp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    let mut file = options.open(temp)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    file.sync_all()
}

/// The outcome printed by `dmuxai self-update` (FR-4408).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub current: Version,
    pub latest: Version,
    pub action: Action,
    /// The replaced executable; set only when something was installed.
    pub path: Option<PathBuf>,
}

impl Report {
    pub fn to_json(&self) -> Value {
        json!({
            "current": self.current.to_string(),
            "latest": self.latest.to_string(),
            "update_available": self.current < self.latest,
            "action": self.action.as_str(),
            "path": self.path.as_ref().map(|path| path.display().to_string()),
        })
    }

    pub fn to_text(&self) -> String {
        let (current, latest) = (self.current, self.latest);
        let path = self
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        match self.action {
            Action::UpToDate => {
                format!("already up to date (current {current}, latest {latest})")
            }
            Action::Available => format!(
                "update available: current {current}, latest {latest} (run `dmuxai self-update`)"
            ),
            Action::Updated => format!("updated {current} -> {latest}\n{path}"),
            Action::Reinstalled => format!("reinstalled {latest}\n{path}"),
        }
    }
}

pub fn error_json(message: &str) -> Value {
    json!({ "error": message })
}

/// Runs `dmuxai self-update` and returns the process exit code.
pub async fn run(options: Options) -> i32 {
    match execute(&options).await {
        Ok(report) => {
            if options.json {
                println!("{}", report.to_json());
            } else {
                println!("{}", report.to_text());
            }
            report.action.exit_code()
        }
        Err(message) => {
            if options.json {
                println!("{}", error_json(&message));
            } else {
                eprintln!("error: {message}");
            }
            exit::FAILED
        }
    }
}

async fn execute(options: &Options) -> Result<Report, String> {
    if !options.check {
        check_platform(std::env::consts::OS, std::env::consts::ARCH)?;
    }
    let current = Version::current();
    let client = http_client()?;
    let release = fetch_release(&client, options.version).await?;
    let latest = release_version(&release)?;
    if let Some(pinned) = options.version
        && pinned != latest
    {
        return Err(format!(
            "release tag '{}' does not match the requested version {pinned}",
            release_tag(&release)
        ));
    }
    let action = decide(
        current,
        latest,
        options.version.is_some(),
        options.check,
        options.force,
    );
    let mut report = Report {
        current,
        latest,
        action,
        path: None,
    };
    if !action.installs() {
        return Ok(report);
    }
    let asset = asset_name(latest);
    let urls = select_assets(&release, &asset)?;
    let sums = download(&client, &urls.sums_url, MAX_METADATA_BYTES).await?;
    let expected = expected_digest(&String::from_utf8_lossy(&sums), &asset)?;
    if !options.json {
        eprintln!("downloading {}", urls.asset_url);
    }
    let bytes = download(&client, &urls.asset_url, MAX_ASSET_BYTES).await?;
    verify_digest(&bytes, &expected, &asset)?;
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot locate the running executable: {error}"))?;
    report.path = Some(replace_executable(&exe, &bytes)?);
    Ok(report)
}

fn system_roots() -> Result<rustls::RootCertStore, String> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let from_env = std::env::var_os("SSL_CERT_FILE").map(PathBuf::from);
    for path in from_env
        .into_iter()
        .chain(CA_BUNDLES.iter().map(PathBuf::from))
    {
        let Ok(pem) = fs::read(&path) else {
            continue;
        };
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add_parsable_certificates(CertificateDer::pem_slice_iter(&pem).filter_map(Result::ok));
        if !roots.is_empty() {
            return Ok(roots);
        }
    }
    Err("no system CA certificates found (set SSL_CERT_FILE to a PEM bundle)".to_owned())
}

static INIT_CRYPTO: Once = Once::new();

/// Unauthenticated, https-only client with timeouts; no token is ever sent.
fn http_client() -> Result<reqwest::Client, String> {
    INIT_CRYPTO.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    let tls = rustls::ClientConfig::builder()
        .with_root_certificates(system_roots()?)
        .with_no_client_auth();
    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .user_agent(concat!("dmuxai/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() != "https" {
                attempt.error("refusing a non-https redirect")
            } else if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|error| format!("cannot build the HTTP client: {error}"))
}

async fn fetch_release(client: &reqwest::Client, pinned: Option<Version>) -> Result<Value, String> {
    let url = release_api_url(pinned);
    let body = download(client, &url, MAX_METADATA_BYTES).await?;
    serde_json::from_slice(&body)
        .map_err(|error| format!("invalid release JSON from {url}: {error}"))
}

/// GET `url`, failing on a non-2xx status or a body larger than `cap` bytes.
async fn download(client: &reqwest::Client, url: &str, cap: usize) -> Result<Vec<u8>, String> {
    let too_large = || format!("GET {url}: response is larger than {cap} bytes");
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json, */*")
        .send()
        .await
        .map_err(|error| format!("GET {url} failed: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        let small = response
            .content_length()
            .is_some_and(|len| len <= MAX_METADATA_BYTES as u64);
        let mut detail = String::new();
        if small
            && let Ok(body) = response.bytes().await
            && let Ok(value) = serde_json::from_slice::<Value>(&body)
            && let Some(message) = value.get("message").and_then(Value::as_str)
        {
            detail = format!(": {message}");
        }
        return Err(format!("GET {url} failed: HTTP {status}{detail}"));
    }
    if response
        .content_length()
        .is_some_and(|len| len > cap as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("GET {url} failed: {error}"))?
    {
        if body.len() + chunk.len() > cap {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(raw: &str) -> Version {
        Version::parse(raw).unwrap_or_else(|| panic!("valid version {raw}"))
    }

    fn release_url(tag: &str, name: &str) -> String {
        format!("{DOWNLOAD_PREFIX}{tag}/{name}")
    }

    fn fixture_release(names: &[&str]) -> Value {
        let assets: Vec<Value> = names
            .iter()
            .map(|name| json!({"name": name, "browser_download_url": release_url("v0.6.0", name)}))
            .collect();
        json!({"tag_name": "v0.6.0", "draft": false, "prerelease": false, "assets": assets})
    }

    // TC-4401 / FR-4401
    #[test]
    fn tc_4401_version_parse_and_compare() {
        assert_eq!(
            Version::parse("v0.5.1"),
            Some(Version {
                major: 0,
                minor: 5,
                patch: 1
            })
        );
        assert_eq!(v("0.5.10").to_string(), "0.5.10");
        for invalid in [
            "0.5.01",
            "1.0",
            "0.5.1-rc1",
            "",
            "v",
            "1.2.3.4",
            "1..3",
            "vv1.2.3",
            "+1.2.3",
        ] {
            assert_eq!(Version::parse(invalid), None, "{invalid} must be rejected");
        }
        assert!(v("0.5.10") > v("0.5.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("v0.5.1"), v("0.5.1"));
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));

        assert_eq!(
            release_version(&json!({"tag_name": "v0.5.10"})),
            Ok(v("0.5.10"))
        );
        let error = release_version(&json!({"tag_name": "v0.6.0-rc1"})).unwrap_err();
        assert!(error.contains("'v0.6.0-rc1'"), "{error}");
        assert!(release_version(&json!({})).is_err());

        assert_eq!(
            release_api_url(None),
            "https://api.github.com/repos/donggrri/dmuxai/releases/latest"
        );
        assert_eq!(
            release_api_url(Some(v("0.6.0"))),
            "https://api.github.com/repos/donggrri/dmuxai/releases/tags/v0.6.0"
        );
    }

    // TC-4402 / FR-4402
    #[test]
    fn tc_4402_check_decision_and_exit_codes() {
        let latest = v("0.6.0");
        for pinned in [false, true] {
            let older = decide(v("0.5.1"), latest, pinned, true, false);
            assert_eq!(older, Action::Available);
            assert_eq!(older.exit_code(), EXIT_UPDATE_AVAILABLE);
            assert!(!older.installs());
            for current in [v("0.6.0"), v("0.6.1")] {
                let action = decide(current, latest, pinned, true, false);
                assert_eq!(action, Action::UpToDate, "{current} pinned={pinned}");
                assert_eq!(action.exit_code(), 0);
            }
        }
        // Without --version a newer current build is up to date, not a downgrade.
        assert_eq!(
            decide(v("0.6.1"), latest, false, false, false),
            Action::UpToDate
        );
        assert_eq!(
            decide(v("0.5.1"), latest, false, false, false),
            Action::Updated
        );
    }

    // TC-4403 / FR-4403
    #[test]
    fn tc_4403_asset_selection_and_platform() {
        let asset = asset_name(v("0.6.0"));
        assert_eq!(asset, "dmuxai-0.6.0-x86_64-linux-musl");
        let release = fixture_release(&[
            "dmuxai-0.6.0-x86_64-linux-gnu",
            "dmuxai-0.6.0-x86_64-linux-musl",
            SUMS_ASSET,
        ]);
        assert_eq!(
            select_assets(&release, &asset),
            Ok(ReleaseAssets {
                asset_url: release_url("v0.6.0", "dmuxai-0.6.0-x86_64-linux-musl"),
                sums_url: release_url("v0.6.0", SUMS_ASSET),
            })
        );

        let no_musl = fixture_release(&["dmuxai-0.6.0-x86_64-linux-gnu", SUMS_ASSET]);
        let error = select_assets(&no_musl, &asset).unwrap_err();
        assert!(error.contains("dmuxai-0.6.0-x86_64-linux-musl"), "{error}");
        let no_sums = fixture_release(&["dmuxai-0.6.0-x86_64-linux-musl"]);
        let error = select_assets(&no_sums, &asset).unwrap_err();
        assert!(error.contains(SUMS_ASSET), "{error}");
        assert!(select_assets(&json!({"tag_name": "v0.6.0"}), &asset).is_err());

        assert_eq!(check_platform("linux", "x86_64"), Ok(()));
        for (os, arch) in [("linux", "aarch64"), ("macos", "aarch64")] {
            let error = check_platform(os, arch).unwrap_err();
            assert!(error.contains(RELEASES_URL), "{error}");
            assert!(error.contains(&format!("{os}/{arch}")), "{error}");
        }
    }

    // TC-4404 / FR-4404
    #[test]
    fn tc_4404_download_url_validation() {
        let good = release_url("v0.6.0", "dmuxai-0.6.0-x86_64-linux-musl");
        assert_eq!(validate_download_url(&good), Ok(()));
        for bad in [
            "http://github.com/donggrri/dmuxai/releases/download/v0.6.0/dmuxai",
            "https://evil.example/donggrri/dmuxai/releases/download/v0.6.0/dmuxai",
            "https://github.com@evil.example/donggrri/dmuxai/releases/download/v0.6.0/dmuxai",
            "https://github.com:443@evil.example/donggrri/dmuxai/releases/download/v0.6.0/x",
            "https://github.com/other/dmuxai/releases/download/v0.6.0/dmuxai",
            "https://github.com/donggrri/dmuxai-fork/releases/download/v0.6.0/dmuxai",
            "https://github.com/donggrri/dmuxai/releases/download/../../../other/repo/x",
            "https://api.github.com/repos/donggrri/dmuxai/releases/assets/1",
        ] {
            assert!(
                validate_download_url(bad).is_err(),
                "{bad} must be rejected"
            );
        }
        let mut tricked = fixture_release(&["dmuxai-0.6.0-x86_64-linux-musl", SUMS_ASSET]);
        tricked["assets"][0]["browser_download_url"] =
            json!("https://github.com@evil.example/donggrri/dmuxai/releases/download/v0.6.0/x");
        assert!(select_assets(&tricked, "dmuxai-0.6.0-x86_64-linux-musl").is_err());
    }

    // TC-4405 / FR-4405
    #[test]
    fn tc_4405_sha256sums_parse_and_verify() {
        let bytes = b"new dmuxai binary";
        let digest = sha256_hex(bytes);
        let asset = "dmuxai-0.6.0-x86_64-linux-musl";
        let other = "0".repeat(64);
        let two_space = format!(
            "\n{other}  dmuxai-0.6.0-x86_64-linux-gnu\n\n{digest}  {asset}\n{other}  {asset}.sig\n"
        );
        assert_eq!(expected_digest(&two_space, asset), Ok(digest.clone()));
        let star = format!("{other} *dmuxai-0.6.0-x86_64-linux-gnu\r\n{digest} *{asset}\r\n");
        assert_eq!(expected_digest(&star, asset), Ok(digest.clone()));
        let upper = format!("{}  {asset}\n", digest.to_ascii_uppercase());
        let parsed = expected_digest(&upper, asset).expect("uppercase digest");
        assert_eq!(parsed, digest);
        assert_eq!(verify_digest(bytes, &parsed, asset), Ok(()));
        assert_eq!(
            verify_digest(bytes, &digest.to_ascii_uppercase(), asset),
            Ok(())
        );

        let error = verify_digest(b"tampered", &digest, asset).unwrap_err();
        assert!(error.contains("checksum mismatch"), "{error}");
        let error = expected_digest(&format!("{other}  {asset}.sig\n"), asset).unwrap_err();
        assert!(error.contains("no entry"), "{error}");
        let error = expected_digest(&format!("{}  {asset}\n", &digest[..63]), asset).unwrap_err();
        assert!(error.contains("malformed"), "{error}");
        let not_hex = format!("{}g  {asset}\n", &digest[..63]);
        assert!(expected_digest(&not_hex, asset).is_err());
        assert!(expected_digest("", asset).is_err());
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).expect("metadata").permissions().mode() & 0o777
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".self-update-"))
            .collect()
    }

    // TC-4406 / FR-4406
    #[cfg(unix)]
    #[test]
    fn tc_4406_atomic_replace() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().expect("tempdir");
        let bin = temp.path().join("dmuxai");
        fs::write(&bin, b"old").expect("old binary");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).expect("chmod");
        let replaced = replace_executable(&bin, b"new").expect("replace");
        assert_eq!(replaced, fs::canonicalize(&bin).expect("canonical"));
        assert_eq!(fs::read(&bin).expect("read"), b"new");
        assert_eq!(mode(&bin), 0o755);
        assert!(leftovers(temp.path()).is_empty());

        // A symlink's target is replaced and the link is kept.
        let link = temp.path().join("dmuxai-link");
        std::os::unix::fs::symlink(&bin, &link).expect("symlink");
        let replaced = replace_executable(&link, b"newer").expect("replace via link");
        assert_eq!(replaced, fs::canonicalize(&bin).expect("canonical"));
        assert!(
            fs::symlink_metadata(&link)
                .expect("link metadata")
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&bin).expect("read"), b"newer");
        assert!(leftovers(temp.path()).is_empty());

        // A failed rename (the target is a non-empty directory) leaves no temp file.
        let not_a_file = temp.path().join("busy");
        fs::create_dir(&not_a_file).expect("dir");
        fs::write(not_a_file.join("inner"), b"x").expect("inner");
        let error = replace_executable(&not_a_file, b"new").unwrap_err();
        assert!(error.contains("busy"), "{error}");
        assert!(leftovers(temp.path()).is_empty());
        assert!(replace_executable(&temp.path().join("missing"), b"new").is_err());

        // A read-only directory fails with a clear message (root bypasses modes).
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("skipping read-only directory case: running as root");
            return;
        }
        let locked = temp.path().join("locked");
        fs::create_dir(&locked).expect("locked dir");
        let locked_bin = locked.join("dmuxai");
        fs::write(&locked_bin, b"old").expect("locked binary");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).expect("chmod dir");
        let result = replace_executable(&locked_bin, b"new");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("restore");
        let error = result.unwrap_err();
        let canonical_dir = fs::canonicalize(&locked).expect("canonical dir");
        assert!(
            error.contains(&canonical_dir.display().to_string()),
            "{error}"
        );
        assert!(error.contains("sudo"), "{error}");
        assert_eq!(fs::read(&locked_bin).expect("read"), b"old");
        assert!(leftovers(&locked).is_empty());
    }

    // TC-4407 / FR-4407
    #[test]
    fn tc_4407_same_version_force_and_pinned_older() {
        let current = v("0.6.0");
        for pinned in [false, true] {
            assert_eq!(
                decide(current, current, pinned, false, false),
                Action::UpToDate
            );
            let reinstall = decide(current, current, pinned, false, true);
            assert_eq!(reinstall, Action::Reinstalled);
            assert!(reinstall.installs());
            assert_eq!(reinstall.exit_code(), 0);
        }
        let older = decide(current, v("0.5.1"), true, false, false);
        assert_eq!(older, Action::Updated);
        assert!(older.installs());
        assert_eq!(
            decide(current, v("0.5.1"), false, false, false),
            Action::UpToDate
        );

        let report = Report {
            current,
            latest: v("0.5.1"),
            action: Action::Updated,
            path: Some(PathBuf::from("/home/u/.local/bin/dmuxai")),
        };
        assert_eq!(
            report.to_text(),
            "updated 0.6.0 -> 0.5.1\n/home/u/.local/bin/dmuxai"
        );
        let up_to_date = Report {
            action: Action::UpToDate,
            latest: current,
            path: None,
            ..report
        };
        assert!(up_to_date.to_text().contains("already up to date"));
    }

    // TC-4408 / FR-4408
    #[test]
    fn tc_4408_json_rendering() {
        let keys = ["action", "current", "latest", "path", "update_available"];
        let cases = [
            (Action::UpToDate, "0.5.1", None, false),
            (Action::Available, "0.6.0", None, true),
            (Action::Updated, "0.6.0", Some("/opt/dmuxai"), true),
            (Action::Reinstalled, "0.5.1", Some("/opt/dmuxai"), false),
        ];
        for (action, latest, path, update_available) in cases {
            let report = Report {
                current: v("0.5.1"),
                latest: v(latest),
                action,
                path: path.map(PathBuf::from),
            };
            let value = report.to_json();
            let object = value.as_object().expect("object");
            let mut found: Vec<&str> = object.keys().map(String::as_str).collect();
            found.sort_unstable();
            assert_eq!(found, keys);
            assert_eq!(value["current"], "0.5.1");
            assert_eq!(value["latest"], latest);
            assert_eq!(value["action"], action.as_str());
            assert_eq!(value["update_available"], update_available);
            assert_eq!(value["path"], path.map_or(Value::Null, |path| json!(path)));
            assert_eq!(value.to_string().lines().count(), 1);
        }
        let error = error_json("checksum mismatch");
        assert_eq!(error, json!({"error": "checksum mismatch"}));
        assert_eq!(error.as_object().map(|object| object.len()), Some(1));
    }
}
