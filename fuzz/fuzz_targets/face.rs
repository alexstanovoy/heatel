//! Binary or text KV3 for a morph atlas and choreography, and text phoneme tables.
#![no_main]

use heatel::face::{MorphSet, PhonemeTable, Scene};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut budget = heatel::Budget::new(2 << 20);
    let doc = if heatel::kv3::is_kv3(data) {
        heatel::kv3::decode_in(data, &mut budget)
    } else {
        heatel::kv3::parse_text_in(data, &mut budget)
    };
    if let Ok(doc) = doc {
        if let Ok(set) = MorphSet::read_in(&doc.root, "atlas", &mut budget) {
            let atlas: Vec<u8> = (0..16 * 16 * 4).map(|i| data[i % data.len()]).collect();
            if let Ok(targets) = set.targets_in(&atlas, (16, 16), 64, &mut budget) {
                for t in targets {
                    assert!(
                        t.positions
                            .iter()
                            .chain(&t.normals)
                            .flatten()
                            .all(|v| v.is_finite())
                    );
                }
            }
        }
        let _ = Scene::read(&doc.root);
    }
    let _ = PhonemeTable::parse(data);
});
