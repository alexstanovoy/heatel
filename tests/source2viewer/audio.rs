//! Sample streams, lip sync, event stacks and mixer data.
//! See upstream SoundTest.cs and VMixGraphExtractTest.cs.

use super::{data, parsed, vrf};
use heatel::{
    Budget, Sound,
    kv3::Value,
    sound::{Lipsync, Phoneme, SoundFormat, read_sound_events, read_sound_stacks},
    talker::read_response_rules,
};

fn open_sound<'a>(fixture: &str, bytes: &'a [u8]) -> Sound<'a> {
    Sound::parse(bytes, &mut Budget::new(16 << 20))
        .unwrap_or_else(|error| panic!("{fixture}: sound import: {error}"))
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_audio_beep_pcm8_wav_matches_reference_bytes() {
    let bytes = vrf("beep.vsnd_c");
    let sound = open_sound("beep.vsnd_c", &bytes);
    assert_eq!(sound.format(), SoundFormat::Wav);
    assert_eq!(
        (
            sound.sample_rate(),
            sound.channels(),
            sound.bits_per_sample()
        ),
        (11_025, 1, 8)
    );
    assert_eq!(sound.samples(), 2387);
    let wav = sound.file();
    // RIFF word-alignment pads the 2387-byte PCM8 data chunk to an even length while preserving
    // the exact 2387-byte sample payload.
    assert_eq!(wav.len(), 44 + 2387 + 1);
    assert_eq!(
        u32::from_le_bytes(wav[4..8].try_into().expect("riff size")),
        44 - 8 + 2387 + 1
    );
    assert_eq!(
        u32::from_le_bytes(wav[40..44].try_into().expect("data size")),
        2387
    );
    assert_eq!(wav[44 + 2387], 0);
    assert_eq!(
        &wav[44..44 + 2387],
        parsed("beep.vsnd_c", &bytes).trailing(),
        "PCM8 sample payload"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_audio_death_taser_pcm16_sample_layout() {
    let bytes = vrf("death_taser_m_05.vsnd_c");
    let sound = open_sound("death_taser_m_05.vsnd_c", &bytes);
    assert_eq!(sound.format(), SoundFormat::Wav);
    assert_eq!(
        (
            sound.sample_rate(),
            sound.channels(),
            sound.bits_per_sample()
        ),
        (22_050, 1, 16)
    );
    assert_eq!(sound.samples(), 12_201);
    let wav = sound.file();
    assert_eq!(
        &wav[44..],
        parsed("death_taser_m_05.vsnd_c", &bytes).trailing()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_audio_impulse_ctrl_mp3_preserves_sample_stream() {
    let bytes = vrf("impulse.vsnd_c");
    let sound = open_sound("impulse.vsnd_c", &bytes);
    assert_eq!(sound.format(), SoundFormat::Mp3);
    assert_eq!(
        (sound.sample_rate(), sound.channels(), sound.samples()),
        (44_100, 1, 23_742)
    );
    assert_eq!(
        sound.file().as_ref(),
        parsed("impulse.vsnd_c", &bytes).trailing()
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_audio_primal_anger_phoneme_times_and_codes() {
    let bytes = vrf("primal_anger_03.vsnd_c");
    let sync = Lipsync::parse(&bytes, &mut Budget::new(16 << 20)).expect("binary phonemes");
    assert_eq!(sync.phonemes.len(), 8);
    assert_eq!(
        sync.phonemes[0],
        Phoneme {
            start: 0.058,
            end: 0.272,
            code: 633
        }
    );
    assert_eq!(
        sync.phonemes[7],
        Phoneme {
            start: 1.672,
            end: 1.788,
            code: 633
        }
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave1_audio_primal_anger_emphasis_sample_times_and_values() {
    let bytes = vrf("primal_anger_03.vsnd_c");
    let sync = Lipsync::parse(&bytes, &mut Budget::new(16 << 20)).expect("binary emphasis");
    assert_eq!(sync.emphasis.len(), 4);
    assert_eq!(sync.emphasis[0], (0.35, 1.0));
    assert_eq!(sync.emphasis[3], (1.2, 0.983333));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_voice_switch_ctrl_retains_branches_and_dependencies() {
    let fixture = "random_switch_container.vsnd_c";
    let bytes = vrf(fixture);
    let resource = parsed(fixture, &bytes);
    let ctrl = resource
        .kv3(b"CTRL")
        .expect("voice CTRL")
        .expect("voice KV3")
        .root;
    assert_eq!(
        ctrl.get("_class").and_then(Value::as_str),
        Some("CVoiceContainerSwitch")
    );
    assert_eq!(
        ctrl.get("m_soundsToPlay")
            .and_then(Value::as_array)
            .map(<[Value]>::len),
        Some(2)
    );
    let refs = resource.external_refs().expect("voice sample references");
    assert_eq!(refs.len(), 4);
    assert!(
        refs.iter()
            .all(|reference| reference.name.ends_with(".vsnd"))
    );
    assert!(
        resource.trailing().is_empty(),
        "switch has no inline audio stream"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_voice_switch_import_does_not_require_inline_pcm() {
    let fixture = "random_switch_container.vsnd_c";
    let bytes = vrf(fixture);
    let sound = Sound::parse(&bytes, &mut Budget::new(16 << 20)).unwrap_or_else(|error| {
        panic!("{fixture}: CVoiceContainerSwitch has two branches and four references, with no inline PCM: {error}")
    });
    assert_eq!(
        sound.samples(),
        0,
        "{fixture}: a reference graph owns no inline samples"
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_legacy_ntro_events_import_announcer_sound() {
    let fixture = "soundevents_dota.vsndevts_c";
    let bytes = vrf(fixture);
    let events = read_sound_events(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .unwrap_or_else(|error| {
            panic!("{fixture}: NTRO sound event and embedded operators: {error}")
        });
    let announcer = events
        .iter()
        .find(|event| event.name == "Dota.UpdateVOAnnouncer")
        .expect("legacy announcer event");
    assert_eq!(
        announcer.files,
        ["sounds/vo/announcer/announcer_now_select.vsnd"]
    );
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_legacy_text_soundstack_imports_dota_defaults() {
    let fixture = "soundstacks_dota_addons.vsndstck_c";
    let bytes = vrf(fixture);
    let stacks = read_sound_stacks(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .unwrap_or_else(|error| {
            panic!("{fixture}: legacy text stacks must expose named event defaults: {error}")
        });
    assert!(!stacks.is_empty(), "{fixture}: authored sound stacks");
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_audio_aghanim_event_keeps_five_alternate_samples() {
    let fixture = "soundevents_aghanim.vsndevts_c";
    let bytes = vrf(fixture);
    let events = read_sound_events(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .expect("Aghanim sound events");
    assert_eq!(events.len(), 23);
    let event = events
        .iter()
        .find(|event| event.name == "ContinuumDevice.Activate")
        .expect("activation sound event");
    assert_eq!(event.files.len(), 5);
    assert_eq!(event.volume, Some(0.5));
    assert_eq!(event.pitch_jitter, Some((-0.05, 0.05)));
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave5_audio_response_rule_retains_required_classname_criterion() {
    let fixture = "response_rules_econ_lina.vrr_c";
    let bytes = vrf(fixture);
    let rules = read_response_rules(&parsed(fixture, &bytes), &mut Budget::new(16 << 20))
        .expect("compiled econ response rule");
    assert_eq!(rules.includes, ["scripts/talker/response_rules_shared.vrr"]);
    assert_eq!(rules.criteria.len(), 1);
    let criterion = &rules.criteria[0];
    assert_eq!(criterion.name, "Isecon_lina");
    assert_eq!(criterion.match_key.as_deref(), Some("classname"));
    assert!(criterion.required);
    assert_eq!(criterion.weight, Some(5.0));
}

fn check_mix_graph(fixture: &str, graph_name: &str, processors: usize, commands: usize) {
    let tree = data(fixture);
    let graphs = tree
        .get("Graphs")
        .and_then(Value::as_array)
        .expect("VMix graph table");
    let graph = graphs
        .iter()
        .find(|graph| graph.get("Name").and_then(Value::as_str) == Some(graph_name))
        .unwrap_or_else(|| panic!("{fixture}: graph {graph_name}"));
    for (field, expected) in [("m_Processors", processors), ("m_MixCommands", commands)] {
        assert_eq!(
            graph
                .get(field)
                .and_then(Value::as_array)
                .map(<[Value]>::len),
            Some(expected),
            "{fixture}: VMix {graph_name} {field}"
        );
    }
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_alyx_vmix_legacy_processor_command_tree() {
    check_mix_graph("hlvr_mixgraph.vmix_c", "main", 19, 202);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_cs2_vmix_v5_processor_command_tree() {
    check_mix_graph("cs2_main.vmix_c", "main", 10, 109);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_deadlock_weapon_vmix_v5_processor_command_tree() {
    check_mix_graph("citadel_weapons.vmix_c", "citadel_weapons", 12, 232);
}

#[test]
#[ignore = "requires Source2Viewer fixture cache (run tools/fetch_s2v_fixtures.sh)"]
fn s2v_wave4_audio_dsp_automatic_presets_survive_in_data_tree() {
    let root = data("dsp_core.vdsp_c");
    let dsp = root.get("dsp").expect("DSP definition");
    let presets = dsp
        .get("presets")
        .and_then(Value::as_array)
        .expect("DSP preset table");
    assert_eq!(presets.len(), 146);
    assert_eq!(dsp.get("IsAutomaticDSP"), Some(&Value::Bool(true)));
}
