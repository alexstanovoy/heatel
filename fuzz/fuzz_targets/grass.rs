//! A procedural grass file (`.vgrass`): its materials, layers and tiles. No input panics; every
//! tile it keeps has a finite transform and finite heights.
#![no_main]

use heatel::Budget;
use heatel::world::GrassFile;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(grass) = GrassFile::read(data, &mut Budget::with_limit("fuzz", 64 << 20)) else {
        return;
    };
    for tile in grass.layers.iter().flat_map(|layer| &layer.tiles) {
        assert!(tile.transform.as_flattened().iter().all(|v| v.is_finite()));
        assert!(tile.height.iter().all(|h| h.is_finite()));
    }
});
