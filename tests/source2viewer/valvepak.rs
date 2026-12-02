//! ValvePak PackageTest, EntryPathTest, and MultiChunkWriteTest cases.

use heatel::{DirSource, SliceSource, Vpk, read_from};

use super::cache_root;

#[path = "../support/wire_builders.rs"]
mod wire;

fn source() -> DirSource {
    DirSource::new(cache_root().join("valvepak"))
}

fn bytes(fixture: &str) -> Vec<u8> {
    let path = cache_root().join("valvepak").join(fixture);
    std::fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "{}: {error}. Run tools/fetch_s2v_fixtures.sh",
            path.display()
        )
    })
}

fn open(fixture: &str) -> Vpk {
    Vpk::open(&source(), fixture).unwrap_or_else(|error| {
        panic!("{fixture}: {error}. Run tools/fetch_s2v_fixtures.sh if the cache is missing")
    })
}

const V2_MEMBERS: &[(&str, usize, u32)] = &[
    ("kitten.jpg", 16_361, 0x9c80_0116),
    ("steammessages_base.proto", 2563, 0x75ce_8e50),
    ("steammessages_clientserver.proto", 39_177, 0x8551_debc),
];

fn assert_v2_members(fixture: &str, archive: u16) {
    let package = open(fixture);
    assert_eq!(package.len(), V2_MEMBERS.len(), "{fixture}: entry count");
    for &(path, length, crc) in V2_MEMBERS {
        let entry = package
            .get(path)
            .unwrap_or_else(|| panic!("{fixture}: {path}"));
        assert_eq!(entry.archive_index(), archive, "{fixture}: {path} storage");
        let data = package.read(&source(), entry).unwrap_or_else(|error| {
            panic!("{fixture}: {path} must extract from archive {archive}: {error}")
        });
        assert_eq!(data.len(), length, "{fixture}: {path} extracted length");
        assert_eq!(
            crc32fast::hash(&data),
            crc,
            "{fixture}: {path} extracted CRC32"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_v1_extensionless_and_space_paths() {
    let package = open("broken_dir.vpk");
    assert_eq!(package.len(), 6);
    for (path, size, crc) in [
        ("test", 39, 0x0ba1_44cc),
        ("folder with space/test", 41, 0xbf10_8706),
        ("folder with space/space_extension. txt", 30, 0x0932_1fc0),
        ("folder with space/file name with space.txt", 9, 0x76d9_1432),
    ] {
        let entry = package
            .get(path)
            .unwrap_or_else(|| panic!("broken_dir.vpk: {path}"));
        assert_eq!(entry.path(), path);
        let extracted = package
            .read(&source(), entry)
            .expect("VPK v1 archive member");
        assert_eq!(extracted.len(), size, "{path} size");
        assert_eq!(crc32fast::hash(&extracted), crc, "{path} contents");
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_v2_inline_extraction() {
    assert_v2_members("test_single.vpk", 0x7fff);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_v2_numbered_extraction() {
    assert_v2_members("test_dir.vpk", 0);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_numbered_extraction_without_dir_suffix() {
    assert_v2_members("test_without_suffix.vpk", 0);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_index_original_filename_with_extra_suffix() {
    let package = open("vpk_file_not_ending_in_vpk.vpk.0123456789abc");
    assert_eq!(
        package.get("kitten.jpg").map(|entry| entry.crc()),
        Some(0x9c80_0116)
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_preload_precedes_inline_data() {
    let package = open("preload.vpk");
    let entry = package.get("lorem.txt").expect("preloaded member");
    assert_eq!(entry.preload().len(), 56);
    assert_eq!(entry.archive_index(), 0x7fff);
    assert_eq!(entry.archive_len(), 588);
    let result = package
        .read(&source(), entry)
        .expect("preload plus inline bytes");
    assert_eq!(result.len(), 644);
    assert_eq!(&result[..56], entry.preload());
    assert_eq!(crc32fast::hash(&result), 0xf2ca_fa54);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_resolves_two_different_numbered_chunks() {
    // Move one of the pinned archive's members to part 001 in memory, keeping its CRC.
    let mut directory = bytes("test_dir.vpk");
    let original_chunk = bytes("test_000.vpk");
    let name = b"kitten\0";
    let record = directory
        .windows(name.len())
        .position(|field| field == name)
        .expect("kitten record")
        + name.len();
    directory[record + 6..record + 8].copy_from_slice(&1u16.to_le_bytes());
    let mut source = SliceSource::default();
    source.insert("test_001.vpk", original_chunk[..16_361].to_vec());
    source.insert("test_000.vpk", original_chunk);
    source.insert("test_dir.vpk", directory);
    let package = Vpk::open(&source, "test_dir.vpk").expect("two-part directory");
    for (path, length, crc) in V2_MEMBERS {
        let entry = package.get(path).expect("member in two-part directory");
        assert_eq!(entry.archive_index(), u16::from(*path == "kitten.jpg"));
        let data = package
            .read(&source, entry)
            .expect("member from its numbered part");
        assert_eq!(data.len(), *length, "{path}");
        assert_eq!(crc32fast::hash(&data), *crc, "{path}");
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_normalizes_mixed_backslashes() {
    let package = open("platform_misc_dir.vpk");
    for path in [
        "addons/chess/chess.vdf",
        "addons\\chess\\chess.vdf",
        "addons/chess\\chess.vdf",
    ] {
        assert_eq!(
            package.get(path).map(|entry| entry.crc()),
            Some(0xa411_5395),
            "{path}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_normalizes_leading_separators() {
    let package = open("platform_misc_dir.vpk");
    for path in ["/addons/chess/chess.vdf", "\\addons/chess/chess.vdf"] {
        assert_eq!(
            package.get(path).map(|entry| entry.crc()),
            Some(0xa411_5395),
            "platform_misc_dir.vpk: {path} must resolve within the archive root"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_case_insensitive_lookup() {
    let package = open("platform_misc_dir.vpk");
    for path in [
        "ADDONS\\chess\\chess.vdf",
        "addons/CHESS/chess.vdf",
        "addons/chess/chess.VDF",
    ] {
        assert_eq!(
            package.get(path).map(|entry| entry.crc()),
            Some(0xa411_5395),
            "platform_misc_dir.vpk: ordinal case-insensitive lookup for {path}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_caller_order_controls_mount_precedence() {
    // A synthetic overlay package shadows one pinned ValvePak member with the same path.
    let member = "kitten.jpg";
    let authored = b"test override";
    let (overlay, _) = wire::vpk_v1(&[(member, authored.to_vec())]);
    let mut source = SliceSource::default();
    source.insert("overlay.vpk", overlay);
    source.insert("test_single.vpk", bytes("test_single.vpk"));
    let overlay = Vpk::open(&source, "overlay.vpk").expect("override package");
    let base = Vpk::open(&source, "test_single.vpk").expect("fallback package");
    assert_eq!(
        read_from(&source, &[&overlay, &base], member).expect("override first"),
        authored
    );
    let reversed = read_from(&source, &[&base, &overlay], member).expect("fallback first");
    assert_eq!(crc32fast::hash(&reversed), 0x9c80_0116);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_rejects_invalid_directory_terminator() {
    let mut source = SliceSource::default();
    source.insert("invalid_terminator.vpk", bytes("invalid_terminator.vpk"));
    assert!(
        Vpk::open(&source, "invalid_terminator.vpk").is_err(),
        "a record must end with 0xffff"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_checks_member_crc_on_read() {
    let mut payload = bytes("test_single.vpk");
    let tree_size = u32::from_le_bytes(payload[8..12].try_into().expect("tree length")) as usize;
    payload[28 + tree_size] ^= 1;
    let mut source = SliceSource::default();
    source.insert("test_single.vpk", payload);
    let package =
        Vpk::open(&source, "test_single.vpk").expect("directory unaffected by member mutation");
    let error = package
        .read_file(&source, "kitten.jpg")
        .expect_err("changed member must fail its CRC");
    assert!(
        matches!(error, heatel::Error::Crc { .. }),
        "entry CRC diagnostic: {error}"
    );
}

fn assert_invalid_footer(fixture: &str, oracle: &str) {
    let mut source = SliceSource::default();
    source.insert(fixture, bytes(fixture));
    assert!(
        Vpk::open(&source, fixture).is_err(),
        "{fixture}: package was accepted despite the {oracle} failure reported by ValvePak's verifier"
    );
}

// Import currently has only open/read and CRC. These cases exercise the missing verification
// at the package boundary, where a verification API can replace open after it is available.
#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_rejects_invalid_tree_md5() {
    assert_invalid_footer("bad_hash_a.vpk", "directory tree MD5");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_rejects_invalid_archive_md5_table_digest() {
    assert_invalid_footer("bad_hash_b.vpk", "archive MD5 table digest");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_rejects_invalid_whole_file_md5() {
    assert_invalid_footer("bad_hash_c.vpk", "whole file MD5");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_rejects_invalid_rsa_signature() {
    assert_invalid_footer("bad_signature.vpk", "RSA signature");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave2_vpk_checks_archive_chunk_md5_beyond_member_crc() {
    let fixture = "fall_2025_rewardfx.vpk";
    let mut package = bytes(fixture);
    let tree_size = u32::from_le_bytes(package[8..12].try_into().expect("tree length")) as usize;
    // Alter the inline payload without altering the tree or any of its footer digests.
    package[28 + tree_size] ^= 1;
    let mut source = SliceSource::default();
    source.insert(fixture, package);
    let result = Vpk::open(&source, fixture).and_then(|package| {
        package.read_file(&source, "maps/scenes/fall_2025_rewardfx/world.vwrld_c")
    });
    assert!(
        result.is_err(),
        "{fixture}: an intact member was accepted from an inline payload whose archive chunk MD5 fails"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_cs2_extended_signature_container_extracts() {
    let fixture = "cs2_new_signature_actually_signed.vpk";
    let package = open(fixture);
    assert_eq!(package.len(), 7, "CS2 extended signature container index");
    let data = package
        .read_file(
            &source(),
            "maps/ui/csgo_ui_particle_scene_panel_empty.vmap_c",
        )
        .expect("CS2 extended signature container inline map");
    assert_eq!(crc32fast::hash(&data), 0xf6b7_b44e);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_vpk_modern_blake3_container_extracts_every_member() {
    let fixture = "monster_hunter_dashboard_balek3_chunk_hash.vpk";
    let package = open(fixture);
    assert_eq!(package.len(), 13, "{fixture}: package member count");
    for entry in package.entries() {
        let data = package
            .read(&source(), entry)
            .unwrap_or_else(|error| panic!("{fixture}::{}: {error}", entry.path()));
        assert_eq!(
            data.len() as u64,
            entry.size(),
            "{fixture}::{}",
            entry.path()
        );
    }
}
