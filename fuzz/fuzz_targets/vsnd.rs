//! A `vsnd_c` sound, the audio file made of it and its lip sync: no input panics, and every
//! phoneme read runs forwards.
#![no_main]

use heatel::Sound;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(sound) = Sound::parse(data, &mut heatel::Budget::default()) {
        let bytes = sound.file();
        if let Some(graph) = sound.container() {
            assert!(
                graph
                    .control
                    .get("_class")
                    .and_then(heatel::kv3::Value::as_str)
                    .is_some()
            );
            assert_eq!(sound.samples(), 0);
            assert_eq!(&*bytes, data);
        }
    }
    if let Ok(lipsync) = heatel::sound::Lipsync::parse(data, &mut heatel::Budget::default()) {
        assert!(lipsync.phonemes.iter().all(|p| p.start <= p.end));
    }
});
