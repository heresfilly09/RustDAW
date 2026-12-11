//! Plugin file scanning.
//!
//! The reference keeps one `TPluginFormat` (40 B, 15 slots) per format and a
//! `TPluginFormatList` keyed by integer, with `TPluginFormatVST3` (48 B),
//! `TPluginFormatVST2` (48 B) and `TPluginFormatCLAP` (48 B) subclasses. The
//! scan result is a `TPluginFileInfo` (120 B) list and a
//! `TObjectDictionary<Integer, TPluginFileInfo>` in unit `Plugin.Info`. Search
//! roots come from `TPluginSearchPathList` (40 B, unit `Plugin.SearchPaths`).
//!
//! A VST3 bundle is a directory that ends in `.vst3`; its inner module file
//! also ends in `.vst3`. The scan records the bundle once and does not walk
//! into it. After a file is found, the scan opens it as a native module and
//! records the entry points it exports: `GetPluginFactory` for VST3,
//! `VSTPluginMain` for VST2 and `clap_entry` for CLAP. A file that does not
//! load stays in the list with no entry point, so one bad file does not stop
//! the scan. See `07-plugin-host.md` section 1.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::sandbox::worker_binary;
use crate::PluginError;

/// A plugin module format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PluginKind {
    /// VST 2.4, a `.dll` with `VSTPluginMain`.
    Vst2,
    /// VST 3, a `.vst3` bundle or module.
    Vst3,
    /// CLAP, a `.clap` module.
    Clap,
    /// A built-in or host-native format.
    Generic,
}

impl PluginKind {
    /// Every kind, in scan order.
    pub const ALL: [Self; 4] = [Self::Vst2, Self::Vst3, Self::Clap, Self::Generic];

    /// File extension of the module, or an empty string for `Generic`.
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Vst2 => "dll",
            Self::Vst3 => "vst3",
            Self::Clap => "clap",
            Self::Generic => "",
        }
    }

    /// Kind for a file extension. The match ignores ASCII case.
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "dll" => Some(Self::Vst2),
            "vst3" => Some(Self::Vst3),
            "clap" => Some(Self::Clap),
            _ => None,
        }
    }

    /// True when the module is a directory bundle.
    pub const fn is_bundle(self) -> bool {
        matches!(self, Self::Vst3)
    }
}

/// The entry point a module exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryPoint {
    /// `GetPluginFactory`, for VST3.
    Vst3Factory,
    /// `VSTPluginMain`, for VST2.
    Vst2Main,
    /// `clap_entry`, for CLAP.
    ClapEntry,
}

/// Entry point symbols found in one native module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModuleExports {
    /// The module exports `GetPluginFactory`.
    pub vst3_factory: bool,
    /// The module exports `VSTPluginMain`.
    pub vst2_main: bool,
    /// The module exports `clap_entry`.
    pub clap_entry: bool,
}

impl ModuleExports {
    /// The best entry point, with VST3 first and CLAP last.
    pub const fn entry(self) -> Option<EntryPoint> {
        if self.vst3_factory {
            Some(EntryPoint::Vst3Factory)
        } else if self.vst2_main {
            Some(EntryPoint::Vst2Main)
        } else if self.clap_entry {
            Some(EntryPoint::ClapEntry)
        } else {
            None
        }
    }
}

/// One module found by a scan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInfo {
    /// Module or bundle path.
    pub path: PathBuf,
    /// Module format.
    pub kind: PluginKind,
    /// Display name. It is the file or bundle stem.
    pub name: String,
    /// Entry point the module exports, when the probe succeeded.
    pub entry: Option<EntryPoint>,
}

impl PluginInfo {
    /// Build an entry from a path. This does not open the module.
    pub fn from_path(path: impl Into<PathBuf>, kind: PluginKind) -> Result<Self, PluginError> {
        let path = path.into();
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .ok_or_else(|| PluginError::InvalidKind(path.display().to_string()))?
            .to_string();
        Ok(Self {
            path,
            kind,
            name,
            entry: None,
        })
    }
}

/// The native module inside a plugin path.
///
/// A plain module file is its own module. A VST3 bundle holds one module in
/// `Contents/<arch>/`. The host looks in the platform folder first, then in
/// `Contents` and one level below it.
pub fn inner_module(path: &Path) -> Result<PathBuf, PluginError> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if !path.is_dir() {
        return Err(PluginError::NotFound(path.display().to_string()));
    }
    let contents = path.join("Contents");
    if !contents.is_dir() {
        return Err(PluginError::Module(format!(
            "{} is not a module file or bundle",
            path.display()
        )));
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("vst3");
    let arch = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-win",
        ("windows", "aarch64") => "arm64-win",
        ("windows", _) => "x86-win",
        ("macos", _) => "MacOS",
        (_, "aarch64") => "aarch64-linux",
        _ => "x86_64-linux",
    };
    for folder in [contents.join(arch), contents.clone()] {
        if let Some(found) = first_module(&folder, extension) {
            return Ok(found);
        }
    }
    for entry in fs::read_dir(&contents)
        .map_err(|error| PluginError::Io(error.to_string()))?
        .flatten()
    {
        if entry.path().is_dir() {
            if let Some(found) = first_module(&entry.path(), extension) {
                return Ok(found);
            }
        }
    }
    Err(PluginError::Module(format!(
        "no .{extension} module inside {}",
        path.display()
    )))
}

fn first_module(folder: &Path, extension: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(folder).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let matches = path
            .extension()
            .and_then(|candidate| candidate.to_str())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(extension));
        if path.is_file() && matches {
            return Some(path);
        }
    }
    None
}

/// Load one module and report the entry points it exports.
///
/// The module is unloaded when the function returns. A module that does not
/// load, or that exports no entry point, is not a plugin for this host.
pub fn probe_module(path: &Path) -> Result<ModuleExports, PluginError> {
    let module = inner_module(path)?;
    // SAFETY: the loader maps the file and runs its initializers. This is the
    // documented risk of native plugin loading; callers pass trusted paths.
    let library = unsafe { libloading::Library::new(&module) }
        .map_err(|error| PluginError::Module(format!("{}: {error}", module.display())))?;
    let mut exports = ModuleExports::default();
    // SAFETY: every name is NUL-terminated. `get` only reads the export
    // table; the functions are not called here.
    unsafe {
        exports.vst3_factory = library
            .get::<unsafe extern "system" fn() -> *mut c_void>(b"GetPluginFactory\0")
            .is_ok();
        exports.vst2_main = library
            .get::<unsafe extern "system" fn(*mut c_void) -> *mut c_void>(b"VSTPluginMain\0")
            .is_ok();
        exports.clap_entry = library.get::<*const u8>(b"clap_entry\0").is_ok();
    }
    Ok(exports)
}

/// Limits for one scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanOptions {
    /// Deepest directory to enter below the root. The root is 0.
    pub max_depth: usize,
    /// Follow directory links.
    pub follow_links: bool,
}

impl ScanOptions {
    /// Build options.
    pub const fn new(max_depth: usize, follow_links: bool) -> Self {
        Self {
            max_depth,
            follow_links,
        }
    }
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_depth: 8,
            follow_links: false,
        }
    }
}

/// Kind of one path, by extension.
pub fn identify(path: &Path) -> Option<PluginKind> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .and_then(PluginKind::from_extension)
}

/// Scan one root. The result is sorted by path.
pub fn scan_dir(root: &Path, options: ScanOptions) -> Result<Vec<PluginInfo>, PluginError> {
    if !root.is_dir() {
        return Err(PluginError::NotFound(root.display().to_string()));
    }
    let mut found = Vec::new();
    walk(root, 0, options, &mut found)?;
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found.dedup_by(|left, right| left.path == right.path);
    Ok(found)
}

/// Scan several roots. Duplicate paths appear once.
pub fn scan_dirs(roots: &[PathBuf], options: ScanOptions) -> Result<Vec<PluginInfo>, PluginError> {
    let mut found = Vec::new();
    for root in roots {
        found.extend(scan_dir(root, options)?);
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    found.dedup_by(|left, right| left.path == right.path);
    Ok(found)
}

/// Result of a cached scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CachedScan {
    /// Plugins found, sorted by path.
    pub plugins: Vec<PluginInfo>,
    /// Entries reused from the cache.
    pub cache_hits: usize,
    /// Entries probed in a worker.
    pub probes: usize,
}

/// The default VST3 folder on this platform.
pub fn default_vst3_root() -> Option<PathBuf> {
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        return Some(
            PathBuf::from(program_files)
                .join("Common Files")
                .join("VST3"),
        );
    }
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from("/Library/Audio/Plug-Ins/VST3"));
    }
    Some(PathBuf::from("/usr/local/lib/vst3"))
}

/// The default cache file under the user profile.
pub fn default_cache_path() -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return Some(
            PathBuf::from(local)
                .join("RustDAW")
                .join("plugin-cache.json"),
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Some(
            PathBuf::from(home)
                .join(".cache")
                .join("rustdaw")
                .join("plugin-cache.json"),
        );
    }
    None
}

/// Scan one root and cache the probe results.
///
/// A file whose size and modification time match the cache is not loaded
/// again. A changed or new file is probed in the worker process, so a corrupt
/// module can end only the worker. The cache is written after every scan.
pub fn scan_dir_cached(
    root: &Path,
    options: ScanOptions,
    cache_path: &Path,
) -> Result<CachedScan, PluginError> {
    if !root.is_dir() {
        return Err(PluginError::NotFound(root.display().to_string()));
    }
    let mut paths = Vec::new();
    collect_paths(root, 0, options, &mut paths)?;
    paths.sort_by(|left, right| left.0.cmp(&right.0));
    paths.dedup_by(|left, right| left.0 == right.0);
    let previous = load_cache(cache_path);
    let mut entries = Vec::with_capacity(paths.len());
    let mut cache_hits = 0;
    let mut probes = 0;
    for (path, kind) in paths {
        let (modified, size) = fingerprint(&path);
        let cached = previous.get(&path).filter(|entry| {
            entry.modified == modified && entry.size == size && entry.info.kind == kind
        });
        let info = if let Some(entry) = cached {
            cache_hits += 1;
            entry.info.clone()
        } else {
            probes += 1;
            let mut info = PluginInfo::from_path(path.clone(), kind)?;
            info.entry = probe_isolated(&path)?;
            info
        };
        entries.push(CachedEntry {
            path,
            modified,
            size,
            info,
        });
    }
    let mut plugins: Vec<PluginInfo> = entries.iter().map(|entry| entry.info.clone()).collect();
    plugins.sort_by(|left, right| left.path.cmp(&right.path));
    plugins.dedup_by(|left, right| left.path == right.path);
    save_cache(cache_path, &entries)?;
    Ok(CachedScan {
        plugins,
        cache_hits,
        probes,
    })
}

fn probe_isolated(path: &Path) -> Result<Option<EntryPoint>, PluginError> {
    let worker = worker_binary()?;
    let output = Command::new(worker)
        .arg("probe")
        .arg(path)
        .output()
        .map_err(|error| PluginError::Sandbox(format!("probe worker: {error}")))?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(match String::from_utf8_lossy(&output.stdout).trim() {
        "vst3" => Some(EntryPoint::Vst3Factory),
        "vst2" => Some(EntryPoint::Vst2Main),
        "clap" => Some(EntryPoint::ClapEntry),
        _ => None,
    })
}

fn collect_paths(
    directory: &Path,
    depth: usize,
    options: ScanOptions,
    found: &mut Vec<(PathBuf, PluginKind)>,
) -> Result<(), PluginError> {
    let entries = fs::read_dir(directory).map_err(|error| PluginError::Io(error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| PluginError::Io(error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| PluginError::Io(error.to_string()))?;
        if file_type.is_symlink() && !options.follow_links {
            continue;
        }
        let is_directory = entry
            .metadata()
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        let Some(kind) = identify(&path) else {
            if is_directory && depth < options.max_depth {
                collect_paths(&path, depth + 1, options, found)?;
            }
            continue;
        };
        if is_directory && !kind.is_bundle() {
            if depth < options.max_depth {
                collect_paths(&path, depth + 1, options, found)?;
            }
            continue;
        }
        found.push((path, kind));
    }
    Ok(())
}

const CACHE_VERSION: u32 = 1;

#[derive(Default, Serialize, Deserialize)]
struct ScanCache {
    version: u32,
    entries: Vec<CachedEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct CachedEntry {
    path: PathBuf,
    modified: u64,
    size: u64,
    info: PluginInfo,
}

fn load_cache(path: &Path) -> HashMap<PathBuf, CachedEntry> {
    let cache: Option<ScanCache> = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    cache
        .filter(|cache| cache.version == CACHE_VERSION)
        .map(|cache| {
            cache
                .entries
                .into_iter()
                .map(|entry| (entry.path.clone(), entry))
                .collect()
        })
        .unwrap_or_default()
}

fn save_cache(path: &Path, entries: &[CachedEntry]) -> Result<(), PluginError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| PluginError::Io(error.to_string()))?;
        }
    }
    let cache = ScanCache {
        version: CACHE_VERSION,
        entries: entries.to_vec(),
    };
    let bytes =
        serde_json::to_vec_pretty(&cache).map_err(|error| PluginError::Io(error.to_string()))?;
    fs::write(path, bytes).map_err(|error| PluginError::Io(error.to_string()))
}

fn fingerprint(path: &Path) -> (u64, u64) {
    // A bundle directory can keep its own timestamp when the inner module is
    // replaced. Fingerprint the module the loader would open instead.
    let target = if path.is_dir() {
        inner_module(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    let metadata = fs::metadata(target).ok();
    let modified = metadata
        .as_ref()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let size = metadata.map(|metadata| metadata.len()).unwrap_or(0);
    (modified, size)
}

fn walk(
    directory: &Path,
    depth: usize,
    options: ScanOptions,
    found: &mut Vec<PluginInfo>,
) -> Result<(), PluginError> {
    let entries = fs::read_dir(directory).map_err(|error| PluginError::Io(error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| PluginError::Io(error.to_string()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| PluginError::Io(error.to_string()))?;
        if file_type.is_symlink() && !options.follow_links {
            continue;
        }
        let is_directory = entry
            .metadata()
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        let Some(kind) = identify(&path) else {
            if is_directory && depth < options.max_depth {
                walk(&path, depth + 1, options, found)?;
            }
            continue;
        };
        if is_directory && !kind.is_bundle() {
            if depth < options.max_depth {
                walk(&path, depth + 1, options, found)?;
            }
            continue;
        }
        // A VST3 bundle is one entry. Its inner module file is not a second
        // plugin, so the walk does not descend into the bundle.
        let mut info = PluginInfo::from_path(path, kind)?;
        info.entry = probe_module(&info.path).ok().and_then(ModuleExports::entry);
        found.push(info);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "rustdaw-plugins-{}-{}-{name}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn file(&self, relative: &str) -> PathBuf {
            let path = self.0.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, b"module").unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn kind_maps_extensions() {
        assert_eq!(PluginKind::from_extension("VST3"), Some(PluginKind::Vst3));
        assert_eq!(PluginKind::from_extension("clap"), Some(PluginKind::Clap));
        assert_eq!(PluginKind::from_extension("DLL"), Some(PluginKind::Vst2));
        assert_eq!(PluginKind::from_extension("txt"), None);
        assert_eq!(PluginKind::Vst3.extension(), "vst3");
        assert!(PluginKind::Vst3.is_bundle());
        assert!(!PluginKind::Clap.is_bundle());
    }

    #[test]
    fn scan_finds_bundles_and_skips_other_files() {
        let temp = TempDir::new("scan");
        temp.file("a.vst3/Contents/x86_64-win/a.vst3");
        temp.file("b.clap");
        temp.file("c.dll");
        temp.file("notes.txt");
        let found = scan_dir(temp.path(), ScanOptions::default()).unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].path, temp.path().join("a.vst3"));
        assert_eq!(found[0].kind, PluginKind::Vst3);
        assert_eq!(found[0].name, "a");
        assert_eq!(found[1].kind, PluginKind::Clap);
        assert_eq!(found[2].kind, PluginKind::Vst2);
    }

    #[test]
    fn scan_walks_subdirectories_within_the_depth() {
        let temp = TempDir::new("depth");
        temp.file("one/two/three/deep.clap");
        assert!(scan_dir(temp.path(), ScanOptions::new(1, false))
            .unwrap()
            .is_empty());
        assert_eq!(
            scan_dir(temp.path(), ScanOptions::new(3, false))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn scan_rejects_a_missing_root() {
        let temp = TempDir::new("missing");
        let missing = temp.path().join("absent");
        assert_eq!(
            scan_dir(&missing, ScanOptions::default()),
            Err(PluginError::NotFound(missing.display().to_string()))
        );
    }

    #[test]
    fn scan_dirs_dedupes_shared_roots() {
        let temp = TempDir::new("roots");
        temp.file("only.vst3");
        let roots = [temp.path().to_path_buf(), temp.path().to_path_buf()];
        let found = scan_dirs(&roots, ScanOptions::default()).unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn info_rejects_a_nameless_path() {
        assert!(PluginInfo::from_path("", PluginKind::Clap).is_err());
    }
}
