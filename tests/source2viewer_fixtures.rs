//! Interoperability cases against the pinned Source2Viewer and ValvePak repositories.
//! Populate the cache with `tools/fetch_s2v_fixtures.sh` before running the ignored tests.

use heatel::{Resource, kv3::Value};
use std::{fs, path::PathBuf};

#[path = "source2viewer/animation.rs"]
mod animation;
#[path = "source2viewer/audio.rs"]
mod audio;
#[path = "support/source2_conformance.rs"]
mod conformance;
#[path = "source2viewer/material.rs"]
mod material;
#[path = "source2viewer/model.rs"]
mod model;
#[path = "source2viewer/panorama.rs"]
mod panorama;
#[path = "source2viewer/particle.rs"]
mod particle;
#[path = "source2viewer/resource.rs"]
mod resource;
#[path = "source2viewer/texture.rs"]
mod texture;
#[path = "source2viewer/valvepak.rs"]
mod valvepak;
#[path = "source2viewer/world.rs"]
mod world;

pub(crate) fn cache_root() -> PathBuf {
    std::env::var_os("HEATEL_S2V_FIXTURES_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("temp/s2v-fixtures"))
}

pub(crate) fn vrf_path(relative: &str) -> PathBuf {
    cache_root().join("vrf").join(relative)
}

pub(crate) fn vrf(relative: &str) -> Vec<u8> {
    let path = vrf_path(relative);
    fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "Cannot read Source2Viewer fixture {}: {error}. Run tools/fetch_s2v_fixtures.sh",
            path.display()
        )
    })
}

fn parsed<'a>(fixture: &str, bytes: &'a [u8]) -> Resource<'a> {
    Resource::parse(bytes).unwrap_or_else(|error| panic!("{fixture}: resource envelope: {error}"))
}

fn data(fixture: &str) -> Value {
    let bytes = vrf(fixture);
    parsed(fixture, &bytes)
        .data()
        .unwrap_or_else(|| panic!("{fixture}: requires decoded DATA"))
        .unwrap_or_else(|error| panic!("{fixture}: DATA: {error}"))
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_resource_envelopes_for_every_pinned_compiled_asset() {
    let compiled = include_str!("../tools/s2v_fixtures.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter_map(|(_, path)| path.strip_prefix("vrf/"))
        .filter(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|name| name.ends_with("_c"))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        compiled.len(),
        186,
        "compiled resources at the pinned VRF revision"
    );

    let mut failures = Vec::new();
    for fixture in compiled {
        let bytes = vrf(fixture);
        let resource = match Resource::parse(&bytes) {
            Ok(resource) => resource,
            Err(error) => {
                failures.push(format!("{fixture}: {error}"));
                continue;
            }
        };
        // Locate DATA by FourCC even when its native payload requires a standalone reader.
        if resource.block(b"DATA").is_none() {
            failures.push(format!("{fixture}: missing DATA block"));
        }
    }
    assert!(
        failures.is_empty(),
        "pinned resource envelopes:\n{}",
        failures.join("\n")
    );
}

fn package_member(fixture: &str, member: &str) -> Vec<u8> {
    let source = heatel::DirSource::new(vrf_path(""));
    let package = heatel::Vpk::open(&source, fixture)
        .unwrap_or_else(|error| panic!("{fixture}: VPK directory: {error}"));
    package
        .read_file(&source, member)
        .unwrap_or_else(|error| panic!("{fixture}::{member}: {error}"))
}
