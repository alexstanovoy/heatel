//! The presentation readers of a resource: sound events, response rules and a particle's control
//! point configurations, whichever kind of file the input is. No input panics.
#![no_main]

use heatel::Resource;
use heatel::panorama::{
    SourceKind, layout_from_kv3, layout_from_resource, parse_css_in, read_layout_in, read_style_in,
    source_from_resource, style_from_resource,
};
use heatel::particle::control_point_configurations;
use heatel::sound::read_sound_events;
use heatel::talker::read_response_rules;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut budget = heatel::Budget::new(4 << 20);
    let _ = read_layout_in(data, &mut budget);
    let _ = read_style_in(data, &mut budget);
    if let Ok(css) = std::str::from_utf8(data) {
        let _ = parse_css_in(css, &mut budget);
    }
    if let Ok(doc) = heatel::kv3::decode_in(data, &mut budget) {
        let _ = layout_from_kv3(&doc.root, &mut budget);
    }
    let Ok(resource) = Resource::parse(data) else {
        return;
    };
    let mut budget = heatel::Budget::new(4 << 20);
    let _ = layout_from_resource(&resource, &mut budget);
    let _ = style_from_resource(&resource, &mut budget);
    for kind in [
        SourceKind::JavaScript,
        SourceKind::TypeScript,
        SourceKind::Svg,
    ] {
        let _ = source_from_resource(&resource, kind, &mut budget);
    }
    let _ = read_sound_events(&resource, &mut heatel::Budget::default());
    let _ = read_response_rules(&resource, &mut heatel::Budget::default());
    let _ = control_point_configurations(&resource);
});
