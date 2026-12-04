//! Whole models out of an install: a `vmdl_c` with its materials and animations as one `.glb`,
//! and the images it refers to.

use std::collections::HashMap;

use crate::anim::read_clips_with_ctrl;
use crate::budget::Budget;
use crate::error::{Error, Result, malformed};
use crate::gltf::{GltfOptions, write_glb_in};
use crate::material::{Material, Pack};
use crate::model::{MeshSelection, Model};
use crate::resource::Resource;
use crate::source::Source;
#[cfg(feature = "encode")]
use crate::texture::PixelFormat;
use crate::texture::{Role, Texture};
use crate::vpk::Vpk;

/// A model converted to `.glb`, and the images its materials use, which the caller writes
/// next to it.
#[derive(Clone, Debug)]
pub struct ExportedModel {
    /// The binary glTF file.
    pub glb: Vec<u8>,
    /// The images the file refers to, sorted, each once per name.
    pub textures: Vec<ExportedTexture>,
    /// The requested animations written, in model order, including legacy sequence deltas
    /// composed over their bind pose.
    pub clips: Vec<ExportedClip>,
}

/// An animation in the `.glb`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportedClip {
    /// The animation's name in the model.
    pub name: String,
    /// Seconds to its last frame, `(frames - 1) / fps`: a clip that ends holding a pose holds
    /// it to the end, as Dota plays it.
    pub duration: f32,
}

/// An image the `.glb` refers to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExportedTexture {
    /// The texture (`materials/.../x.vtex`) it is made from.
    pub vtex: String,
    /// Its file name relative to the `.glb`.
    pub uri: String,
    /// How its pixels derive from the texture's: [`Pack::apply`]. `None` is the texture as it is.
    pub pack: Option<Pack>,
    /// What the material reads it as.
    pub role: Role,
}

/// A compiled file (`models/.../x.vmdl_c`, `scripts/npc/items.txt`) from the first of
/// `packages` that has it.
pub fn read_from(src: &(impl Source + ?Sized), packages: &[&Vpk], path: &str) -> Result<Vec<u8>> {
    let vpk = packages
        .iter()
        .find(|vpk| vpk.get(path).is_some())
        .ok_or_else(|| Error::NotFound(path.to_owned()))?;
    vpk.read_file(src, path)
}

pub(crate) fn read_from_in(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
    budget: &mut Budget,
) -> Result<Vec<u8>> {
    let vpk = packages
        .iter()
        .find(|vpk| vpk.get(path).is_some())
        .ok_or_else(|| Error::NotFound(path.to_owned()))?;
    vpk.read_file_in(src, path, budget)
}

/// What [`export_model`] writes besides the model itself.
#[derive(Clone, Copy)]
pub struct ModelOptions<'a> {
    /// These render mesh names in place of the authored default bodygroups.
    pub meshes: Option<&'a [&'a str]>,
    /// Whether to write the skeleton and skin (and then the animations of `anims`).
    pub skeleton: bool,
    /// The animations to write, by name; a name the model lacks is skipped.
    pub anims: &'a [&'a str],
    /// Activities whose clips omit their movement trajectory while preserving bone poses.
    /// Empty retains root motion, as the source model stores it.
    pub in_place_activities: &'a [&'a str],
    /// The image file a texture (`.vtex` path) is written to, relative to the `.glb`.
    pub texture_uri: &'a dyn Fn(&str) -> String,
    /// What the file says wrote it (glTF's `asset.generator`).
    pub generator: &'a str,
}

impl<'a> ModelOptions<'a> {
    /// Options for a static model with unchanged root motion. Set the skeleton, clips and
    /// other choices explicitly; struct update syntax keeps callers independent of new options.
    pub fn new(texture_uri: &'a dyn Fn(&str) -> String) -> Self {
        Self {
            meshes: None,
            skeleton: false,
            anims: &[],
            in_place_activities: &[],
            texture_uri,
            generator: "heatel",
        }
    }
}

/// Fills in the morph targets of the kept meshes that have a morph set, out of its atlas.
/// Multi-buffer meshes lay their vertex buffers out sequentially in the morph grid.
fn morph_targets(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    model: &mut Model,
    meshes: Option<&[&str]>,
    budget: &mut Budget,
) -> Result<()> {
    let kept = model
        .meshes
        .iter_mut()
        .filter(|m| meshes.is_none_or(|keep| keep.contains(&m.name.as_str())));
    for mesh in kept {
        let Some(set) = &mesh.morph else {
            continue;
        };
        let total_vertices: usize = mesh
            .vertices
            .iter()
            .map(crate::vertices::Vertices::len)
            .sum();
        if total_vertices == 0 || mesh.draws().next().is_none() {
            continue;
        }
        let atlas = Texture::parse_in(
            &read_from_in(src, packages, &format!("{}_c", set.atlas), budget)?,
            budget,
        )?;
        let size = (atlas.width() as usize, atlas.height() as usize);
        let rgba_len = size
            .0
            .checked_mul(size.1)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| malformed("morph set", "atlas size overflow"))?;
        budget.charge(rgba_len)?;
        mesh.targets = set.targets_in(&atlas.to_rgba8()?, size, total_vertices, budget)?;
    }
    Ok(())
}

/// Converts the model at `path` (`models/.../x.vmdl_c`) from the first of `packages` that has
/// it, with the materials it uses read from the same packages.
///
/// The `.glb` names each image by `options.texture_uri`; write each of
/// [`ExportedModel::textures`] there with [`ExportedTexture::to_png`] or
/// [`ExportedTexture::to_ktx2`].
pub fn export_model(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
    options: &ModelOptions<'_>,
) -> Result<ExportedModel> {
    export_model_in_group(src, packages, path, options, None)
}

/// Memory budget for a full mounted model export (model, animations, morphs, materials, and GLB).
const MAX_EXPORT_BYTES: usize = 768 << 20;

/// [`export_model`] with the model's skin `group` (a name of its material groups, `"1"` for the
/// sentry ward's) in place of its default one: each draw call's material is swapped for the one
/// the group lists at the same place. A group the model lacks is an error.
pub fn export_model_in_group(
    src: &(impl Source + ?Sized),
    packages: &[&Vpk],
    path: &str,
    options: &ModelOptions<'_>,
    group: Option<&str>,
) -> Result<ExportedModel> {
    let ModelOptions {
        meshes,
        skeleton,
        anims,
        in_place_activities,
        texture_uri,
        generator,
    } = *options;
    let mut budget = Budget::with_limit("export", MAX_EXPORT_BYTES);
    let bytes = read_from_in(src, packages, path, &mut budget)?;
    let resource = Resource::parse_in(&bytes, &mut budget)?;
    let (data, ctrl) = Model::decode_blocks(&resource, &mut budget)?;
    let mut model = Model::read_parts(
        &resource,
        &data,
        &ctrl,
        MeshSelection::new(&data, meshes),
        Some(
            &mut |path, budget| match read_from_in(src, packages, path, budget) {
                Err(Error::NotFound(_)) if skeleton && !anims.is_empty() => Ok(None),
                result => result.map(Some),
            },
        ),
        &mut budget,
    )?;
    if let Some(group) = group {
        model.use_material_group(group)?;
    }
    morph_targets(src, packages, &mut model, meshes, &mut budget)?;
    let clips = if skeleton {
        read_clips_with_ctrl(
            &resource,
            &data,
            &ctrl,
            anims,
            in_place_activities,
            &mut budget,
            Some(&mut |path, budget| read_from_in(src, packages, path, budget)),
        )?
        .into_iter()
        .filter(|clip| clip_has_bound_channels(clip, &model, meshes))
        .collect()
    } else {
        Vec::new()
    };
    let mut materials = HashMap::new();
    let used = model
        .meshes
        .iter()
        .filter(|m| meshes.is_none_or(|keep| keep.contains(&m.name.as_str())))
        .flat_map(crate::model::Mesh::draws)
        .map(|p| p.material.as_str());
    for material in used {
        if materials.contains_key(material) || material.is_empty() {
            continue;
        }
        let bytes = read_from_in(src, packages, &format!("{material}_c"), &mut budget)?;
        let resource = Resource::parse(&bytes)?;
        if let Some(data) = resource.data_in(&mut budget) {
            materials.insert(material.to_owned(), Material::from_vmat(material, &data?)?);
        }
    }
    let options = GltfOptions {
        name: path,
        meshes,
        skeleton,
        materials: &materials,
        texture_uri,
        clips: &clips,
        generator,
    };
    let (glb, mut textures) = write_glb_in(&model, &options, &mut budget)?;
    textures.sort();
    Ok(ExportedModel {
        glb,
        textures,
        clips: clips
            .iter()
            .map(|c| ExportedClip {
                name: c.name.clone(),
                duration: c.duration(),
            })
            .collect(),
    })
}

impl ExportedTexture {
    pub(crate) fn uses_basisu(&self) -> bool {
        self.uri
            .split(['?', '#'])
            .next()
            .and_then(|path| path.rsplit_once('.'))
            .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("ktx2"))
    }

    /// The image as a PNG of its largest level: `source` (the decoded [`vtex`](Self::vtex))
    /// with its channels [packed](Pack::apply) when the image is made of them. BC5 normal maps
    /// get their positive Z channel reconstructed.
    pub fn to_png(&self, source: &Texture) -> Result<Vec<u8>> {
        let mut pixels = source.rgba8_level(0, self.role == Role::Normal)?;
        if let Some(pack) = self.pack {
            pack.apply(&mut pixels);
        }
        source.encode_png(&pixels)
    }

    /// The glTF companion image as Basis Universal UASTC in KTX2, with a full mip pyramid.
    /// Its base dimensions are rounded up to multiples of four, resampling as needed.
    pub fn to_ktx2(&self, source: &Texture) -> Result<Vec<u8>> {
        crate::texture::uastc::encode(
            source,
            self.role.encoding(),
            self.role == Role::Normal,
            |pixels| {
                if let Some(pack) = self.pack {
                    pack.apply(pixels);
                }
            },
        )
    }

    /// A standalone KTX2 file with native Vulkan formats: `source` (the decoded
    /// [`vtex`](Self::vtex)) as Dota stores it where a GPU samples it so (its block format, its
    /// levels); a DXT5 colour without its alpha as BC1, exactly; an image made from the texture
    /// (packed channels, a normal Dota keeps in DXT5's alpha and green, a PNG it stores)
    /// compressed from its decoded levels to BC5 for a normal, BC3 for an image with alpha, BC1
    /// otherwise.
    #[cfg(feature = "encode")]
    pub fn to_native_ktx2(&self, source: &Texture) -> Result<Vec<u8>> {
        let encoding = self.role.encoding();
        let image = match self.pack {
            None if source.gpu_ready() && source.format() != PixelFormat::Rgba8 => {
                return Ok(source.to_ktx2(encoding));
            }
            Some(Pack::Rgb) if source.format() == PixelFormat::Bc3 => source.bc3_colour_as_bc1()?,
            pack => {
                let mut levels = source.levels_rgba8()?;
                if let Some(pack) = pack {
                    levels.iter_mut().for_each(|level| pack.apply(level));
                }
                let translucent = levels[0].as_chunks::<4>().0.iter().any(|px| px[3] < 255);
                let format = match (self.role, pack) {
                    // Its blue is worked out from red and green when drawn.
                    (Role::Normal, None | Some(Pack::Rgb)) => PixelFormat::Bc5,
                    (_, None) if translucent => PixelFormat::Bc3,
                    _ => PixelFormat::Bc1,
                };
                Texture::from_rgba8_levels(source.width(), source.height(), levels)?
                    .with_mips(encoding)
                    .compressed(format, encoding)?
            }
        };
        Ok(image.to_ktx2(encoding))
    }
}

/// Whether `clip` binds at least one bone or morph-weight channel on `model`'s kept meshes.
fn clip_has_bound_channels(
    clip: &crate::anim::Clip,
    model: &Model,
    meshes: Option<&[&str]>,
) -> bool {
    if !model.bones.is_empty() && !clip.tracks.bones.is_empty() {
        return true;
    }
    if clip.tracks.morphs.is_empty() {
        return false;
    }
    model.meshes.iter().any(|mesh| {
        meshes.is_none_or(|keep| keep.contains(&mesh.name.as_str()))
            && !mesh.targets.is_empty()
            && mesh.draws().next().is_some()
            && mesh.morph.as_ref().is_some_and(|set| {
                !set.flex.rules.is_empty()
                    && set.flex.controllers.iter().any(|controller| {
                        clip.tracks.morphs.iter().any(|track| {
                            track.name == controller.name && !track.keys.times.is_empty()
                        })
                    })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{Clip, ClipTracks};
    use crate::model::{Mesh, Model, Primitive};
    use crate::vertices::Vertices;

    #[test]
    fn clip_bound_channel_filter_drops_empty_clips_on_boneless_models() {
        let model = Model {
            bones: Vec::new(),
            meshes: vec![Mesh {
                name: "fx".into(),
                vertices: vec![Vertices {
                    positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    ..Vertices::default()
                }],
                primitives: vec![Primitive {
                    vertices: 0,
                    indices: vec![0, 1, 2],
                    material: String::new(),
                    tint: None,
                }],
                morph: None,
                targets: Vec::new(),
            }],
            material_groups: Vec::new(),
            attachments: Vec::new(),
        };
        let empty_clip = Clip {
            name: "bindPose".into(),
            tracks: ClipTracks::default(),
        };
        assert!(!clip_has_bound_channels(&empty_clip, &model, None));
    }
}
