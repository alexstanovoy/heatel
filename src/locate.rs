//! Steam and Source 2 game install discovery: locating Steam installations on this machine,
//! every library their `libraryfolders.vdf` lists, and any Source 2 game directory (Dota 2,
//! Counter-Strike 2, Deadlock, Artifact 2.0, or an arbitrary `gameinfo.gi` folder picked by hand).
//! Everything read here is the user's files, so it is untrusted and every read is bounded: a
//! library list of at most [`MAX_LIBRARY_FILE`] bytes, at most [`MAX_LIBRARIES`] libraries, and a
//! fixed set of places tried below a picked folder.
//!
//! The places depend on the system, which is a parameter ([`Os`]) so that each system's layout
//! is tested on any machine.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result, malformed};
use crate::keyvalues::{Kv, decode_text, parse_kv_in, parse_ordered_in, text};

/// The folder Steam installs Dota 2 in, under a library's `steamapps/common`.
pub const DOTA_FOLDER: &str = "dota 2 beta";

/// The folder Steam installs Deadlock in, under a library's `steamapps/common`.
pub const DEADLOCK_FOLDER: &str = "Deadlock";

/// The folder Steam installs Artifact 2.0 in, under a library's `steamapps/common`.
pub const ARTIFACT_FOLDER: &str = "Artifact 2.0";

/// The folder Steam installs Counter-Strike 2 in, under a library's `steamapps/common`.
pub const CS2_FOLDER: &str = "Counter-Strike Global Offensive";

/// Steam install folder name and `game/<mod>` subdirectory of a Source 2 title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameSpec<'a> {
    /// Folder name under a Steam library's `steamapps/common` (for example `"Deadlock"`).
    pub steam_folder: &'a str,
    /// Subdirectory under `game/` holding `gameinfo.gi` and `pak01_dir.vpk` (for example `"citadel"`).
    pub game_dir: &'a str,
}

/// Dota 2 install specification (`dota 2 beta` / `game/dota`).
pub const DOTA_GAME: GameSpec<'static> = GameSpec {
    steam_folder: DOTA_FOLDER,
    game_dir: "dota",
};

/// Deadlock install specification (`Deadlock` / `game/citadel`).
pub const DEADLOCK_GAME: GameSpec<'static> = GameSpec {
    steam_folder: DEADLOCK_FOLDER,
    game_dir: "citadel",
};

/// Artifact 2.0 install specification (`Artifact 2.0` / `game/dcg`).
pub const ARTIFACT_GAME: GameSpec<'static> = GameSpec {
    steam_folder: ARTIFACT_FOLDER,
    game_dir: "dcg",
};

/// Counter-Strike 2 install specification (`Counter-Strike Global Offensive` / `game/csgo`).
pub const CS2_GAME: GameSpec<'static> = GameSpec {
    steam_folder: CS2_FOLDER,
    game_dir: "csgo",
};

/// Built-in Source 2 game specifications checked by [`discover_install_in`].
pub const KNOWN_GAMES: &[GameSpec<'static>] = &[DOTA_GAME, DEADLOCK_GAME, ARTIFACT_GAME, CS2_GAME];

/// A discovered Source 2 install with its primary mod directory name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameInstall {
    /// The install root folder (for example `.../common/Deadlock`).
    pub folder: PathBuf,
    /// Its primary `game/<mod>` folder holding `pak01_dir.vpk`.
    pub game: PathBuf,
    /// Name of the primary mod subdirectory under `game/` (for example `"citadel"`).
    pub game_dir: String,
}

/// One `SearchPaths` entry parsed from a Source 2 `gameinfo.gi` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPathEntry {
    /// Entry kind (`Game`, `Game_UILanguage`, `Game_AudioLanguage`, `Game_LowViolence`, `Mod`, …).
    pub kind: String,
    /// Relative mount path or pattern (for example `"citadel"`, `"citadel_*LANGUAGE*"`, `"core"`).
    pub value: String,
}

/// Controls how optional `gameinfo.gi` `SearchPaths` expand into ordered mount directories.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MountOptions<'a> {
    /// Optional language token replacing `*LANGUAGE*` in `Game_UILanguage` and `Game_AudioLanguage`.
    pub language: Option<&'a str>,
    /// Whether to include `Game_LowViolence` override directories ahead of base `Game` mounts.
    pub low_violence: bool,
}

/// The package directory of an install, in its `game/dota` folder: the file that says a folder
/// holds Dota 2.
pub const PACKAGE: &str = "pak01_dir.vpk";

/// The largest library list read; Steam's own is a few kilobytes.
pub const MAX_LIBRARY_FILE: u64 = 1 << 20;

/// The most libraries taken from all Steam folders together.
pub const MAX_LIBRARIES: usize = 64;

/// Most entries inspected when discovering an unknown game's mod.
const MAX_GAME_ENTRIES: usize = 256;
/// Bound the work and memory of expanding one relative mount path.
const MAX_MOUNT_PATH_BYTES: usize = 4096;

/// A VPK directory file starts with this signature (little-endian `0x55aa1234`).
const VPK_SIGNATURE: [u8; 4] = [0x34, 0x12, 0xaa, 0x55];

/// The system whose Steam layout is searched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    /// Steam's folder from the registry or Program Files; nothing under the home folder.
    Windows,
    /// Native Steam, its `~/.steam` links, Flatpak and Snap, under the home folder.
    Linux,
    /// `~/Library/Application Support/Steam`.
    MacOs,
}

impl Os {
    /// The system this build runs on.
    pub const fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// A Dota 2 install found on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    /// The `dota 2 beta` folder (or whatever the player's copy is called): what the player is
    /// shown.
    pub folder: PathBuf,
    /// Its `game/dota` folder, which the importer reads.
    pub game: PathBuf,
}

/// The folders Steam may be installed in on `os`, most likely first. `home` is the user's home
/// folder; `registered` the folders the system names for Steam (on Windows the registry's
/// `SteamPath` and `InstallPath`, then the default under Program Files), tried first.
pub fn steam_roots(os: Os, home: Option<&Path>, registered: &[PathBuf]) -> Vec<PathBuf> {
    let under_home: &[&str] = match os {
        Os::Windows => &[],
        Os::Linux => &[
            ".steam/steam",
            ".local/share/Steam",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            "snap/steam/common/.local/share/Steam",
            ".steam/root",
        ],
        Os::MacOs => &["Library/Application Support/Steam"],
    };
    let home = home.filter(|home| is_local_absolute(home));
    registered
        .iter()
        .filter(|root| is_local_absolute(root))
        .cloned()
        .chain(under_home.iter().filter_map(|rel| Some(home?.join(rel))))
        .collect()
}

/// Whether a path may be looked at without the player asking: it passes both steps below. A
/// relative path would be looked for in whatever folder the program was started from, and a
/// network path (on Windows `\\server\share`, the `\\?\UNC` and device forms) would connect
/// to another machine, which hands over the user's credentials to whoever named it. Every path
/// that comes from a file or the registry goes through this before it reaches the filesystem.
///
/// 1. [`is_well_formed_local_text`]: the path as text, in either system's syntax (the security
///    rule, the same on every host). A path that is not valid UTF-8 (a legal Unix name) is
///    judged by its lossy text: a replacement character is an ordinary character for the rule,
///    and the bytes of a non-ASCII character can never spell a separator, a dot or a space, so
///    the verdict is the one the bytes would get.
/// 2. [`is_usable_here`]: what this host takes for a full local path (a plain usability filter,
///    which on Windows also reads the prefix as the system will).
fn is_local_absolute(path: &Path) -> bool {
    is_well_formed_local_text(&path.to_string_lossy()) && is_usable_here(path)
}

/// Step two of [`is_local_absolute`]: `path` is a full path with no `..` step as this host reads
/// it (a Windows path is not one on Linux, nor a Unix path on Windows), and on Windows its
/// prefix is a drive.
fn is_usable_here(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Prefix(prefix) => matches!(prefix.kind(), Prefix::Disk(_)),
            _ => true,
        })
}

/// Step one of [`is_local_absolute`], the security rule, made on the text alone so that it gives
/// the same answer on every system: a Unix path from `/` or a Windows one from a drive letter
/// and a separator, with no `..` step and no control character (no install has one, and the path
/// goes into a log line). Windows strips the trailing dots and spaces of a path step, so a step
/// made only of dots and spaces (`.`, `...`, `.. `, `. .`) may name the folder or its parent and
/// is refused as `..` is; a name that merely contains dots or inner spaces (`.steam`, `..foo`,
/// `v1.2`, `Steam Library`) is not. A second separator of either kind after a leading `/` is refused:
/// Windows reads a leading `/` as `\`, so `//server/share` and `/\server\share` are network
/// paths and `/\.\C:` a device path.
fn is_well_formed_local_text(text: &str) -> bool {
    let mut chars = text.chars();
    let rooted = match (chars.next(), chars.next(), chars.next()) {
        (Some('/'), Some(second), _) => second != '/' && second != '\\',
        (Some('/'), None, _) => true,
        (Some(drive), Some(':'), Some('\\' | '/')) => drive.is_ascii_alphabetic(),
        _ => false,
    };
    rooted
        && !text.chars().any(char::is_control)
        && !text
            .split(['/', '\\'])
            .any(|step| !step.is_empty() && step.trim_end_matches(['.', ' ']).is_empty())
}

/// The library folders a `libraryfolders.vdf` lists, in its order: Steam's current format
/// (`"0" { "path" "…" }`) and the old one (`"1" "…"`), backslashes unescaped as Steam writes
/// them on Windows. Text that is not a library list gives none, and so does an entry that is
/// not well formed as a local absolute path in either system's syntax
/// (step one of the rule): such a list is the player's file, but
/// it is not trusted to send the program anywhere. The result is what the list says, the same on
/// every host; [`libraries`] applies the second step (this host's reading) before any of it is
/// looked at, and a caller that looks at these paths itself must do that too.
pub fn library_paths(vdf: &[u8]) -> Vec<PathBuf> {
    let Ok(text) = text(vdf) else {
        return Vec::new();
    };
    // Every key and string of a list this small is charged against this budget.
    let mut budget = crate::Budget::new(4 * MAX_LIBRARY_FILE as usize);
    let Ok(tree) = parse_kv_in(text, &mut budget) else {
        return Vec::new();
    };
    let Some(Kv::Block(list)) = tree
        .get("libraryfolders")
        .or_else(|| tree.get("LibraryFolders"))
    else {
        return Vec::new();
    };
    list.items()
        .iter()
        .filter(|(key, _)| !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|(_, value)| match value {
            Kv::Text(path) => Some(path.as_str()),
            Kv::Block(_) => match value.get("path") {
                Some(Kv::Text(path)) => Some(path.as_str()),
                _ => None,
            },
        })
        .map(unescape)
        .filter(|path| is_well_formed_local_text(path))
        .map(PathBuf::from)
        .take(MAX_LIBRARIES)
        .collect()
}

/// A KeyValues string as written: `\\` is one backslash, `\"` a quote.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some(next @ ('\\' | '"'))) => {
                out.push(next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// The libraries of the Steam folder `root`: itself, then what its library list names (the
/// local ones, see [`library_paths`]).
pub fn libraries(root: &Path) -> Vec<PathBuf> {
    let listed = ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"]
        .iter()
        .find_map(|rel| read_bounded(&root.join(rel), MAX_LIBRARY_FILE))
        .map(|vdf| library_paths(&vdf))
        .unwrap_or_default();
    std::iter::once(root.to_path_buf())
        .chain(
            listed
                .into_iter()
                .filter(|library| is_local_absolute(library)),
        )
        .collect()
}

/// A file's bytes when it is at most `limit` long.
fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

/// Every Dota 2 install in the libraries of the Steam folders `roots`, in their order; an
/// install reached twice (`~/.steam/steam` is often a link to `~/.local/share/Steam`) is
/// listed once. At most [`MAX_LIBRARIES`] different libraries are looked into: a library that
/// several Steam folders list does not use up the allowance twice.
pub fn find_installs(roots: &[PathBuf]) -> Vec<Install> {
    find_game_installs(roots, DOTA_GAME)
}

/// Every install of `spec` in the libraries of the Steam folders `roots`, in their order,
/// deduplicated across symlinks and bounded by [`MAX_LIBRARIES`].
pub fn find_game_installs(roots: &[PathBuf], spec: GameSpec<'_>) -> Vec<Install> {
    if !valid_game_spec(spec) {
        return Vec::new();
    }
    let mut libraries_seen: Vec<PathBuf> = Vec::new();
    let mut found: Vec<Install> = Vec::new();
    let mut real_games: Vec<PathBuf> = Vec::new();
    let libraries = roots
        .iter()
        .take(MAX_LIBRARIES)
        .flat_map(|root| libraries(root));
    for library in libraries {
        let real_library = std::fs::canonicalize(&library).unwrap_or_else(|_| library.clone());
        if libraries_seen.contains(&real_library) {
            continue;
        }
        if libraries_seen.len() == MAX_LIBRARIES {
            break;
        }
        libraries_seen.push(real_library);
        let folder = library
            .join("steamapps")
            .join("common")
            .join(spec.steam_folder);
        let Some(install) = install_at(&folder, spec.game_dir) else {
            continue;
        };
        let real = std::fs::canonicalize(&install.game).unwrap_or_else(|_| install.game.clone());
        if !real_games.contains(&real) {
            real_games.push(real);
            found.push(install);
        }
    }
    found
}

/// The install in `folder` when it holds `game/<game_dir>/pak01_dir.vpk`.
fn install_at(folder: &Path, game_dir: &str) -> Option<Install> {
    let game = folder.join("game").join(game_dir);
    is_package(&game.join(PACKAGE)).then(|| Install {
        folder: folder.to_path_buf(),
        game,
    })
}

/// Whether `path` is a VPK directory file: a file starting with the VPK signature.
fn is_package(path: &Path) -> bool {
    use std::io::Read;
    if !path.is_file() {
        return false;
    }
    let mut head = [0; 4];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok_and(|()| head == VPK_SIGNATURE)
}

/// The install in a folder the player picked: the `dota 2 beta` folder itself, its `game` or
/// `game/dota` folder, the Steam library holding it, that library's `steamapps` or
/// `steamapps/common`, or a Steam folder. None when none of these places holds Dota 2. A
/// relative folder is taken from the working folder, so that the places above it exist (and
/// the folder shown to the player is a whole path).
pub fn install_in(picked: &Path) -> Option<Install> {
    install_for_game_in(picked, DOTA_GAME)
}

/// Like [`install_in`], but searches for any Source 2 game described by `spec`.
pub fn install_for_game_in(picked: &Path, spec: GameSpec<'_>) -> Option<Install> {
    if picked.as_os_str().is_empty() || !valid_game_spec(spec) {
        return None;
    }
    let picked = without_parent_steps(&std::path::absolute(picked).ok()?);
    let up = |levels: usize| -> Option<PathBuf> {
        let mut path = picked.as_path();
        for _ in 0..levels {
            path = path.parent()?;
        }
        Some(path.to_path_buf())
    };
    let candidates = [
        Some(picked.clone()),
        up(1),
        up(2),
        Some(picked.join(spec.steam_folder)),
        Some(picked.join("common").join(spec.steam_folder)),
        Some(
            picked
                .join("steamapps")
                .join("common")
                .join(spec.steam_folder),
        ),
    ];
    candidates
        .into_iter()
        .flatten()
        .find_map(|folder| install_at(&folder, spec.game_dir))
}

fn valid_game_spec(spec: GameSpec<'_>) -> bool {
    is_safe_component(spec.steam_folder) && is_safe_component(spec.game_dir)
}

/// Discovers any Source 2 install at or below `picked` (an install root, its `game` folder, or
/// its `game/<mod>` folder). Checks [`KNOWN_GAMES`] first, then scans `game/*` for packaged
/// mods in sorted order, preferring those with `gameinfo.gi`. The generic scan skips directories
/// with more than 256 entries.
pub fn discover_install_in(picked: &Path) -> Option<GameInstall> {
    if picked.as_os_str().is_empty() {
        return None;
    }
    let picked = without_parent_steps(&std::path::absolute(picked).ok()?);
    // Direct `game/<mod>` folder check first so pointing at e.g. `Deadlock/game/citadel` always
    // selects that exact mod even inside a Steam library containing other games.
    if is_package(&picked.join(PACKAGE))
        && let Some(game_root) = picked.parent()
        && game_root
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("game"))
        && let Some(folder) = game_root.parent()
        && let Some(mod_name) = picked.file_name().and_then(|n| n.to_str())
    {
        return Some(GameInstall {
            folder: folder.to_path_buf(),
            game: picked.clone(),
            game_dir: mod_name.to_owned(),
        });
    }
    for &spec in KNOWN_GAMES {
        if let Some(install) = install_for_game_in(&picked, spec) {
            return Some(GameInstall {
                folder: install.folder,
                game: install.game,
                game_dir: spec.game_dir.to_owned(),
            });
        }
    }
    // Generic fallback for custom Source 2 titles: check `picked/game/<mod>` or `picked/<mod>`.
    let candidates: Vec<(PathBuf, PathBuf)> = [
        Some((picked.clone(), picked.join("game"))),
        picked
            .file_name()
            .filter(|n| n.eq_ignore_ascii_case("game"))
            .and_then(|_| Some((picked.parent()?.to_path_buf(), picked.clone()))),
    ]
    .into_iter()
    .flatten()
    .collect();
    'roots: for (folder, game_root) in candidates {
        let Ok(entries) = std::fs::read_dir(&game_root) else {
            continue;
        };
        let mut mods: Vec<(bool, String, PathBuf)> = Vec::new();
        for (index, entry) in entries.enumerate() {
            if index == MAX_GAME_ENTRIES {
                continue 'roots;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.eq_ignore_ascii_case("core") || !is_package(&path.join(PACKAGE)) {
                continue;
            }
            let has_gameinfo = path.join("gameinfo.gi").is_file();
            mods.push((!has_gameinfo, name, path));
        }
        mods.sort();
        if let Some((_, game_dir, game)) = mods.into_iter().next() {
            return Some(GameInstall {
                folder,
                game,
                game_dir,
            });
        }
    }
    None
}

/// Parses the ordered `SearchPaths` block from a Source 2 `gameinfo.gi` file.
pub fn parse_gameinfo_search_paths(bytes: &[u8]) -> Result<Vec<SearchPathEntry>> {
    if bytes.len() as u64 > MAX_LIBRARY_FILE {
        return Err(malformed(
            "gameinfo",
            format!("{} bytes exceeds {MAX_LIBRARY_FILE}", bytes.len()),
        ));
    }
    let src = decode_text(bytes)?;
    let mut budget = crate::Budget::new(4 * MAX_LIBRARY_FILE as usize);
    let tree = parse_ordered_in(&src, &mut budget)?;
    let Some(gameinfo) = find_block_ci(&tree, "GameInfo") else {
        return Err(malformed("gameinfo", "missing GameInfo block"));
    };
    let Some(fs_block) = find_block_ci(gameinfo, "FileSystem") else {
        return Err(malformed("gameinfo", "missing FileSystem block"));
    };
    let Some(search_paths) = find_block_ci(fs_block, "SearchPaths") else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (kind, value) in search_paths.block().unwrap_or(&[]) {
        if let Some(val) = value.as_str()
            && !kind.is_empty()
            && !val.is_empty()
        {
            out.push(SearchPathEntry {
                kind: kind.clone(),
                value: val.to_owned(),
            });
        }
    }
    Ok(out)
}

fn find_block_ci<'a>(node: &'a Kv, wanted: &str) -> Option<&'a Kv> {
    node.block()?
        .iter()
        .find(|(k, v)| k.eq_ignore_ascii_case(wanted) && v.block().is_some())
        .map(|(_, v)| v)
}

fn is_safe_relative_mount(rel: &str) -> bool {
    if rel.is_empty()
        || rel.len() > MAX_MOUNT_PATH_BYTES
        || rel.starts_with(['/', '\\'])
        || rel.contains(':')
        || rel.chars().any(char::is_control)
    {
        return false;
    }
    rel.split(['/', '\\'])
        .all(|step| !step.is_empty() && !step.trim_end_matches(['.', ' ']).is_empty())
}

fn is_safe_component(component: &str) -> bool {
    !component.contains(['/', '\\']) && is_safe_relative_mount(component)
}

fn expand_language(value: &str, language: &str) -> Option<String> {
    const TOKEN: &str = "*LANGUAGE*";
    let slots = value.matches(TOKEN).count();
    let len = value.len() - slots * TOKEN.len() + slots * language.len();
    (len <= MAX_MOUNT_PATH_BYTES).then(|| value.replace(TOKEN, language))
}

/// Expands parsed `gameinfo.gi` [`SearchPathEntry`] rows into ordered mount directories under
/// `game_root` (the `.../game` directory) without touching the filesystem.
///
/// Honors `Game_UILanguage` / `Game_AudioLanguage` (when `options.language` is set and valid),
/// `Game_LowViolence` (when `options.low_violence` is true), and `Game` entries in exact authored
/// precedence order, skipping unsafe traversal paths and deduplicating identical entries.
pub fn expand_search_paths(
    game_root: &Path,
    entries: &[SearchPathEntry],
    options: MountOptions<'_>,
) -> Vec<PathBuf> {
    let language = options.language.filter(|lang| is_safe_component(lang));
    let mut mounts = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if entry.value.len() > MAX_MOUNT_PATH_BYTES {
            continue;
        }
        let rel = if entry.kind.eq_ignore_ascii_case("Game") {
            Some(entry.value.clone())
        } else if entry.kind.eq_ignore_ascii_case("Game_LowViolence") {
            options.low_violence.then(|| entry.value.clone())
        } else if entry.kind.eq_ignore_ascii_case("Game_UILanguage")
            || entry.kind.eq_ignore_ascii_case("Game_AudioLanguage")
        {
            language.and_then(|lang| expand_language(&entry.value, lang))
        } else {
            None
        };
        let Some(rel) = rel else {
            continue;
        };
        if !is_safe_relative_mount(&rel) {
            continue;
        }
        let mut path = game_root.to_path_buf();
        for part in rel.split(['/', '\\']) {
            path.push(part);
        }
        if seen.insert(path.clone()) {
            mounts.push(path);
        }
    }
    mounts
}

/// Resolves the existing ordered mount directories for `game_dir` (e.g. `.../game/citadel`) using
/// its `gameinfo.gi` `SearchPaths`. Falls back to `[game_dir]` plus a sibling `core` directory if
/// `gameinfo.gi` is absent.
pub fn resolve_gameinfo_mounts(game_dir: &Path, options: MountOptions<'_>) -> Result<Vec<PathBuf>> {
    let game_root = game_dir.parent().unwrap_or(game_dir);
    let root = if game_root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        game_root
    };
    let Ok(real_root) = root.canonicalize() else {
        return Ok(Vec::new());
    };
    let inside_root = |path: &Path| {
        path.canonicalize()
            .ok()
            .filter(|resolved| resolved.starts_with(&real_root))
    };
    let gameinfo = inside_root(&game_dir.join("gameinfo.gi"));
    if let Some(bytes) = gameinfo
        .as_deref()
        .and_then(|path| read_bounded(path, MAX_LIBRARY_FILE))
    {
        let entries = parse_gameinfo_search_paths(&bytes)?;
        let expanded = expand_search_paths(game_root, &entries, options);
        let existing: Vec<PathBuf> = expanded
            .into_iter()
            .filter(|p| inside_root(p).is_some_and(|real| real.is_dir()))
            .collect();
        if !existing.is_empty() {
            return Ok(existing);
        }
    }
    let mut fallback = Vec::new();
    if inside_root(game_dir).is_some_and(|real| real.is_dir()) {
        fallback.push(game_dir.to_path_buf());
    }
    let core = game_root.join("core");
    if core != game_dir && inside_root(&core).is_some_and(|real| real.is_dir()) {
        fallback.push(core);
    }
    Ok(fallback)
}

fn default_steam_roots() -> Vec<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = env("HOME").or_else(|| env("USERPROFILE"));
    let registered: Vec<PathBuf> = match Os::current() {
        Os::Windows => ["ProgramFiles(x86)", "ProgramFiles"]
            .into_iter()
            .filter_map(|name| Some(env(name)?.join("Steam")))
            .collect(),
        Os::Linux | Os::MacOs => Vec::new(),
    };
    steam_roots(Os::current(), home.as_deref(), &registered)
}

/// Resolves the `game/<mod>` folder for `spec`.
///
/// Unlike [`find_game_dir`], an explicit `hint` that does not contain `spec` returns
/// [`Error::NotFound`] rather than silently falling back to another Steam install.
pub fn locate_game_dir(spec: GameSpec<'_>, hint: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = hint {
        return install_for_game_in(path, spec)
            .map(|install| install.game)
            .ok_or_else(|| {
                Error::NotFound(format!(
                    "{} (expected game/{}/{PACKAGE})",
                    path.display(),
                    spec.game_dir
                ))
            });
    }
    let roots = default_steam_roots();
    find_game_installs(&roots, spec)
        .into_iter()
        .next()
        .map(|install| install.game)
        .ok_or_else(|| Error::NotFound(format!("{} install not found", spec.steam_folder)))
}

/// `path` with each `..` step taken out together with the folder it leaves, which is what the
/// step means when no link is in the way: the levels above a folder are then the folders the
/// player sees in a file manager.
fn without_parent_steps(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The `game/dota` folder of a Dota 2 install: the one in `dota_path` when given (any usual level
/// of it, see [`install_in`]), else the first in the libraries of this machine's Steam (its
/// usual places for the user's home; on Windows Program Files: a program that reads the
/// registry passes Steam's own folder to [`steam_roots`] itself).
pub fn find_game_dir(dota_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(install) = dota_path.and_then(install_in) {
        return Some(install.game);
    }
    let roots = default_steam_roots();
    find_installs(&roots)
        .into_iter()
        .next()
        .map(|install| install.game)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A scratch folder of a test's own, removed when it ends.
    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Tree {
            let path =
                std::env::temp_dir().join(format!("heatel-steam-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a scratch folder");
            Tree(path)
        }

        /// A Dota install in the library `library`: its package directory, a few bytes.
        fn dota(&self, library: &Path) -> PathBuf {
            let game = library
                .join("steamapps/common")
                .join(DOTA_FOLDER)
                .join("game/dota");
            fs::create_dir_all(&game).expect("an install");
            fs::write(
                game.join(PACKAGE),
                [&VPK_SIGNATURE[..], &[1, 0, 0, 0]].concat(),
            )
            .expect("a package directory");
            library.join("steamapps/common").join(DOTA_FOLDER)
        }

        /// The library list of the Steam folder `root`, naming `libraries`.
        fn list(&self, root: &Path, libraries: &[&Path]) {
            let mut vdf = String::from("\"libraryfolders\"\n{\n");
            for (n, library) in libraries.iter().enumerate() {
                let path = library.display().to_string().replace('\\', "\\\\");
                vdf.push_str(&format!(
                    "\t\"{n}\"\n\t{{\n\t\t\"path\"\t\t\"{path}\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"570\"\t\t\"1\"\n\t\t}}\n\t}}\n"
                ));
            }
            vdf.push_str("}\n");
            fs::create_dir_all(root.join("steamapps")).expect("steamapps");
            fs::write(root.join("steamapps/libraryfolders.vdf"), vdf).expect("a library list");
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn folders(installs: &[Install]) -> Vec<PathBuf> {
        installs.iter().map(|i| i.folder.clone()).collect()
    }

    #[test]
    fn steam_layouts_find_dota_across_os_libraries() {
        for (name, os, steam_rel, dota_rel) in [
            ("linux", Os::Linux, "home/.local/share/Steam", "games"),
            (
                "flatpak",
                Os::Linux,
                "home/.var/app/com.valvesoftware.Steam/.local/share/Steam",
                "home/.var/app/com.valvesoftware.Steam/.local/share/Steam",
            ),
            (
                "macos",
                Os::MacOs,
                "home/Library/Application Support/Steam",
                "Volumes/External/SteamLibrary",
            ),
        ] {
            let tree = Tree::new(name);
            let home = tree.0.join("home");
            let root = tree.0.join(steam_rel);
            let lib = tree.0.join(dota_rel);
            tree.list(&root, &[&root, &lib]);
            let dota = tree.dota(&lib);
            let found = find_installs(&steam_roots(os, Some(&home), &[]));
            assert_eq!(folders(&found), vec![dota.clone()], "{name}");
            assert_eq!(found[0].game, dota.join("game/dota"), "{name}");
        }
        let tree = Tree::new("windows");
        let registered = tree.0.join("Program Files (x86)/Steam");
        let second = tree.0.join("D/SteamLibrary");
        let third = tree.0.join("E/Games/Steam");
        tree.list(&registered, &[&registered, &second, &third]);
        let dota = tree.dota(&third);
        let home = tree.0.join("home");
        tree.dota(&home.join(".local/share/Steam"));
        let roots = steam_roots(Os::Windows, Some(&home), &[registered]);
        assert_eq!(folders(&find_installs(&roots)), vec![dota]);
    }

    #[cfg(unix)]
    #[test]
    fn an_install_reached_through_a_linked_steam_folder_is_listed_once() {
        let tree = Tree::new("linked");
        let home = tree.0.join("home");
        let root = home.join(".local/share/Steam");
        tree.list(&root, &[&root]);
        tree.dota(&root);
        fs::create_dir_all(home.join(".steam")).expect(".steam");
        std::os::unix::fs::symlink(&root, home.join(".steam/steam")).expect("a link");
        let roots = steam_roots(Os::Linux, Some(&home), &[]);
        assert_eq!(find_installs(&roots).len(), 1);
    }

    #[test]
    fn library_lists_unescape_handle_old_format_reject_damage_and_cap_count() {
        let vdf = list_of(&[
            ("0", Some(r"C:\\Program Files (x86)\\Steam")),
            ("1", Some(r#"D:\\Games\\Steam \"Library\""#)),
        ]);
        assert_eq!(
            library_paths(vdf.as_bytes()),
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r#"D:\Games\Steam "Library""#),
            ]
        );
        let old = br#""LibraryFolders" { "TimeNextStatsReport" "1" "ContentStatsID" "2" "1" "D:\\SteamLibrary" }"#;
        assert_eq!(library_paths(old), vec![PathBuf::from(r"D:\SteamLibrary")]);
        for bad in [
            &b"\xff\xfe not text"[..],
            b"{{{{",
            b"\"other\" { \"0\" \"x\" }",
        ] {
            assert!(library_paths(bad).is_empty(), "{bad:?}");
        }
        let many: Vec<(String, String)> = (0..MAX_LIBRARIES * 2)
            .map(|n| (n.to_string(), format!("/l/{n}")))
            .collect();
        let pairs: Vec<(&str, Option<&str>)> = many
            .iter()
            .map(|(k, p)| (k.as_str(), Some(p.as_str())))
            .collect();
        assert_eq!(
            library_paths(list_of(&pairs).as_bytes()).len(),
            MAX_LIBRARIES
        );
    }

    /// A library list with one block entry per `(key, path)`; a `None` path leaves `"path"` out.
    fn list_of(entries: &[(&str, Option<&str>)]) -> String {
        let mut vdf = String::from("\"libraryfolders\" {");
        for (key, path) in entries {
            match path {
                Some(path) => vdf.push_str(&format!(" \"{key}\" {{ \"path\" \"{path}\" }}")),
                None => vdf.push_str(&format!(" \"{key}\" {{ \"label\" \"x\" }}")),
            }
        }
        vdf.push('}');
        vdf
    }

    #[test]
    fn a_library_list_entry_must_be_a_local_absolute_path() {
        let vdf = list_of(&[
            ("0", Some("games/steam")),
            ("1", Some("../steam")),
            ("2", Some("/games/../../steam")),
            ("3", Some(r"\\server\\share\\steam")),
            ("4", Some("//server/share/steam")),
            ("5", Some(r"\\?\\UNC\\server\\share\\steam")),
            ("6", Some(r"\\.\\C:\\steam")),
            ("7", Some(r"C:steam")),
            ("8", Some(r"\steam")),
            ("9", Some(r"D:\\Games\\..\\steam")),
            ("10", Some("/games/steam")),
            ("11", Some(r"D:\\Games\\Steam")),
            ("12", Some("D:/Games/Steam")),
            // Windows reads a leading `/` as `\`: these are a network and a device path.
            ("13", Some(r"/\\server\\share\\steam")),
            ("14", Some(r"/\\.\\C:\\steam")),
            ("15", Some(r"/\\?\\UNC\\server\\share")),
            // No install is at a path with a control character, which also goes into a log line.
            ("16", Some("/games/ste\u{7}am")),
            ("17", Some("/games/ste\u{1b}[2Jam")),
            ("18", Some("D:\\Games\\Ste\u{1}am")),
            // A step of dots and spaces only: Windows strips them, so it may be `..`.
            ("19", Some(r"C:\\Games\\.. \\steam")),
            ("20", Some(r"C:\\Games\\. .\\steam")),
            ("21", Some(r"C:\\Games\\...\\steam")),
            ("22", Some("/games/.. /steam")),
            ("23", Some("/games/ ../steam")),
            ("24", Some("/games/./steam")),
            // Names that merely contain dots or inner spaces are ordinary.
            ("25", Some("/games/.steam")),
            ("26", Some("/games/..foo/Steam Library/v1.2")),
            ("27", Some(r"D:\\Games\\.steam\\Steam Library")),
        ]);
        assert_eq!(
            library_paths(vdf.as_bytes()),
            vec![
                PathBuf::from("/games/steam"),
                PathBuf::from(r"D:\Games\Steam"),
                PathBuf::from("D:/Games/Steam"),
                PathBuf::from("/games/.steam"),
                PathBuf::from("/games/..foo/Steam Library/v1.2"),
                PathBuf::from(r"D:\Games\.steam\Steam Library"),
            ]
        );
    }

    #[test]
    fn a_library_list_entry_without_a_path_or_with_an_empty_one_or_key_is_skipped() {
        let mut vdf = list_of(&[
            ("0", None),
            ("1", Some("")),
            ("", Some("/games/under/an/empty/key")),
            ("x", Some("/games/under/a/word")),
            ("2", Some("/games/steam")),
        ]);
        vdf.insert_str(vdf.len() - 1, r#" "3" "" "4" "/games/old/style""#);
        assert_eq!(
            library_paths(vdf.as_bytes()),
            vec![
                PathBuf::from("/games/steam"),
                PathBuf::from("/games/old/style")
            ]
        );
    }

    /// The rule judges every path before it reaches the filesystem, not only those of a library
    /// list: a registered Steam folder is held to the text rule too.
    #[test]
    fn a_registered_steam_folder_with_a_mixed_separator_network_form_or_a_control_character_is_no_root()
     {
        let bad = [
            PathBuf::from(r"/\server\share\Steam"),
            PathBuf::from("/steam/ste\u{7}am"),
        ];
        assert_eq!(steam_roots(Os::Linux, None, &bad), Vec::<PathBuf>::new());
    }

    /// A library folder that is not valid UTF-8 is legal on Linux and judged by its lossy text
    /// (the bytes of a non-ASCII character never spell a separator or a dot): an ordinary one
    /// stays, one that would be refused as text is refused all the same.
    #[cfg(unix)]
    #[test]
    fn a_registered_steam_folder_that_is_not_utf8_is_judged_by_its_lossy_text() {
        use std::os::unix::ffi::OsStrExt;
        let named = |bytes: &[u8]| PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
        let ordinary = named(b"/library/\xff/Steam");
        let roots = [
            ordinary.clone(),
            named(b"/library/\xff/../Steam"),
            named(b"/library/\xff/.. /Steam"),
            named(b"/\\\xff\\share"),
        ];
        assert_eq!(steam_roots(Os::Linux, None, &roots), vec![ordinary]);
    }

    #[test]
    fn a_registered_steam_folder_on_the_network_or_with_a_parent_step_is_no_root() {
        let ok = PathBuf::from(if cfg!(windows) { r"C:\Steam" } else { "/steam" });
        let bad = [
            PathBuf::from("steam"),
            PathBuf::from(if cfg!(windows) {
                r"C:\a\..\Steam"
            } else {
                "/a/../steam"
            }),
            PathBuf::from(r"\\server\share\Steam"),
            PathBuf::from(r"\\?\UNC\server\share\Steam"),
        ];
        let registered: Vec<PathBuf> = bad.iter().cloned().chain([ok.clone()]).collect();
        assert_eq!(steam_roots(Os::Windows, None, &registered), vec![ok]);
    }

    #[test]
    fn an_install_in_a_library_after_duplicate_steam_folders_is_still_found() {
        let tree = Tree::new("duplicates");
        let first = tree.0.join("first");
        let second = tree.0.join("second");
        let others: Vec<PathBuf> = (0..40).map(|n| tree.0.join(format!("other-{n}"))).collect();
        let listed: Vec<&Path> = others.iter().map(PathBuf::as_path).collect();
        tree.list(&first, &listed);
        let dota = tree.dota(&second);
        let roots = vec![first.clone(), first.clone(), second];
        assert_eq!(folders(&find_installs(&roots)), vec![dota]);
    }

    #[test]
    fn a_library_list_larger_than_the_bound_is_not_read() {
        let tree = Tree::new("huge");
        let root = tree.0.join("Steam");
        fs::create_dir_all(root.join("steamapps")).expect("steamapps");
        let library = tree.0.join("lib");
        tree.dota(&library);
        let mut vdf = format!(
            "\"libraryfolders\" {{ \"1\" {{ \"path\" \"{}\" }} }}",
            library.display()
        );
        vdf.push_str(&" ".repeat(MAX_LIBRARY_FILE as usize));
        fs::write(root.join("steamapps/libraryfolders.vdf"), vdf).expect("a list");
        assert_eq!(libraries(&root), vec![root.clone()]);
    }

    #[test]
    fn a_picked_folder_finds_the_install_at_any_usual_level() {
        let tree = Tree::new("picked");
        let library = tree.0.join("SteamLibrary");
        let dota = tree.dota(&library);
        for picked in [
            dota.clone(),
            dota.join("game"),
            dota.join("game/dota"),
            library.clone(),
            library.join("steamapps"),
            library.join("steamapps/common"),
        ] {
            let found = install_in(&picked).map(|i| i.folder);
            assert_eq!(found.as_ref(), Some(&dota), "{}", picked.display());
        }
    }

    #[test]
    fn a_folder_without_a_dota_package_directory_is_no_install() {
        let tree = Tree::new("not-dota");
        let fake = tree.0.join("fake/game/dota");
        fs::create_dir_all(&fake).expect("a folder");
        fs::write(fake.join(PACKAGE), b"not a package").expect("a file");
        assert_eq!(install_in(&tree.0.join("fake")), None);
        assert_eq!(install_in(&tree.0), None);
    }

    #[test]
    fn multi_game_discovery_and_strict_hint_locate_deadlock_artifact_and_cs2() {
        let tree = Tree::new("multi-game");
        let library = tree.0.join("SteamLibrary");
        for spec in [DEADLOCK_GAME, ARTIFACT_GAME, CS2_GAME] {
            let game = library
                .join("steamapps/common")
                .join(spec.steam_folder)
                .join("game")
                .join(spec.game_dir);
            fs::create_dir_all(&game).unwrap();
            fs::write(
                game.join(PACKAGE),
                [&VPK_SIGNATURE[..], &[1, 0, 0, 0]].concat(),
            )
            .unwrap();
        }
        let root = tree.0.join("Steam");
        tree.list(&root, &[&library]);

        for spec in [DEADLOCK_GAME, ARTIFACT_GAME, CS2_GAME] {
            let expected_folder = library.join("steamapps/common").join(spec.steam_folder);
            let expected_game = expected_folder.join("game").join(spec.game_dir);
            let found = find_game_installs(std::slice::from_ref(&root), spec);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].game, expected_game);
            assert_eq!(
                locate_game_dir(spec, Some(&expected_folder)).unwrap(),
                expected_game
            );
            assert_eq!(
                locate_game_dir(spec, Some(&expected_game)).unwrap(),
                expected_game
            );
            let discovered = discover_install_in(&expected_folder).unwrap();
            assert_eq!(discovered.game, expected_game);
            assert_eq!(discovered.game_dir, spec.game_dir);
        }

        // Strict hint must report NotFound instead of silently falling back to another game.
        let deadlock_root = library.join("steamapps/common").join(DEADLOCK_FOLDER);
        let err = locate_game_dir(DOTA_GAME, Some(&deadlock_root)).unwrap_err();
        assert!(matches!(err, Error::NotFound(_)), "unexpected error: {err}");
    }

    #[test]
    fn gameinfo_search_paths_expand_in_authored_precedence_and_reject_traversal() {
        let gi = br#"
"GameInfo"
{
    FileSystem
    {
        SearchPaths
        {
            Game_UILanguage     citadel_*LANGUAGE*
            Game_LowViolence    citadel_lv
            Game                citadel
            Game                ../escape
            Game                core
            Mod                 citadel
            LayeredGameRoot     "../game_otherplatforms/etc" [$MOBILE || $ETC_TEXTURES]
        }
    }
}
"#;
        let entries = parse_gameinfo_search_paths(gi).unwrap();
        assert_eq!(entries.len(), 7);
        let root = Path::new("/steam/Deadlock/game");
        assert_eq!(
            expand_search_paths(root, &entries, MountOptions::default()),
            vec![root.join("citadel"), root.join("core")]
        );
        assert_eq!(
            expand_search_paths(
                root,
                &entries,
                MountOptions {
                    language: Some("russian"),
                    low_violence: true,
                }
            ),
            vec![
                root.join("citadel_russian"),
                root.join("citadel_lv"),
                root.join("citadel"),
                root.join("core"),
            ]
        );
        // Language containing path traversal is ignored safely.
        assert_eq!(
            expand_search_paths(
                root,
                &entries,
                MountOptions {
                    language: Some("../etc"),
                    low_violence: false,
                }
            ),
            vec![root.join("citadel"), root.join("core")]
        );

        let tree = Tree::new("gameinfo-mounts");
        let game_root = tree.0.join("game");
        fs::create_dir_all(game_root.join("citadel_russian")).unwrap();
        fs::create_dir_all(game_root.join("citadel")).unwrap();
        fs::create_dir_all(game_root.join("core")).unwrap();
        fs::write(game_root.join("citadel/gameinfo.gi"), gi).unwrap();
        let mounts = resolve_gameinfo_mounts(
            &game_root.join("citadel"),
            MountOptions {
                language: Some("russian"),
                low_violence: true, // citadel_lv absent on disk -> skipped
            },
        )
        .unwrap();
        assert_eq!(
            mounts,
            vec![
                game_root.join("citadel_russian"),
                game_root.join("citadel"),
                game_root.join("core"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn gameinfo_mounts_skip_directories_linked_outside_the_game_root() {
        let tree = Tree::new("gameinfo-linked-mount");
        let game_root = tree.0.join("game");
        let mod_dir = game_root.join("mod");
        let outside = tree.0.join("outside");
        fs::create_dir_all(&mod_dir).unwrap();
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, game_root.join("outside")).unwrap();
        fs::write(
            mod_dir.join("gameinfo.gi"),
            b"GameInfo { FileSystem { SearchPaths { Game outside Game mod } } }",
        )
        .unwrap();
        assert_eq!(
            resolve_gameinfo_mounts(&mod_dir, MountOptions::default()).unwrap(),
            vec![mod_dir]
        );
    }

    #[test]
    fn game_spec_rejects_paths_as_steam_folder_names() {
        let tree = Tree::new("game-spec-outside-library");
        let common = tree.0.join("steamapps/common");
        let outside = tree.0.join("steamapps/outside/game/mod");
        fs::create_dir_all(&common).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join(PACKAGE), VPK_SIGNATURE).unwrap();
        let spec = GameSpec {
            steam_folder: "../outside",
            game_dir: "mod",
        };
        assert!(find_game_installs(std::slice::from_ref(&tree.0), spec).is_empty());
    }
}
