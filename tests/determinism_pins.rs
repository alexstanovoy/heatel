//! Output digests for fixed inputs. To print the observed digests, set
//! HEATEL_PRINT_PINS=1 and run this test with --nocapture (and --ignored for the fixture suites).

use std::collections::BTreeMap;
use std::fmt::Write;

#[path = "support/source2_conformance.rs"]
mod conformance;
#[path = "../src/vpk/digest.rs"]
mod digest;
#[path = "support/determinism/dota.rs"]
mod dota;
#[path = "common/kv3.rs"]
mod kv3_wire;
#[path = "support/determinism/projection.rs"]
mod projection;
#[path = "support/determinism/s2v.rs"]
mod s2v;
#[path = "support/determinism/synthetic.rs"]
mod synthetic;
#[path = "support/wire_builders.rs"]
mod wire;

const TABLE: &str = include_str!("support/determinism/pins.tsv");
const GROUPS: [&str; 3] = ["synthetic", "dota-6997", "s2v"];
type Outputs = Vec<(&'static str, Vec<u8>)>;

#[test]
fn pinned_output_revision() {
    check_output_revision(TABLE);
}

fn check_output_revision(table: &str) {
    let revision = table
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("OUTPUT_REV\t"))
        .and_then(|value| value.parse::<u32>().ok())
        .expect("OUTPUT_REV header in pins.tsv");
    assert_eq!(
        heatel::OUTPUT_REV,
        revision,
        "review the pinned outputs for this revision with HEATEL_PRINT_PINS=1 and --nocapture"
    );
}

#[test]
#[should_panic(expected = "unknown pin group")]
fn pin_check_rejects_rows_in_unknown_groups() {
    let table = format!(
        "OUTPUT_REV\t{}\nother/file.bin\t{}\n",
        heatel::OUTPUT_REV,
        "a".repeat(64)
    );
    Pins::new("synthetic").check_table(&table);
}

#[test]
#[should_panic(expected = "review the pinned outputs for this revision")]
fn fixture_pin_checks_verify_the_output_revision() {
    let table = format!("OUTPUT_REV\t{}\n", heatel::OUTPUT_REV ^ 1);
    Pins::new("s2v").check_table(&table);
}

#[test]
fn synthetic_outputs_are_bit_exact() {
    let mut pins = Pins::new("synthetic");
    for produce in synthetic::FIXTURES {
        let first = produce();
        let second = produce();
        assert_eq!(first.len(), second.len());
        for ((name, a), (other, b)) in first.into_iter().zip(second) {
            assert_eq!(name, other);
            assert!(a == b, "{name}: repeated exports produced different bytes");
            pins.add(name, a);
        }
    }
    pins.check();
}

#[test]
#[ignore = "requires the Dota 2 build 6997 package tree (HEATEL_DOTA_PATH)"]
fn dota_6997_outputs_are_bit_exact() {
    let mut pins = Pins::new("dota-6997");
    dota::run(&mut pins);
    pins.check();
}

#[test]
#[ignore = "requires the Source2Viewer fixture cache (tools/fetch_s2v_fixtures.sh)"]
fn s2v_outputs_are_bit_exact() {
    let mut pins = Pins::new("s2v");
    s2v::run(&mut pins);
    pins.check();
}

struct Pins {
    group: &'static str,
    observed: BTreeMap<&'static str, String>,
}

impl Pins {
    fn new(group: &'static str) -> Self {
        Self {
            group,
            observed: BTreeMap::new(),
        }
    }

    fn add(&mut self, name: &'static str, bytes: Vec<u8>) {
        assert!(!bytes.is_empty(), "{name}: empty output");
        let mut hex = String::with_capacity(64);
        for byte in digest::Sha256::hash(&bytes) {
            write!(hex, "{byte:02x}").unwrap();
        }
        assert!(
            self.observed.insert(name, hex).is_none(),
            "duplicate pin {name}"
        );
    }

    fn check(self) {
        self.check_table(TABLE);
    }

    fn check_table(self, table: &str) {
        if std::env::var("HEATEL_PRINT_PINS").as_deref() == Ok("1") {
            for (name, digest) in &self.observed {
                println!("\nPIN\t{}/{name}\t{digest}", self.group);
            }
        }
        check_output_revision(table);
        let mut groups = pin_groups(table);
        let expected = groups.remove(self.group).expect("pin group has no rows");
        let mut differences = Vec::new();
        for (&name, digest) in &self.observed {
            if expected.get(name).copied() != Some(digest.as_str()) {
                differences.push(format!(
                    "{name}: expected {}, got {digest}",
                    expected.get(name).copied().unwrap_or("<missing pin>")
                ));
            }
        }
        for name in expected
            .keys()
            .filter(|name| !self.observed.contains_key(*name))
        {
            differences.push(format!("{name}: missing output"));
        }
        assert!(
            differences.is_empty(),
            "{} pins at OUTPUT_REV {}:\n{}",
            self.group,
            heatel::OUTPUT_REV,
            differences.join("\n")
        );
    }
}

fn pin_groups(table: &str) -> BTreeMap<&str, BTreeMap<&str, &str>> {
    let mut groups = BTreeMap::<_, BTreeMap<_, _>>::new();
    for line in table.lines().skip(1) {
        let (path, digest) = line.split_once('\t').expect("pin path and digest");
        let (group, name) = path.split_once('/').expect("pin group and name");
        assert!(GROUPS.contains(&group), "unknown pin group {group}");
        assert!(!name.is_empty(), "empty pin name in group {group}");
        assert!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "invalid SHA-256 for {path}"
        );
        assert!(
            groups
                .entry(group)
                .or_default()
                .insert(name, digest)
                .is_none(),
            "duplicate table pin {path}"
        );
    }
    groups
}
