mod convert;
mod inputs;
mod pack;
mod source2;
mod vmat;

pub(crate) use convert::{
    GltfMaterial, Images, convert, convert_world, extensions_used, linear_tint,
};
pub use pack::{Pack, orm_uri};
pub use source2::{MaterialParameter, Source2Material};
pub use vmat::{Alpha, Material};

/// Returns the shader name without its file extension (for example `"hero.vfx"` → `"hero"`).
pub fn shader_stem(shader: &str) -> &str {
    shader.rsplit_once('.').map_or(shader, |(stem, _)| stem)
}
