//! A render mesh's morph set (its `MRPH` block, Source 2's `CMorphSetData`): the per-vertex
//! deltas of each of its flexes, packed as rectangles of a texture atlas (the mesh's
//! `_vmorf.vtex`), and the flex controllers and rules that weigh them.
//!
//! The atlas stores each delta as an RGBA8 texel scaled into its rectangle's range (`offset +
//! range * texel / 255`); a mesh's vertex `i` is texel `(i % width, i / width)` of the morph
//! set's own `width x height` grid, which each rectangle covers a part of from its source in the
//! atlas. The first bundle of a rectangle holds the position delta (and a speed), the second the
//! normal delta (and a wrinkle weight).

use crate::budget::Budget;
use crate::coords::{self, finite, max_ordered, min_ordered};
use crate::error::{Result, malformed};
use crate::kv3::Value;

const WHAT: &str = "morph set";
/// Most texels of a morph set's grid (its vertices), of flexes and of rectangles per flex; a hero
/// head has ~4000 vertices and ~50 flexes of one rectangle each.
const MAX_TEXELS: usize = 1 << 22;
const MAX_FLEXES: usize = 512;
const MAX_RECTS: usize = 1 << 12;
/// Most controllers, rules and operations of a rule.
const MAX_CONTROLLERS: usize = 256;
const MAX_OPS: usize = 256;
/// A delta smaller than this (metres, or a normal's units) moves nothing.
const NOTHING: f32 = 1e-6;

/// What one bundle of a rectangle holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bundle {
    PositionSpeed,
    NormalWrinkle,
    Other,
}

/// Where one bundle's texels are in the atlas, and their scale.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    u: f32,
    v: f32,
    offsets: [f32; 4],
    ranges: [f32; 4],
}

/// A rectangle of a flex's deltas: its place in the grid, its size in the atlas (a fraction of
/// it) and its bundles' sources.
#[derive(Clone, Debug, PartialEq)]
struct Rect {
    x: usize,
    y: usize,
    width: f32,
    height: f32,
    sources: Vec<Source>,
}

/// A flex controller: what animation, phonemes and scenes set, within its range.
#[derive(Clone, Debug, PartialEq)]
pub struct Controller {
    /// Its name (`jawOpen`), by which every model of a character shares it.
    pub name: String,
    /// Its range: a value is held within it before the rules read it.
    pub min: f32,
    /// See [`min`](Self::min).
    pub max: f32,
}

/// One step of a flex rule, Source's `FLEX_OP_*`: a stack machine that works out a flex's
/// weight from the controllers (`Fetch1`) and the flexes before it (`Fetch2`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// Pushes a number.
    Const(f32),
    /// Pushes a controller's value (an index of [`Flex::controllers`]).
    Fetch1(usize),
    /// Pushes a flex's weight worked out by an earlier rule (an index of [`Flex::descs`]).
    Fetch2(usize),
    /// Pops two values and pushes their sum.
    Add,
    /// Pops `b`, then `a`, and pushes `a - b`.
    Sub,
    /// Pops two values and pushes their product.
    Mul,
    /// Pops `b`, then `a`, and pushes `a / b`, or 0 when `b` is not above 0.0001.
    Div,
    /// Negates the top value.
    Neg,
    /// Pops two values and pushes the larger.
    Max,
    /// Pops two values and pushes the smaller.
    Min,
}

/// How each flex's weight is worked out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flex {
    /// The flexes by index (Source's `m_FlexDesc`, FACS names).
    pub descs: Vec<String>,
    /// The controllers the rules read.
    pub controllers: Vec<Controller>,
    /// Rules in order: the flex each sets and its operations.
    pub rules: Vec<(usize, Vec<Op>)>,
}

/// A morph target: one flex's deltas over a vertex buffer, in glTF's frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Its flex, an index of [`Flex::descs`].
    pub desc: usize,
    /// Per vertex, its position's delta (metres).
    pub positions: Vec<[f32; 3]>,
    /// Per vertex, its normal's delta.
    pub normals: Vec<[f32; 3]>,
}

/// A mesh's morph set as its `MRPH` block describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphSet {
    width: usize,
    height: usize,
    bundles: Vec<Bundle>,
    /// Per flex (index of `flex.descs`), its rectangles.
    rects: Vec<Vec<Rect>>,
    /// The atlas texture (`models/.../x_vmorf.vtex`).
    pub atlas: String,
    /// How the flexes' weights are worked out.
    pub flex: Flex,
}

fn four(v: Option<&Value>) -> Result<[f32; 4]> {
    v.and_then(Value::f32_array)
        .ok_or_else(|| malformed(WHAT, "a bundle's range"))
}

impl MorphSet {
    /// The morph set of `MRPH` block `data`, its atlas named by the mesh's `morph_texture`.
    ///
    /// # Errors
    ///
    /// A grid without its size or past 4 Mi texels, more than 512 flexes or 256 controllers,
    /// a rectangle or controller without its numbers, and a rule that reads past the
    /// controllers or flexes. A rule with an operation not known here is left out.
    pub fn read(data: &Value, atlas: &str) -> Result<Self> {
        Self::read_in(data, atlas, &mut Budget::named(WHAT))
    }

    /// Reads the grid, rectangle sources and controller rules within a shared budget.
    pub fn read_in(data: &Value, atlas: &str, budget: &mut Budget) -> Result<Self> {
        let (Some(width), Some(height)) =
            (data.usize_field("m_nWidth"), data.usize_field("m_nHeight"))
        else {
            return Err(malformed(WHAT, "no grid size"));
        };
        if width.max(1).saturating_mul(height.max(1)) > MAX_TEXELS {
            return Err(malformed(WHAT, format!("a grid of {width} x {height}")));
        }
        let types = data.array("m_bundleTypes");
        budget.slots::<Bundle>(types.len())?;
        let bundles = types
            .iter()
            .map(|b| match b.as_str() {
                Some("MORPH_BUNDLE_TYPE_POSITION_SPEED") => Bundle::PositionSpeed,
                Some("MORPH_BUNDLE_TYPE_NORMAL_WRINKLE") => Bundle::NormalWrinkle,
                _ => Bundle::Other,
            })
            .collect();
        let datas = data.array("m_morphDatas");
        if datas.len() > MAX_FLEXES {
            return Err(malformed(WHAT, format!("{} flexes", datas.len())));
        }
        budget.slots::<Vec<Rect>>(datas.len())?;
        let rects = datas
            .iter()
            .map(|data| rects(data, width, height, budget))
            .collect::<Result<_>>()?;
        Ok(Self {
            width,
            height,
            bundles,
            rects,
            atlas: budget.copy(atlas)?,
            flex: Flex::read(data, budget)?,
        })
    }

    /// The deltas of every flex that moves a vertex of a buffer of `vertices`, out of the atlas
    /// (`width x height` RGBA8 texels), in flex order, bounded by a default [`Budget`].
    ///
    /// # Errors
    ///
    /// An atlas of the wrong length, more vertices than the grid has texels, a rectangle past
    /// the grid or the atlas, or targets that exceed the default budget.
    pub fn targets(
        &self,
        atlas: &[u8],
        size: (usize, usize),
        vertices: usize,
    ) -> Result<Vec<Target>> {
        self.targets_in(atlas, size, vertices, &mut Budget::named(WHAT))
    }

    /// Like [`targets`](Self::targets), charging the target buffers to `budget` before
    /// allocating them.
    pub fn targets_in(
        &self,
        atlas: &[u8],
        size: (usize, usize),
        vertices: usize,
        budget: &mut Budget,
    ) -> Result<Vec<Target>> {
        let (aw, ah) = size;
        let expected = aw.checked_mul(ah).and_then(|texels| texels.checked_mul(4));
        if expected != Some(atlas.len()) {
            return Err(malformed(WHAT, "an atlas of the wrong size"));
        }
        if vertices > self.width * self.height {
            return Err(malformed(WHAT, "more vertices than the grid has texels"));
        }
        let per_target = vertices
            .checked_mul(2 * size_of::<[f32; 3]>())
            .and_then(|bytes| bytes.checked_add(size_of::<Target>()))
            .ok_or_else(|| malformed(WHAT, "morph targets overflow"))?;
        let total = self
            .rects
            .len()
            .checked_mul(per_target)
            .ok_or_else(|| malformed(WHAT, "morph targets overflow"))?;
        budget.charge(total)?;
        let mut out = Vec::with_capacity(self.rects.len());
        for (desc, rects) in self.rects.iter().enumerate() {
            let mut target = Target {
                desc,
                positions: vec![[0.0; 3]; vertices],
                normals: vec![[0.0; 3]; vertices],
            };
            for rect in rects {
                self.place(rect, atlas, size, &mut target, budget)?;
            }
            let moves = |list: &[[f32; 3]]| list.iter().flatten().any(|d| d.abs() > NOTHING);
            if moves(&target.positions) || moves(&target.normals) {
                out.push(target);
            }
        }
        Ok(out)
    }

    /// Writes one rectangle's deltas into `target`.
    fn place(
        &self,
        rect: &Rect,
        atlas: &[u8],
        (aw, ah): (usize, usize),
        target: &mut Target,
        budget: &mut Budget,
    ) -> Result<()> {
        let texels = |f: f32, of: usize| (f * of as f32).round_ties_even() as usize;
        let (rw, rh) = (texels(rect.width, aw), texels(rect.height, ah));
        if rect.x.checked_add(rw).is_none_or(|end| end > self.width)
            || rect.y.checked_add(rh).is_none_or(|end| end > self.height)
        {
            return Err(malformed(WHAT, "a rectangle past the grid"));
        }
        if rw == 0 || rh == 0 {
            return Ok(());
        }
        for (source, kind) in rect.sources.iter().zip(&self.bundles) {
            let list = match kind {
                Bundle::PositionSpeed => &mut target.positions,
                Bundle::NormalWrinkle => &mut target.normals,
                Bundle::Other => continue,
            };
            let (su, sv) = (texels(source.u, aw), texels(source.v, ah));
            if su.checked_add(rw).is_none_or(|end| end > aw)
                || sv.checked_add(rh).is_none_or(|end| end > ah)
            {
                return Err(malformed(WHAT, "a rectangle past the atlas"));
            }
            budget.charge(rw.saturating_mul(rh).saturating_mul(size_of::<[f32; 3]>()))?;
            for row in 0..rh {
                for col in 0..rw {
                    let vertex = (rect.y + row) * self.width + rect.x + col;
                    let Some(slot) = list.get_mut(vertex) else {
                        continue;
                    };
                    let at = ((sv + row) * aw + su + col) * 4;
                    let delta: [f32; 3] = std::array::from_fn(|c| {
                        unquantize(atlas[at + c], source.offsets[c], source.ranges[c])
                    });
                    *slot = match kind {
                        Bundle::PositionSpeed => coords::position(delta),
                        _ => coords::direction(delta),
                    };
                }
            }
        }
        Ok(())
    }
}

// The compiler puts rest on the nearest quantization level of each component.
// Cancel its rounding residue before converting to glTF coordinates.
fn unquantize(byte: u8, offset: f32, range: f32) -> f32 {
    let value = f32::from(byte) / 255.0 * range + offset;
    if value.abs() < range.abs() / 510.0 {
        0.0
    } else {
        value
    }
}

/// A flex's rectangles (`m_morphRectDatas`).
fn rects(
    data: &Value,
    grid_width: usize,
    grid_height: usize,
    budget: &mut Budget,
) -> Result<Vec<Rect>> {
    let list = data.array("m_morphRectDatas");
    if list.len() > MAX_RECTS {
        return Err(malformed(
            WHAT,
            format!("{} rectangles of one flex", list.len()),
        ));
    }
    budget.slots::<Rect>(list.len())?;
    list.iter()
        .map(|r| {
            let at = (r.usize_field("m_nXLeftDst"), r.usize_field("m_nYTopDst"));
            let size = (r.f32_field("m_flUWidthSrc"), r.f32_field("m_flVHeightSrc"));
            let ((Some(x), Some(y)), (Some(width), Some(height))) = (at, size) else {
                return Err(malformed(WHAT, "a rectangle without its place or size"));
            };
            if x > grid_width || y > grid_height {
                return Err(malformed(WHAT, "a rectangle past the grid"));
            }
            let fraction = |f: f32| (0.0..=1.0).contains(&f);
            let bundles = r.array("m_bundleDatas");
            budget.slots::<Source>(bundles.len())?;
            let sources = bundles
                .iter()
                .map(|b| {
                    let (Some(u), Some(v)) =
                        (b.f32_field("m_flULeftSrc"), b.f32_field("m_flVTopSrc"))
                    else {
                        return Err(malformed(WHAT, "a bundle without its place"));
                    };
                    if !fraction(u) || !fraction(v) {
                        return Err(malformed(WHAT, "a bundle outside the atlas"));
                    }
                    Ok(Source {
                        u,
                        v,
                        offsets: four(b.get("m_offsets"))?,
                        ranges: four(b.get("m_ranges"))?,
                    })
                })
                .collect::<Result<_>>()?;
            if !fraction(width) || !fraction(height) {
                return Err(malformed(WHAT, "a rectangle larger than the atlas"));
            }
            Ok(Rect {
                x,
                y,
                width,
                height,
                sources,
            })
        })
        .collect()
}

impl Flex {
    /// Runs the mesh's rules in order over its controller values in model units.
    ///
    /// `weights` has one entry per description and is reset before evaluating the rules.
    /// `stack` is reusable scratch space. An invalid rule or non-finite result is an error.
    pub fn weights(
        &self,
        controllers: &[f32],
        weights: &mut [f32],
        stack: &mut Vec<f32>,
    ) -> Result<()> {
        if controllers.len() != self.controllers.len() || weights.len() != self.descs.len() {
            return Err(flex_error("controller or description count"));
        }
        weights.fill(0.0);
        for (desc, ops) in &self.rules {
            let weight = evaluate(ops, controllers, weights, stack)?;
            *weights
                .get_mut(*desc)
                .ok_or_else(|| flex_error("destination index"))? = weight;
        }
        Ok(())
    }

    /// `m_FlexDesc`, `m_FlexControllers` and `m_FlexRules`. Rules with an operation this reader
    /// does not know are left out whole (their flex keeps its rest weight); a malformed one is
    /// an error.
    fn read(data: &Value, budget: &mut Budget) -> Result<Self> {
        let descriptions = data.array("m_FlexDesc");
        let list = data.array("m_FlexControllers");
        if descriptions.len() > MAX_FLEXES || list.len() > MAX_CONTROLLERS {
            return Err(malformed(WHAT, "too many flexes or controllers"));
        }
        budget.slots::<String>(descriptions.len())?;
        budget.slots::<Controller>(list.len())?;
        let descs = descriptions
            .iter()
            .map(|d| budget.copy(d.str_field("m_szFacs").unwrap_or_default()))
            .collect::<Result<Vec<_>>>()?;
        let controllers = list
            .iter()
            .map(|c| {
                match (
                    c.str_field("m_szName"),
                    c.f32_field("min"),
                    c.f32_field("max"),
                ) {
                    (Some(name), Some(min), Some(max)) if min <= max => Ok(Controller {
                        name: budget.copy(name)?,
                        min,
                        max,
                    }),
                    _ => Err(malformed(WHAT, "a controller without its name or range")),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let rules_list = data.array("m_FlexRules");
        if rules_list.len() > MAX_FLEXES {
            return Err(malformed(WHAT, "too many flex rules"));
        }
        budget.slots::<(usize, Vec<Op>)>(rules_list.len())?;
        let mut rules = Vec::with_capacity(rules_list.len());
        for rule in rules_list {
            let flex = rule.usize_field("m_nFlex").filter(|&f| f < descs.len());
            let ops = rule.array("m_FlexOps");
            let (Some(flex), true) = (flex, ops.len() <= MAX_OPS) else {
                return Err(malformed(WHAT, "a rule of no flex, or too long"));
            };
            budget.slots::<Op>(ops.len())?;
            let mut decoded = Vec::with_capacity(ops.len());
            for value in ops {
                if let Some(op) = op(value, descs.len(), controllers.len())? {
                    decoded.push(op);
                }
            }
            if decoded.len() == ops.len() && balanced(&decoded) {
                rules.push((flex, decoded));
            }
        }
        Ok(Self {
            descs,
            controllers,
            rules,
        })
    }
}

/// One operation: none for an operation not known here; an error for one that reads past the
/// controllers or flexes.
fn op(op: &Value, descs: usize, controllers: usize) -> Result<Option<Op>> {
    let data = op.get("m_Data").and_then(Value::as_i64).unwrap_or(0);
    let slot = |of: usize| {
        usize::try_from(data)
            .ok()
            .filter(|&i| i < of)
            .ok_or_else(|| malformed(WHAT, format!("an operation reading {data} of {of}")))
    };
    Ok(Some(match op.get("m_OpCode").and_then(Value::as_str) {
        Some("FLEX_OP_CONST") => Op::Const(finite(f32::from_bits(data as i32 as u32))),
        Some("FLEX_OP_FETCH1") => Op::Fetch1(slot(controllers)?),
        Some("FLEX_OP_FETCH2") => Op::Fetch2(slot(descs)?),
        Some("FLEX_OP_ADD") => Op::Add,
        Some("FLEX_OP_SUB") => Op::Sub,
        Some("FLEX_OP_MUL") => Op::Mul,
        Some("FLEX_OP_DIV") => Op::Div,
        Some("FLEX_OP_NEG") => Op::Neg,
        Some("FLEX_OP_MAX") => Op::Max,
        Some("FLEX_OP_MIN") => Op::Min,
        _ => return Ok(None),
    }))
}

/// Whether a rule leaves exactly one value on the stack and never pops an empty one.
fn balanced(ops: &[Op]) -> bool {
    let mut depth: usize = 0;
    for op in ops {
        depth = match op {
            Op::Const(_) | Op::Fetch1(_) | Op::Fetch2(_) => depth + 1,
            Op::Neg if depth >= 1 => depth,
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Max | Op::Min if depth >= 2 => depth - 1,
            _ => return false,
        };
    }
    depth == 1
}

fn flex_error(detail: &str) -> crate::Error {
    malformed("flex rule", detail)
}

// A caller can also construct the public Flex and Op values directly.
pub(crate) fn evaluate(
    ops: &[Op],
    controllers: &[f32],
    descs: &[f32],
    stack: &mut Vec<f32>,
) -> Result<f32> {
    stack.clear();
    let pop = |stack: &mut Vec<f32>| {
        stack
            .pop()
            .ok_or_else(|| flex_error("flex rule stack underflow"))
    };
    for op in ops {
        let value = match *op {
            Op::Const(v) => v,
            Op::Fetch1(i) => *controllers
                .get(i)
                .ok_or_else(|| flex_error("flex controller index"))?,
            Op::Fetch2(i) => *descs
                .get(i)
                .ok_or_else(|| flex_error("flex description index"))?,
            Op::Neg => -pop(stack)?,
            binary => {
                let b = pop(stack)?;
                let a = pop(stack)?;
                match binary {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div if b <= 1e-4 => 0.0,
                    Op::Div => a / b,
                    Op::Max => max_ordered(a, b),
                    Op::Min => min_ordered(a, b),
                    _ => return Err(flex_error("invalid binary flex operation")),
                }
            }
        };
        if !value.is_finite() {
            return Err(flex_error("non-finite flex rule result"));
        }
        stack.push(value);
    }
    match stack.as_slice() {
        [weight] => Ok(*weight),
        _ => Err(flex_error("flex rule result count")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_morph_level_is_exact_but_adjacent_levels_still_move() {
        let range = 1.375;
        let offset = -127.0 * range / 255.0;
        assert_eq!(unquantize(127, offset, range), 0.0);
        assert!((unquantize(128, offset, range) - range / 255.0).abs() < 1e-7);
        assert!((unquantize(126, offset, range) + range / 255.0).abs() < 1e-7);
        assert_eq!(unquantize(127, 0.25, 0.0), 0.25);
    }

    #[test]
    fn audit_half_texel_rectangles_use_the_even_atlas_coordinate() {
        let source = Source {
            u: 0.25,
            v: 0.0,
            offsets: [0.0; 4],
            ranges: [1.0; 4],
        };
        let set = MorphSet {
            width: 1,
            height: 1,
            bundles: vec![Bundle::NormalWrinkle],
            rects: vec![vec![Rect {
                x: 0,
                y: 0,
                width: 0.5,
                height: 1.0,
                sources: vec![source],
            }]],
            atlas: String::new(),
            flex: Flex::default(),
        };
        let atlas = [255, 0, 0, 0, 0, 255, 0, 0];
        let targets = set.targets(&atlas, (2, 1), 1).unwrap();
        assert_eq!(targets[0].normals, [coords::direction([1.0, 0.0, 0.0])]);
    }

    #[test]
    fn morph_metadata_charges_the_shared_budget() {
        let data = Value::object([("m_nWidth", Value::int(1)), ("m_nHeight", Value::int(1))]);
        assert!(MorphSet::read_in(&data, "atlas", &mut Budget::new(5)).is_err());
        assert!(MorphSet::read_in(&data, "atlas", &mut Budget::new(21)).is_ok());
    }
}
