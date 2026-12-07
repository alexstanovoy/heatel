use super::{SoundEventGraph, SoundSelectionMode, SoundTrack};
use crate::{Budget, kv3::Value};

#[test]
fn sound_event_inherits_across_documents_and_overrides_whole_fields() {
    let mut graph = SoundEventGraph::default();
    let mut budget = Budget::default();
    let parent = Value::object([
        ("type", Value::from("stack")),
        ("volume", Value::from(0.75)),
        ("pitch_rand_min", Value::from(-0.25)),
        ("vsnd_files", Value::from(["sounds/parent.vsnd"])),
        ("vsnd_files_track_01", Value::from(["sounds/layer.vsnd_c"])),
        ("weights_track_01", Value::from(0.25)),
        (
            "vsnd_selection_type_track_01",
            Value::from("random_weighted"),
        ),
    ]);
    let middle = Value::object([("base", Value::from("Base")), ("pitch", Value::from(0.5))]);
    let child = Value::object([
        ("base", Value::from("Middle")),
        ("volume", Value::from(0)),
        ("vsnd_files", Value::from_array([] as [Value; 0])),
        ("pitch_rand_max", Value::from(0.125)),
    ]);
    graph
        .add_events(Value::object([("Child", child)]), &mut budget)
        .unwrap();
    graph
        .add_events(
            Value::object([("Base", parent), ("Middle", middle)]),
            &mut budget,
        )
        .unwrap();

    let event = graph.resolve("Child").unwrap().unwrap();
    assert_eq!(event.base_chain().collect::<Vec<_>>(), ["Middle", "Base"]);
    assert_eq!(event.kind(), Some("stack"));
    assert_eq!(event.playback().volume, Some(0.0));
    assert_eq!(event.playback().pitch, Some(0.5));
    assert_eq!(event.playback().pitch_rand_min, Some(-0.25));
    assert_eq!(event.playback().pitch_rand_max, Some(0.125));
    assert_eq!(event.track(SoundTrack::Main).unwrap().files().count(), 0);
    let track = event.track(SoundTrack::Track01).unwrap();
    assert_eq!(
        track.selection_mode(),
        Some(SoundSelectionMode::RandomWeighted)
    );
    let file = track.files().next().unwrap();
    assert_eq!(file.weight, Some(0.25));
    assert_eq!(file.compiled_path().as_deref(), Some("sounds/layer.vsnd_c"));
}

#[test]
fn base_errors_name_the_missing_or_cyclic_event() {
    let mut graph = SoundEventGraph::default();
    graph
        .add_events(
            Value::object([
                ("First", Value::object([("base", "Second")])),
                ("Second", Value::object([("base", "First")])),
                ("Orphan", Value::object([("base", "Missing")])),
            ]),
            &mut Budget::default(),
        )
        .unwrap();

    assert!(
        graph
            .resolve("First")
            .unwrap_err()
            .to_string()
            .contains("cycle")
    );
    assert!(
        graph
            .resolve("Orphan")
            .unwrap_err()
            .to_string()
            .contains("Missing")
    );
    assert!(graph.resolve("Absent").unwrap().is_none());
}

fn add_test_stacks(graph: &mut SoundEventGraph, budget: &mut Budget) {
    let make_stack = |variables| {
        Value::object([(
            "operators",
            Value::from_array([Value::object([
                ("name", Value::from("public")),
                ("operator_variables", variables),
            ])]),
        )])
    };
    graph
        .add_stacks(
            Value::object([
                (
                    "base_stack",
                    make_stack(Value::object([
                        ("mixgroup", Value::object([("value", "Weapons")])),
                        ("distance_max", Value::object([("value", "800")])),
                        ("limiter_stop_oldest", Value::object([("value", "true")])),
                    ])),
                ),
                (
                    "child_stack",
                    make_stack(Value::object([
                        ("import_public_opvars", Value::from("base_stack")),
                        ("position_offset", Value::object([("value", "[1, 2, 3,]")])),
                    ])),
                ),
            ]),
            budget,
        )
        .unwrap();
}

#[test]
fn compiled_flags_and_stack_public_defaults_are_typed() {
    let mut graph = SoundEventGraph::default();
    let mut budget = Budget::default();
    add_test_stacks(&mut graph, &mut budget);
    graph
        .add_events(
            Value::object([(
                "Event",
                Value::object([
                    ("type", Value::from("child_stack")),
                    ("limiter_stop_oldest", Value::from(false)),
                    ("looping", Value::from(true)),
                    ("use_distance_volume_mapping_curve", Value::from(true)),
                    (
                        "distance_volume_mapping_curve",
                        Value::from_array([[0.0, 1.0], [800.0, 0.0]]),
                    ),
                    ("spread_min", Value::from(10)),
                    ("spread_max", Value::from(100)),
                    ("vsnd_selection_index_track_02", Value::from(1)),
                    ("vsnd_selection_type_track_02", Value::from("index")),
                    ("max_voices", Value::from(8)),
                    (
                        "vsnd_files_track_02",
                        Value::from(["sounds/a.vsnd", "sounds/b.vsnd"]),
                    ),
                    ("weights_track_02", Value::from([0.25, 0.75])),
                ]),
            )]),
            &mut budget,
        )
        .unwrap();

    let event = graph.resolve("Event").unwrap().unwrap();
    assert_eq!(event.playback().mix_group, Some("Weapons"));
    assert_eq!(event.playback().looping, Some(true));
    assert_eq!(event.playback().max_voices, Some(8.0));
    assert_eq!(event.spatial().distance_max, Some(800.0));
    assert_eq!(event.spatial().position_offset, Some([1.0, 2.0, 3.0]));
    assert_eq!(event.limits().limiter_stop_oldest, Some(false));
    let spatial = event.spatial();
    assert_eq!(spatial.use_distance_volume_mapping_curve, Some(true));
    assert_eq!(
        spatial.spread_min.zip(spatial.spread_max),
        Some((10.0, 100.0))
    );
    let curve = spatial.distance_volume_mapping_curve.unwrap();
    assert_eq!(
        curve.points::<2>().collect::<Vec<_>>(),
        [[0.0, 1.0], [800.0, 0.0]]
    );
    let track = event.track(SoundTrack::Track02).unwrap();
    assert_eq!(track.selection_index, Some(1.0));
    assert_eq!(track.selection_mode(), Some(SoundSelectionMode::Index));
    let files: Vec<_> = track.files().collect();
    assert_eq!(files[1].weight, Some(0.75));
    assert_eq!(files[1].compiled_path().as_deref(), Some("sounds/b.vsnd_c"));
}

#[test]
fn a_deep_base_chain_returns_an_error() {
    let mut graph = SoundEventGraph::default();
    let definitions = (0..80).map(|index| {
        (
            index.to_string(),
            Value::object([("base", (index + 1).to_string())]),
        )
    });
    graph
        .add_events(Value::object(definitions), &mut Budget::default())
        .unwrap();
    let error = graph.resolve("0").unwrap_err().to_string();
    assert!(error.contains("event 0: more than 64 bases"), "{error}");
}

#[test]
fn an_unaffordable_event_file_leaves_the_graph_unchanged() {
    let mut graph = SoundEventGraph::default();
    graph
        .add_events(
            Value::object([("event", Value::object([("type", "original")]))]),
            &mut Budget::default(),
        )
        .unwrap();
    let replacement = Value::object([
        ("event", Value::object([("type", "replacement")])),
        ("extra", Value::object([("type", "stack")])),
    ]);
    let error = graph
        .add_events(replacement, &mut Budget::new(200))
        .unwrap_err();
    assert!(error.to_string().contains("takes"));
    assert_eq!(
        graph.resolve("event").unwrap().unwrap().kind(),
        Some("original")
    );
    assert!(graph.resolve("extra").unwrap().is_none());
}

#[test]
fn indexed_definitions_keep_file_positions_and_last_object_duplicate() {
    let mut graph = SoundEventGraph::default();
    let mut budget = Budget::default();
    graph
        .add_events(
            Value::object([
                ("skip", Value::Null),
                ("event", Value::object([("type", "first")])),
                ("event", Value::object([("type", "last")])),
                ("tail", Value::object([("base", "event")])),
                ("event", Value::Null),
            ]),
            &mut budget,
        )
        .unwrap();
    assert_eq!(
        graph.resolve("event").unwrap().unwrap().kind(),
        Some("last")
    );
    assert_eq!(graph.resolve("tail").unwrap().unwrap().kind(), Some("last"));
    assert!(graph.resolve("skip").unwrap().is_none());
    graph
        .add_events(
            Value::object([("event", Value::object([("type", "replacement")]))]),
            &mut budget,
        )
        .unwrap();
    assert_eq!(
        graph.resolve("tail").unwrap().unwrap().kind(),
        Some("replacement")
    );
}
