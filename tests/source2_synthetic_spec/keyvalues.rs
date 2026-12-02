use heatel::keyvalues::{Kv, parse_ordered};
use heatel::kv3::{self, Value};
use heatel::{Resource, world::EntityLump};
use std::fmt::Write;

use crate::fixture::{K, kv3_file, s};
use crate::wire::{resource, words};

const TEXT_KV3_HEADER: &str = "<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->";

#[test]
fn synthetic_wave1_kv3_accepts_escaped_single_quote_in_double_quoted_value() {
    let text = br#"{ prompt = "Don\'t close the gate" }"#;
    let doc = kv3::parse_text(text).expect("Source 2 KV3 accepts an escaped apostrophe");
    assert_eq!(
        doc.root.get("prompt").and_then(Value::as_str),
        Some("Don't close the gate")
    );
}

#[test]
fn synthetic_wave2_kv3_decodes_multiline_hex_blob() {
    let text = br#"{
        payload = #[
            00 08 FE
            FF 80
        ]
    }"#;
    let doc = kv3::parse_text(text).expect("KV3 #[ ] is a hexadecimal binary blob");
    assert_eq!(
        doc.root.get("payload").and_then(Value::as_blob),
        Some([0, 8, 254, 255, 128].as_slice())
    );
}

#[test]
fn synthetic_wave2_kv3_preserves_text_format_guid_in_binary_byte_order() {
    let text = format!("{TEXT_KV3_HEADER}\n{{ answer = 42 }}");
    let doc = kv3::parse_text(text.as_bytes()).expect("valid text KV3 header");
    assert_eq!(
        doc.format,
        [
            0x7c, 0x16, 0x12, 0x74, 0xe9, 0x06, 0x98, 0x46, 0xaf, 0xf2, 0xe6, 0x3e, 0xb5, 0x90,
            0x37, 0xe7,
        ],
        "the format GUID from the text header must match its binary representation"
    );
}

#[test]
fn synthetic_wave2_kv3_binary_resource_flag_remains_distinct_from_plain_string() {
    const PATH: &str = "materials/test/paint.vtex";
    let plain = kv3_file(&s(PATH));
    let type_offset = 4 + 16 + 16 + 4 + PATH.len() + 1;
    let mut flagged = plain.clone();
    flagged[type_offset] |= 0x80;
    flagged.insert(type_offset + 1, 1); // Legacy RESOURCE flag bit
    let flagged = kv3::decode(&flagged).expect("legacy KV3 resource reference");
    let plain = kv3::decode(&plain).expect("legacy KV3 plain string");
    assert_ne!(
        flagged, plain,
        "a resource-flagged KV3 string carries a dependency absent from a plain string"
    );
}

#[test]
fn synthetic_wave2_kv3_binary_typed_array_retains_shared_element_type() {
    let numbers = [4i64, 19];
    let plain = kv3_file(&K::Arr(numbers.map(K::Int).to_vec()));
    let mut typed = plain[..40].to_vec(); // Magic, two GUIDs and an empty string table
    typed.push(10); // ARRAY_TYPED
    typed.extend(words(&[numbers.len() as u32]));
    typed.push(3); // INT64
    typed.extend(numbers.into_iter().flat_map(i64::to_le_bytes));
    typed.extend(words(&[u32::MAX])); // Legacy trailer
    let typed = kv3::decode(&typed).expect("legacy KV3 homogeneous int64 array");
    let plain = kv3::decode(&plain).expect("legacy KV3 untyped array");
    assert_ne!(
        typed, plain,
        "a homogeneous binary array must retain its declared element type"
    );
}

#[test]
fn synthetic_wave2_kv3_resource_dispatches_text_in_compiled_data() {
    let text = format!(
        r#"{TEXT_KV3_HEADER}
        {{
            m_entityKeyValues = [
                {{ keyValues3Data = {{ version = 1 values = {{ classname = "info_target" }} }} }}
            ]
            m_childLumps = []
        }}"#
    );
    let bytes = resource(&[(b"DATA", text.into_bytes())]);
    let parsed = Resource::parse(&bytes).expect("entity resource envelope");
    let entities = EntityLump::read(&parsed).expect("compiled vents DATA may contain text KV3");
    assert_eq!(
        entities.entities[0]
            .get("classname")
            .and_then(Value::as_str),
        Some("info_target")
    );
}

#[test]
fn synthetic_wave1_kv1_preserves_literal_backslash_binding() {
    // VCFG's default KV1 dialect treats this backslash as a literal key name.
    let text = r#""bindings" { "\" "toggleconsole" "F1" "help" }"#;
    let tree =
        parse_ordered(text).expect("default KV1 escape mode accepts a literal backslash key");
    assert_eq!(
        tree.get("bindings")
            .and_then(|bindings| bindings.get("\\"))
            .and_then(Kv::as_str),
        Some("toggleconsole")
    );
}

#[test]
fn synthetic_wave1_kv1_ordered_reads_large_item_definitions() {
    const ITEMS: usize = 16_384;
    let description = "Generated item description. ".repeat(37);
    let mut text = String::from("\"items_game\" { \"items\" {\n");
    for item in 0..ITEMS {
        writeln!(text, "\"{item}\" {{ \"description\" \"{description}\" }}")
            .expect("write KV1 item");
    }
    text.push_str("} }");

    assert!(
        text.len() > 16 << 20,
        "document should exercise the legacy file limit"
    );
    let tree = parse_ordered(&text).expect("a well-formed item document over 16 MiB must import");
    let records = tree
        .get("items_game")
        .and_then(|root| root.get("items"))
        .and_then(Kv::block)
        .expect("item records");
    assert_eq!(records.len(), ITEMS);
    let (name, last) = records.last().expect("last item");
    assert_eq!(name, &(ITEMS - 1).to_string());
    assert_eq!(
        last.get("description").and_then(Kv::as_str),
        Some(description.as_str())
    );
}

#[test]
fn synthetic_wave2_kv1_retains_base_directive_for_ordered_source_processing() {
    let tree = parse_ordered("#base \"defaults.kv\"\n\"settings\" { \"local\" \"1\" }")
        .expect("KV1 source");
    assert_eq!(
        tree.get("#base").and_then(Kv::as_str),
        Some("defaults.kv"),
        "an ordered source tree must retain the base file path for the caller"
    );
}

#[test]
fn synthetic_wave2_kv1_conditional_does_not_consume_the_following_key() {
    let tree = parse_ordered(
        r#""settings" {
            "from_os" "value" [$WIN32]
            "shared" "always"
        }"#,
    )
    .expect("KV1 source containing a platform conditional");
    assert_eq!(
        tree.get("settings")
            .and_then(|settings| settings.get("shared"))
            .and_then(Kv::as_str),
        Some("always"),
        "the conditional belongs to from_os and must not consume the next unconditional key"
    );
}
