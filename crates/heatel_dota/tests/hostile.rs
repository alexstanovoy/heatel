//! Hostile and security-boundary tests for Dota 2 parsers: linear-time script/portrait/tooltip
//! parsing, portrait value bounds, and lighting NaN/overflow/budget enforcement.

use heatel::Budget;
use heatel::kv3::Value;
use heatel_dota::portraits::{MAX_TINT, MIN_FAR, framings};
use heatel_dota::scripts;
use heatel_dota::tooltips::TooltipData;
use heatel_dota::world::{MAX_LIGHT_ZONES, lighting, lighting_in};

#[test]
fn tooltip_scripts_read_in_linear_time() {
    let localization = b"\"DOTA_Tooltip_ability_item_boots\" \"Boots\"\n";
    let mut script = String::from("\"DOTAAbilities\" {\n");
    for i in 0..300_000 {
        script += &format!("\"k{i}\" \"v\"\n");
    }
    script += &"/* ".repeat(300_000);
    script += "\"item_boots\" { \"ItemCost\" \"500\" } }";
    let data = TooltipData::read(localization, b"", &[script.as_bytes()]).unwrap();
    assert_eq!(
        data.ability_strings("item_boots").unwrap().title,
        Some("Boots")
    );
    assert_eq!(
        data.definition("item_boots")
            .unwrap()
            .fields
            .get("ItemCost")
            .map(String::as_str),
        Some("500")
    );
    let huge = vec![b' '; 17 << 20];
    assert!(TooltipData::read(localization, b"", &[&huge]).is_err());
}

#[test]
fn scripts_with_an_unclosed_quote_read_in_linear_time() {
    let mut script =
        String::from("\"DOTAAbilities\" { \"item_blink\" { \"ItemCost\" \"2250\" } }\n\"");
    script += &"\\\"".repeat(1 << 20);
    let found = scripts::entries(script.as_bytes()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "item_blink");
}

#[test]
fn a_portraits_file_on_one_line_reads_in_linear_time() {
    let pairs = "\"k\" \"v\" ".repeat((16 << 20) / 8 - 64);
    let file = format!(
        "\"Portraits\" {{ \"models/a.vmdl\" {{ {pairs} }} \"models/b.vmdl\" {{ \"k\" \"v\" }} }}"
    );
    assert!(file.len() <= 16 << 20, "{}", file.len());
    let started = std::time::Instant::now();
    let read = framings(file.as_bytes(), &[("b", "models/b.vmdl")]).expect("a file of Portraits");
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    assert_eq!(
        read.refused.len(),
        1,
        "b's entry lacks its numbers: {:?}",
        read.refused
    );
}

#[test]
fn hostile_portrait_entries_are_refused_alone_and_bounded() {
    let good = r#""PortraitLightPosition" "1 2 3" "PortraitLightAngles" "1 2 0" "PortraitLightFOV" "90"
        "PortraitLightColor" "255 255 255" "PortraitAmbientColor" "9 9 9"
        "PortraitAmbientDirection" "-1 -1 -1"
        "PortraitBackgroundTexture" "materials/a.vmat" "PortraitBackgroundColor4" "2 2 .5"
        "cameras" { "default" { "PortraitPosition" "100 0 100" "PortraitAngles" "0 180 0" "PortraitFOV" "25" } }"#;
    let huge = "9".repeat(4 << 20);
    let entry = |name: &str, extra: &str| format!("\"models/{name}.vmdl\" {{ {good} {extra} }}\n");
    let near = good.replacen(
        "\"PortraitFOV\" \"25\"",
        "\"PortraitFOV\" \"25\" \"PortraitFar\" \"8\"",
        1,
    );
    let ok = entry("ok", "");
    let long = entry("long", &format!("\"PortraitAmbientScale\" \"{huge}\""));
    let broken = "\"models/broken.vmdl\" { \"PortraitLightColor\" }";
    let file =
        format!("\"Portraits\" {{\n{ok}\"models/near.vmdl\" {{ {near} }}\n{broken}\n{long}}}");
    let wanted = [
        ("ok", "models/ok.vmdl"),
        ("near", "models/near.vmdl"),
        ("broken", "models/broken.vmdl"),
        ("long", "models/long.vmdl"),
    ];
    let read = framings(file.as_bytes(), &wanted).expect("a file of Portraits");
    let labels: Vec<&str> = read.framings.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["ok"]);
    let refused: Vec<&str> = read.refused.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(refused.len(), 3, "{:?}", read.refused);
    assert!(
        read.refused.iter().all(|r| r.why.len() < 200),
        "{:?}",
        refused
    );
    let f = &read.framings[0];
    assert!(f.camera.far > MIN_FAR);
    let tints = f.background.as_ref().expect("a background").tints;
    assert!(
        tints
            .as_flattened()
            .iter()
            .all(|t| (0.0..=MAX_TINT).contains(t))
    );
    assert_eq!(tints[3], [2.0, 2.0, 0.5]);
    let many = format!("\"Portraits\" {{ {} }}", "\"m\" { }".repeat(70_000));
    let why = framings(many.as_bytes(), &[])
        .map(|_| ())
        .unwrap_err()
        .to_string();
    assert!(why.contains("more entries than any file has"), "{why}");
}

#[test]
fn world_lighting_rejects_nan_fields_and_blend_overflow() {
    let arr3 = |a: f64, b: f64, c: f64| {
        Value::Array(vec![Value::Float(a), Value::Float(b), Value::Float(c)])
    };
    let make_light = |origin_x: f64, inner: f64, outer: f64, color_r: f64| {
        Value::object([
            ("classname", Value::from("ent_dota_lightinfo")),
            ("targetname", Value::from("[PR#]default_main")),
            ("origin", arr3(origin_x, 0.0, 0.0)),
            ("inner_radius", Value::Float(inner)),
            ("outer_radius", Value::Float(outer)),
            ("color_day", arr3(color_r, 255.0, 255.0)),
            ("light_scale_day", Value::Float(1.0)),
            ("color_night", arr3(100.0, 100.0, 100.0)),
            ("light_scale_night", Value::Float(1.0)),
            ("ambient_color_day", arr3(128.0, 128.0, 128.0)),
            ("ambient_scale_day", Value::Float(1.0)),
            ("ambient_color_night", arr3(64.0, 64.0, 64.0)),
            ("ambient_scale_night", Value::Float(1.0)),
            ("shadow_color_day", arr3(200.0, 180.0, 170.0)),
            ("shadow_color_night", arr3(120.0, 130.0, 190.0)),
            ("shadow_scale_day", Value::Float(1.0)),
            ("shadow_scale_night", Value::Float(1.5)),
            ("shadow_ground_scale_day", Value::Float(1.0)),
            ("shadow_ground_scale_night", Value::Float(1.5)),
            ("specular_color_day", arr3(80.0, 190.0, 230.0)),
            ("specular_color_night", arr3(95.0, 160.0, 220.0)),
            ("light_direction_day", arr3(66.0, 0.0, 0.0)),
            ("specular_direction_day", arr3(64.0, 283.0, 0.0)),
            ("fog_color_day", arr3(149.0, 239.0, 255.0)),
            ("fog_color_night", arr3(99.0, 140.0, 206.0)),
            ("fog_start_day", Value::Float(1250.0)),
            ("fog_start_night", Value::Float(1250.0)),
            ("fog_end_day", Value::Float(4500.0)),
            ("fog_end_night", Value::Float(4500.0)),
            ("fow_darkess_day", Value::Float(2.7)),
            ("fow_darkess_night", Value::Float(2.7)),
            ("fow_color_r_day", Value::Float(1.0)),
            ("fow_color_g_day", Value::Float(2.0)),
            ("fow_color_b_day", Value::Float(4.0)),
            ("fow_color_r_night", Value::Float(2.0)),
            ("fow_color_g_night", Value::Float(2.0)),
            ("fow_color_b_night", Value::Float(5.0)),
            ("skybox_tint_color_day", arr3(255.0, 255.0, 255.0)),
            ("skybox_tint_color_night", arr3(127.0, 143.0, 197.0)),
        ])
    };
    let with_fog = |mut list: Vec<Value>, fog: f64| {
        list.push(Value::object([
            ("classname", Value::from("env_fog_controller")),
            ("foglerptime", Value::Float(fog)),
            ("fogexponent", Value::Float(2.0)),
        ]));
        list
    };

    let valid = with_fog(vec![make_light(0.0, 0.0, 100.0, 255.0)], 5.0);
    let parsed = lighting(&valid).expect("valid lighting zone must succeed");
    assert_eq!(parsed.zones.len(), 1);
    assert_eq!(parsed.sun_dir, [66.0, 0.0]);
    assert_eq!(parsed.spec_dir, [64.0, 283.0]);
    assert_eq!(parsed.fog_exponent, 2.0);
    assert_eq!(parsed.turn_secs, 5.0);

    let mut tiny_budget = Budget::new(1);
    assert!(lighting_in(&valid, &mut tiny_budget).is_err());

    for (label, entities) in [
        (
            "nan origin",
            with_fog(vec![make_light(f64::NAN, 0.0, 100.0, 255.0)], 5.0),
        ),
        (
            "nan inner",
            with_fog(vec![make_light(0.0, f64::NAN, 100.0, 255.0)], 5.0),
        ),
        (
            "nan outer",
            with_fog(vec![make_light(0.0, 0.0, f64::NAN, 255.0)], 5.0),
        ),
        (
            "nan color",
            with_fog(vec![make_light(0.0, 0.0, 100.0, f64::NAN)], 5.0),
        ),
        (
            "nan fog",
            with_fog(vec![make_light(0.0, 0.0, 100.0, 255.0)], f64::NAN),
        ),
        (
            "negative inner",
            with_fog(vec![make_light(0.0, -1.0, 100.0, 255.0)], 5.0),
        ),
        (
            "outer <= inner",
            with_fog(vec![make_light(0.0, 100.0, 100.0, 255.0)], 5.0),
        ),
        (
            "too many zones",
            with_fog(
                (0..=MAX_LIGHT_ZONES)
                    .map(|_| make_light(0.0, 0.0, 100.0, 255.0))
                    .collect(),
                5.0,
            ),
        ),
    ] {
        assert!(lighting(&entities).is_err(), "{label} must return Err");
    }

    let overflow = with_fog(
        vec![
            make_light(70.0, 0.0, 100.0, f64::MAX),
            make_light(70.0, 0.0, 100.0, f64::MAX),
            make_light(70.0, 0.0, 100.0, f64::MAX),
        ],
        5.0,
    );
    assert!(
        lighting(&overflow).is_err(),
        "f64::MAX weighted blend overflow must return Err"
    );
}
