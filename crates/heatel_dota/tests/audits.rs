//! Build-6997 Dota 2 full-corpus audits: world descriptors, material shaders, texture corpus,
//! and sound event graphs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use heatel::material::Source2Material;
use heatel::sound::{ResolvedSoundEvent, SoundEventGraph};
use heatel::texture::{EmbeddedImage, Rgba8Options, TextureMeta, VTex, VTexFormat, embedded_image};
use heatel::vpk::Entry;
use heatel::world::PlacementSource;
use heatel::{Budget, DirSource, Error, Resource, Result, Vpk};
use heatel_dota::find_game_dir;
use heatel_dota::locate::install_in;
use heatel_dota::material::DotaSource2MaterialExt;
use heatel_dota::world::DotaWorldDescriptors;

#[test]
#[ignore = "requires build-6997 Dota VPKs (HEATEL_DOTA_PATH)"]
fn build_6997_world_descriptors_resolve_active_geometry_and_environment() {
    let root = std::env::var_os("HEATEL_DOTA_PATH").map(PathBuf::from);
    let source = DirSource::new(find_game_dir(root.as_deref()).expect("set HEATEL_DOTA_PATH"));
    let map = Vpk::open(&source, "maps/dota.vpk").unwrap();
    let game = Vpk::open(&source, "pak01_dir.vpk").unwrap();
    let world =
        DotaWorldDescriptors::read(&source, &[&map, &game], "maps/dota/world.vwrld_c").unwrap();
    let environment = &world.environment;
    let geometry = &world.geometry;
    let surfaces = &world.surfaces;
    let mut placements = [0; 3];
    for placement in &geometry.placements {
        assert!(
            !placement
                .layer
                .as_deref()
                .is_some_and(|layer| layer.ends_with("_destruction"))
        );
        assert!(
            placement
                .gltf_matrix()
                .iter()
                .all(|component| component.is_finite())
        );
        let index = match placement.source {
            PlacementSource::SceneObject { .. } => 0,
            PlacementSource::Aggregate { .. } => 1,
            PlacementSource::Entity { .. } => 2,
            _ => unreachable!(),
        };
        placements[index] += 1;
    }
    assert_eq!(geometry.nodes.len(), 1);
    assert_eq!(placements, [2026, 11925, 3066]);
    assert_eq!(surfaces.terrain.len(), 540);
    assert_eq!(surfaces.terrain_materials.len(), 13);
    assert_eq!(surfaces.water_materials.len(), 2);
    assert!(surfaces.missing_resources.is_empty());
    assert_eq!(surfaces.water.len(), 89);
    assert_eq!(environment.fog_of_war.blockers.len(), 393);
    assert!(
        environment
            .zones
            .iter()
            .any(|zone| zone.water_flow_map.as_deref() == Some("maps/dota/water_flow_map.vtex"))
    );
    assert_eq!(environment.fog_of_war.revealers.len(), 19);
    assert_eq!(environment.base.fog.unwrap().start, Some(1250.0));
    assert_eq!(environment.base.fog.unwrap().end, Some(4500.0));
    assert!(environment.base.color_grading.is_empty());
    assert!(environment.color_warps.is_empty());
    assert_eq!(world.particles.len(), 972);
}

#[test]
#[ignore = "requires build-6997 Dota VPKs"]
fn vpk_material_audit() {
    let path = std::env::var_os("HEATEL_DOTA_PATH").expect("set HEATEL_DOTA_PATH");
    let source = DirSource::new(install_in(Path::new(&path)).expect("Dota install").game);
    let pak = Vpk::open(&source, "pak01_dir.vpk").unwrap();
    let mut shaders = BTreeMap::<String, usize>::new();
    let mut groups = BTreeMap::<&str, [usize; 5]>::new();
    for entry in pak.entries().filter(|entry| entry.ext() == "vmat_c") {
        let path = entry.path();
        let bytes = pak
            .read(&source, entry)
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let resource = Resource::parse(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
        let material = Source2Material::read(&resource, &mut Budget::default())
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let shader = material.shader_name();
        *shaders.entry(shader.to_owned()).or_default() += 1;
        let counts = audit_material_fields(&material, &path);
        for (group, matches) in [
            ("all", true),
            (
                "hero shader",
                DotaSource2MaterialExt::hero_params(&material).is_some(),
            ),
            (
                "terrain shader",
                DotaSource2MaterialExt::terrain_params(&material).is_some(),
            ),
            ("water shader", shader.starts_with("water")),
            ("hero path", path.split('/').any(|part| part == "heroes")),
            ("creep path", path.split('/').any(|part| part == "creeps")),
            (
                "particle path",
                path.split('/').any(|part| part == "particles"),
            ),
        ] {
            if matches {
                let total = groups.entry(group).or_default();
                for (total, count) in total.iter_mut().zip(counts) {
                    *total += count;
                }
            }
        }
    }
    assert!(groups["hero shader"][0] > 0);
    assert!(groups["terrain shader"][0] > 0);
}

fn audit_material_fields(material: &Source2Material, path: &str) -> [usize; 5] {
    let material_data = material.data();
    let authored_count = |keys: &[&str]| {
        keys.iter()
            .map(|key| {
                material_data
                    .get(key)
                    .map_or(&[][..], heatel::kv3::Value::slice)
                    .len()
            })
            .sum::<usize>()
    };
    let expected_params = authored_count(&[
        "m_intParams",
        "m_floatParams",
        "m_vectorParams",
        "m_textureParams",
        "m_dynamicParams",
        "m_dynamicTextureParams",
    ]);
    let expected_attributes = authored_count(&[
        "m_intAttributes",
        "m_floatAttributes",
        "m_vectorAttributes",
        "m_textureAttributes",
        "m_stringAttributes",
    ]);
    let parameters = material.parameters().count();
    let textures = material.textures().count();
    let attributes = material.attributes().count();
    let render_attributes = material.render_attributes_used().count();
    assert_eq!(parameters, expected_params, "{path}: shader parameters");
    assert_eq!(
        textures,
        authored_count(&["m_textureParams"]),
        "{path}: textures"
    );
    assert_eq!(
        attributes, expected_attributes,
        "{path}: material attributes"
    );
    assert_eq!(
        render_attributes,
        authored_count(&["m_renderAttributesUsed"]),
        "{path}: render attributes"
    );
    [1, textures, parameters, attributes, render_attributes]
}

#[derive(Debug, Default)]
struct TextureAudit {
    formats: BTreeMap<VTexFormat, usize>,
    decoded: usize,
    jpeg: usize,
    sheets: usize,
    cubes: usize,
    volumes: usize,
    images: usize,
    texels: u64,
}

#[test]
#[ignore = "requires build-6997 Dota VPKs (HEATEL_DOTA_PATH)"]
fn build_6997_texture_corpus_decodes_all_supported_images() {
    let root = std::env::var_os("HEATEL_DOTA_PATH").map(PathBuf::from);
    let source = DirSource::new(find_game_dir(root.as_deref()).expect("set HEATEL_DOTA_PATH"));
    let mut failures = 0;
    for (name, expected, expected_jpeg) in
        [("pak01_dir.vpk", 130_316, 181), ("maps/dota.vpk", 3, 0)]
    {
        let package = Vpk::open(&source, name).unwrap();
        let mut audit = TextureAudit::default();
        for entry in package.entries().filter(|e| e.ext() == "vtex_c") {
            if let Err(error) = audit_texture_entry(&source, &package, entry, &mut audit) {
                failures += 1;
                if failures <= 30 {
                    eprintln!("{}: {error}", entry.path());
                }
            }
        }
        assert_eq!(audit.formats.values().sum::<usize>(), expected);
        assert_eq!(audit.jpeg, expected_jpeg);
    }
    assert_eq!(failures, 0, "{failures} unexpected decode failures");
}

fn audit_texture_entry(
    source: &DirSource,
    package: &Vpk,
    entry: Entry<'_>,
    audit: &mut TextureAudit,
) -> Result<()> {
    let bytes = package.read(source, entry)?;
    let meta = TextureMeta::read(&bytes)?;
    *audit.formats.entry(meta.format).or_default() += 1;
    audit.sheets += usize::from(meta.sheet.is_some());
    audit.cubes += usize::from(meta.flags.is_cube());
    audit.volumes += usize::from(meta.flags.is_volume());
    let texture = match VTex::parse(&bytes) {
        Ok(texture) => texture,
        Err(Error::Malformed {
            what: "vtex",
            detail,
        }) if matches!(meta.format, VTexFormat::JpegDxt5 | VTexFormat::JpegRgba8888)
            && detail.starts_with("unsupported format id") =>
        {
            assert!(matches!(
                embedded_image(&bytes)?,
                Some(EmbeddedImage::Jpeg(_))
            ));
            audit.jpeg += 1;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    assert_eq!(*texture.meta(), meta);
    for level in 0..meta.mip_count {
        let mip = texture.mip(level).unwrap();
        let [w, h, depth] = mip.dimensions();
        for layer in 0..depth {
            for face in 0..meta.flags.face_count() {
                let rgba = mip.decode_rgba8(layer, face, Rgba8Options::default())?;
                assert_eq!(rgba.len(), w as usize * h as usize * 4);
                audit.images += 1;
                audit.texels += u64::from(w) * u64::from(h);
            }
        }
    }
    audit.decoded += 1;
    Ok(())
}

#[test]
#[ignore = "requires build-6997 Dota VPKs"]
fn vpk_sound_event_audit() {
    let path = std::env::var_os("HEATEL_DOTA_PATH").expect("set HEATEL_DOTA_PATH");
    let source = DirSource::new(install_in(Path::new(&path)).expect("Dota install").game);
    let pak = Vpk::open(&source, "pak01_dir.vpk").unwrap();
    let (graph, _, _) = read_sound_graph(&source, &pak);
    audit_sound_events(&graph, &source, &pak);
}

fn read_sound_graph(source: &DirSource, pak: &Vpk) -> (SoundEventGraph, [usize; 2], usize) {
    let mut graph = SoundEventGraph::default();
    let mut resource_counts = [0; 2];
    let mut definitions = 0;
    for entry in pak
        .entries()
        .filter(|entry| matches!(entry.ext(), "vsndevts_c" | "vsndstck_c"))
    {
        let path = entry.path();
        let bytes = pak
            .read(source, entry)
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let resource = Resource::parse(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut budget = Budget::default();
        if entry.ext() == "vsndevts_c" {
            resource_counts[0] += 1;
            let document = resource.kv3(b"DATA").unwrap().unwrap();
            definitions += document
                .root
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, value)| value.as_object().is_some())
                .count();
            graph
                .read_events(&resource, &mut budget)
                .unwrap_or_else(|e| panic!("{path}: {e}"));
        } else {
            resource_counts[1] += 1;
            graph
                .read_stacks(&resource, &mut budget)
                .unwrap_or_else(|e| panic!("{path}: {e}"));
        }
    }
    (graph, resource_counts, definitions)
}

fn audit_sound_events(graph: &SoundEventGraph, source: &DirSource, pak: &Vpk) {
    let mut groups = BTreeMap::<&str, EventAudit>::new();
    let mut assets = BTreeSet::<String>::new();
    for name in graph.event_names() {
        let event = graph.resolve(name).unwrap().unwrap();
        let shortlist = groups_for(name).any(|group| {
            matches!(
                group,
                "hero death"
                    | "creep death"
                    | "neutral death"
                    | "siege destruction"
                    | "item family"
            )
        });
        let mut audit = EventAudit::of(&event, pak, |_, entry| {
            if shortlist && let Some(entry) = entry {
                assets.insert(entry.path());
            }
        });
        if audit.with_asset == 0 {
            audit.layer_only = usize::from(layer_has_asset(graph, pak, &event));
        }
        for group in groups_for(name) {
            groups.entry(group).or_default().add(audit);
        }
    }
    assert!(groups["hero death"].with_asset > 0);
    groups.entry("creep death").or_default();
    assert!(groups["item activate"].with_asset > 0);
    for path in &assets {
        let bytes = pak
            .read_file(source, path)
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        Resource::parse(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
}

fn layer_has_asset(graph: &SoundEventGraph, pak: &Vpk, event: &ResolvedSoundEvent<'_>) -> bool {
    let mut visited = BTreeSet::from([event.name()]);
    let mut pending: Vec<_> = enabled_layers(event).collect();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let Some(event) = graph.resolve(name).unwrap() else {
            continue;
        };
        if EventAudit::of(&event, pak, |_, _| {}).with_asset != 0 {
            return true;
        }
        pending.extend(enabled_layers(&event));
    }
    false
}

fn enabled_layers<'a, 'event>(
    event: &'event ResolvedSoundEvent<'a>,
) -> impl Iterator<Item = &'a str> + 'event {
    event
        .layers()
        .filter(|link| link.enabled != Some(false))
        .map(|link| link.event)
}

fn groups_for(name: &str) -> impl Iterator<Item = &'static str> {
    let name = name.to_ascii_lowercase();
    let death = name.ends_with(".death");
    let item = name.starts_with("dota_item.");
    let hero = name.starts_with("hero_");
    [
        ("all", true),
        ("hero death", hero && death),
        ("creep death", name.starts_with("creep_") && death),
        (
            "siege destruction",
            name.starts_with("creep_siege_") && name.ends_with(".destruction"),
        ),
        (
            "neutral death",
            (name.starts_with("n_creep_") || name.starts_with("neutral_")) && death,
        ),
        ("item family", item),
        (
            "item activate",
            item && name.split('.').any(|part| part == "activate"),
        ),
        ("hero cast", hero && name.ends_with(".cast")),
        ("ui", name.starts_with("ui.") || name.starts_with("ui_")),
    ]
    .into_iter()
    .filter_map(|(name, included)| included.then_some(name))
}

#[derive(Clone, Copy, Debug, Default)]
struct EventAudit {
    events: usize,
    with_stack: usize,
    with_authored_files: usize,
    with_asset: usize,
    layer_only: usize,
    candidates: usize,
    missing: usize,
}

impl EventAudit {
    fn of<'a>(
        event: &ResolvedSoundEvent<'_>,
        pak: &'a Vpk,
        mut observe: impl FnMut(&str, Option<Entry<'a>>),
    ) -> Self {
        let with_authored_files = usize::from(event.authored("vsnd_files").is_some());
        let mut counts = Self {
            events: 1,
            with_stack: usize::from(event.stack_definition().is_some()),
            with_authored_files,
            ..Self::default()
        };
        for track in event.tracks() {
            for file in track.files() {
                if file.path.is_empty() || file.path == "sounds/common/null.vsnd" {
                    continue;
                }
                counts.candidates += 1;
                let entry = file.compiled_path().and_then(|path| pak.get(&path));
                observe(file.path, entry);
                if entry.is_some() {
                    counts.with_asset = 1;
                } else {
                    counts.missing += 1;
                }
            }
        }
        counts
    }

    fn add(&mut self, other: Self) {
        self.events += other.events;
        self.with_stack += other.with_stack;
        self.with_authored_files += other.with_authored_files;
        self.with_asset += other.with_asset;
        self.layer_only += other.layer_only;
        self.candidates += other.candidates;
        self.missing += other.missing;
    }
}
