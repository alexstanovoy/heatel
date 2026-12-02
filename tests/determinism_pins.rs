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
type Outputs = Vec<(&'static str, Vec<u8>)>;

#[test]
fn pinned_output_revision() {
    let revision = TABLE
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
        if std::env::var("HEATEL_PRINT_PINS").as_deref() == Ok("1") {
            for (name, digest) in &self.observed {
                println!("\nPIN\t{}/{name}\t{digest}", self.group);
            }
        }
        let prefix = format!("{}/", self.group);
        let mut expected = BTreeMap::new();
        for line in TABLE
            .lines()
            .skip(1)
            .filter(|line| line.starts_with(&prefix))
        {
            let (name, digest) = line[prefix.len()..]
                .split_once('\t')
                .expect("name and digest");
            assert!(
                expected.insert(name, digest).is_none(),
                "duplicate table pin {name}"
            );
        }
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
