//! Soundscape manifests, script definitions (with nested soundscapes, volume scaling, and work
//! limits), and placed world soundscape entities. No input panics.
#![no_main]

use heatel::fuzzing::files;
use heatel::keyvalues::text;
use heatel::sound::soundscapes::{manifest_files, placed_soundscapes, read_soundscapes};
use heatel::{Budget, kv3};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = text(data) {
        let _ = manifest_files(raw);
    }
    let parts = files::split(data);
    let texts: Vec<&str> = parts
        .iter()
        .take(20)
        .filter_map(|(_, bytes)| text(bytes).ok())
        .collect();
    if !texts.is_empty() {
        let scapes = read_soundscapes(&texts);
        for scape in scapes.iter().iter().take(16) {
            let _ = scapes.get(&scape.name);
            for entry in &scape.entries {
                let _ = entry.waves();
                let _ = entry.is_omitted(&[]);
            }
        }
    }
    let mut budget = Budget::new(4 << 20);
    if let Ok(doc) =
        kv3::decode_in(data, &mut budget).or_else(|_| kv3::parse_text_in(data, &mut budget))
    {
        let entities = match &doc.root {
            kv3::Value::Array(items) => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let _ = placed_soundscapes(entities);
    }
});
