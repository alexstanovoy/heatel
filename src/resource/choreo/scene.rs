//! Binary VCD scene records use the enclosing list's string indices. Counts and nesting
//! are fixed-width: scene, actor, channel, event, track and finally curve samples.

use super::{WHAT, add, object};
use crate::Budget;
use crate::bytes::Cursor;
use crate::error::{Result, malformed};
use crate::kv3::{Object, Value};

pub(super) fn read(bytes: &[u8], strings: &[&str], budget: &mut Budget) -> Result<Object> {
    let mut c = Cursor::new(bytes, WHAT);
    if c.take(4)? != b"bvcd" {
        return Err(malformed(WHAT, "missing BVCD signature"));
    }
    let version = c.u8()?;
    if !matches!(version, 8 | 17 | 19) {
        return Err(malformed(
            WHAT,
            format!("unsupported BVCD version {version}"),
        ));
    }
    let crc = c.u32()?;
    let mut reader = Reader {
        c,
        strings,
        budget,
        version,
    };
    let events = reader.list(Reader::event)?;
    let actors = reader.list(Reader::actor)?;
    let ramp = reader.curve()?;
    let ignore = reader.flag()?;
    // CS2 v17 appends one zero after the flag. Dota and Deadlock v19 omit the padding.
    if !reader.c.rest().is_empty() && !(matches!(version, 17 | 19) && reader.c.rest() == [0]) {
        return Err(malformed(WHAT, "bytes after scene"));
    }
    let mut out = object(
        [
            ("version", u32::from(version).into()),
            ("crc", crc.into()),
            ("events", events),
            ("actors", actors),
            ("ignorePhonemes", ignore.into()),
        ],
        reader.budget,
    )?;
    ramp.attach(&mut out, "scene_ramp", reader.budget)?;
    Ok(out)
}

struct Reader<'a, 'b> {
    c: Cursor<'a>,
    strings: &'b [&'b str],
    budget: &'b mut Budget,
    version: u8,
}

struct Curve {
    samples: Value,
    left_edge: Option<Value>,
    right_edge: Option<Value>,
}

impl Curve {
    fn attach(self, row: &mut Object, key: &str, budget: &mut Budget) -> Result<()> {
        add(row, key, self.samples, budget)?;
        let (left, right) = if key == "stereo" {
            ("stereo_left_edge", "stereo_right_edge")
        } else {
            ("left_edge", "right_edge")
        };
        if let Some(edge) = self.left_edge {
            add(row, left, edge, budget)?;
        }
        if let Some(edge) = self.right_edge {
            add(row, right, edge, budget)?;
        }
        Ok(())
    }
}

impl Reader<'_, '_> {
    fn text(&mut self) -> Result<Value> {
        let index = self.c.len32()?;
        let text = self
            .strings
            .get(index)
            .ok_or_else(|| malformed(WHAT, "string index"))?;
        self.budget.copy(text).map(Value::String)
    }

    fn flag(&mut self) -> Result<bool> {
        match self.c.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(malformed(WHAT, "invalid boolean")),
        }
    }

    fn number(&mut self) -> Result<Value> {
        let value = f32::from_bits(self.c.u32()?);
        if !value.is_finite() {
            return Err(malformed(WHAT, "non-finite number"));
        }
        Ok(value.into())
    }

    fn list(&mut self, mut item: impl FnMut(&mut Self) -> Result<Value>) -> Result<Value> {
        let count = usize::from(self.c.u8()?);
        self.budget.slots::<Value>(count)?;
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(item(self)?);
        }
        Ok(items.into())
    }

    fn actor(&mut self) -> Result<Value> {
        object(
            [
                ("name", self.text()?),
                ("channels", self.list(Self::channel)?),
                ("active", self.flag()?.into()),
            ],
            self.budget,
        )
        .map(Value::Object)
    }

    fn channel(&mut self) -> Result<Value> {
        object(
            [
                ("name", self.text()?),
                ("events", self.list(Self::event)?),
                ("active", self.flag()?.into()),
            ],
            self.budget,
        )
        .map(Value::Object)
    }

    fn event(&mut self) -> Result<Value> {
        let tag = self.c.u8()?;
        let kind = event_type(tag, self.version)?;
        let name = self.text()?;
        let preferred_name = if self.version >= 19 {
            Some(self.text()?)
        } else {
            None
        };
        let mut event = object(
            [
                ("type", self.budget.copy(kind)?.into()),
                ("name", name),
                ("start_time", self.number()?),
                ("end_time", self.number()?),
                ("param", self.text()?),
                ("param2", self.text()?),
                ("param3", self.text()?),
            ],
            self.budget,
        )?;
        if let Some(preferred_name) = preferred_name {
            add(&mut event, "preferred_name", preferred_name, self.budget)?;
        }
        self.curve()?
            .attach(&mut event, "event_ramp", self.budget)?;
        let flags = self.c.u8()?;
        add(&mut event, "flags", u32::from(flags).into(), self.budget)?;
        add(&mut event, "distancetotarget", self.number()?, self.budget)?;
        for (key, absolute) in [
            ("tags", false),
            ("flextimingtags", false),
            ("playback_time", true),
            ("shifted_time", true),
        ] {
            let tags = self.list(|r| r.tag(absolute))?;
            add(&mut event, key, tags, self.budget)?;
        }
        if kind == "gesture" {
            add(&mut event, "sequenceduration", self.number()?, self.budget)?;
        }
        if self.flag()? {
            add(&mut event, "relativetag_name", self.text()?, self.budget)?;
            add(&mut event, "relativetag_sound", self.text()?, self.budget)?;
        }
        add(&mut event, "samples_use_time", true.into(), self.budget)?;
        add(
            &mut event,
            "flexanimations",
            self.list(Self::track)?,
            self.budget,
        )?;
        if kind == "loop" {
            let n = self.c.u8()?;
            let n = if n == 255 { -1 } else { i32::from(n) };
            add(&mut event, "loopcount", n.into(), self.budget)?;
        } else if kind == "speak" {
            if self.version < 17 {
                add(
                    &mut event,
                    "cctype",
                    u32::from(self.c.u8()?).into(),
                    self.budget,
                )?;
                add(&mut event, "cctoken", self.text()?, self.budget)?;
            }
            add(
                &mut event,
                "speak_flags",
                u32::from(self.c.u8()?).into(),
                self.budget,
            )?;
            add(&mut event, "startdelay", self.number()?, self.budget)?;
        }
        add(
            &mut event,
            "constrainedEventID",
            self.c.i32()?.into(),
            self.budget,
        )?;
        add(&mut event, "eventID", self.c.i32()?.into(), self.budget)?;
        Ok(event.into())
    }

    fn tag(&mut self, absolute: bool) -> Result<Value> {
        let name = self.text()?;
        let fraction = if absolute {
            f32::from(self.c.u16()? as i16) / 4096.0
        } else {
            f32::from(self.c.u8()?) / 255.0
        };
        object([("name", name), ("fraction", fraction.into())], self.budget).map(Value::Object)
    }

    fn track(&mut self) -> Result<Value> {
        let name = self.text()?;
        let flags = self.c.u8()?;
        let mut track = object(
            [
                ("name", name),
                ("disabled", (flags & 1 == 0).into()),
                ("combo", (flags & 2 != 0).into()),
                ("min", self.number()?),
                ("max", self.number()?),
            ],
            self.budget,
        )?;
        self.curve()?.attach(&mut track, "samples", self.budget)?;
        if flags & 2 != 0 {
            self.curve()?.attach(&mut track, "stereo", self.budget)?;
        }
        Ok(track.into())
    }

    fn curve(&mut self) -> Result<Curve> {
        let count = usize::from(self.c.u16()?);
        if count > self.c.remaining() / 7 {
            return Err(malformed(WHAT, "truncated sample table"));
        }
        self.budget.slots::<Value>(count)?;
        let mut samples = Vec::with_capacity(count);
        for _ in 0..count {
            let mut sample = object(
                [
                    ("time", self.number()?),
                    ("value", (f32::from(self.c.u8()?) / 255.0).into()),
                ],
                self.budget,
            )?;
            if self.flag()? {
                add(&mut sample, "bezier", self.bezier()?, self.budget)?;
            }
            match self.c.u8()? {
                0 => (),
                1 => {
                    add(&mut sample, "curvetype", self.interpolation()?, self.budget)?;
                    if self.c.take(2)? != [0, 0] {
                        return Err(malformed(WHAT, "invalid curve type terminator"));
                    }
                }
                _ => return Err(malformed(WHAT, "unknown curve sample tag")),
            }
            samples.push(sample.into());
        }
        let (left_edge, right_edge) = if self.version >= 16 {
            (self.edge()?, self.edge()?)
        } else {
            (None, None)
        };
        Ok(Curve {
            samples: samples.into(),
            left_edge,
            right_edge,
        })
    }

    fn interpolation(&mut self) -> Result<Value> {
        let outgoing = self.c.u8()?;
        let incoming = self.c.u8()?;
        if outgoing > 16 || incoming > 16 {
            return Err(malformed(WHAT, "invalid interpolation type"));
        }
        object(
            [
                ("in", u32::from(incoming).into()),
                ("out", u32::from(outgoing).into()),
            ],
            self.budget,
        )
        .map(Value::Object)
    }

    fn edge(&mut self) -> Result<Option<Value>> {
        if !self.flag()? {
            return Ok(None);
        }
        let interpolation = self.interpolation()?;
        if self.c.u16()? != 0 {
            return Err(malformed(WHAT, "invalid edge curve"));
        }
        let edge = object(
            [("type", interpolation), ("zero_value", self.number()?)],
            self.budget,
        )?;
        Ok(Some(edge.into()))
    }

    fn bezier(&mut self) -> Result<Value> {
        let flags = u32::from(self.c.u8()?);
        object(
            [
                ("flags", flags.into()),
                ("in_degrees", self.number()?),
                ("in_weight", self.number()?),
                ("out_degrees", self.number()?),
                ("out_weight", self.number()?),
            ],
            self.budget,
        )
        .map(Value::Object)
    }
}

fn event_type(tag: u8, version: u8) -> Result<&'static str> {
    const COMMON: [&str; 17] = [
        "unspecified",
        "section",
        "expression",
        "lookat",
        "moveto",
        "speak",
        "gesture",
        "sequence",
        "face",
        "firetrigger",
        "flexanimation",
        "subscene",
        "loop",
        "interrupt",
        "stoppoint",
        "permitresponses",
        "generic",
    ];
    if let Some(&name) = COMMON.get(usize::from(tag)) {
        return Ok(name);
    }
    match (version, tag) {
        (8, 17) => Ok("camera"),
        (8, 18) | (17 | 19, 17) => Ok("script"),
        (8, 19) | (17 | 19, 18) => Ok("animgraphcontroller"),
        (17 | 19, 20..=29) => Ok([
            "moodbody",
            "iklockleftarm",
            "iklockrightarm",
            "noblink",
            "ignoreai",
            "holsterweapon",
            "unholsterweapon",
            "aimat",
            "ignorecollision",
            "ignorelookats",
        ][usize::from(tag - 20)]),
        _ => Err(malformed(WHAT, "unknown event type")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flex_scene() -> Vec<u8> {
        let mut scene = b"bvcd\x11\0\0\0\0".to_vec();
        scene.extend([0, 1]); // No global events, one actor.
        scene.extend(0u32.to_le_bytes());
        scene.push(1);
        scene.extend(1u32.to_le_bytes());
        scene.extend([1, 10]); // One channel event, FLEXANIMATION.
        scene.extend(
            [2u32, 0, 1f32.to_bits(), 3, 3, 3]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        scene.extend([0; 4]); // Empty event ramp, without edges.
        scene.push(8);
        scene.extend(0f32.to_le_bytes());
        scene.extend([0; 5]); // Four tag lists and relative tag switch.
        scene.push(1);
        scene.extend(4u32.to_le_bytes()); // Track name, flags and range.
        scene.push(1);
        scene.extend([0f32, 1.0].into_iter().flat_map(f32::to_le_bytes));
        scene.extend(2u16.to_le_bytes());
        for (time, value) in [(0f32, 0), (0.75, 128)] {
            scene.extend(time.to_le_bytes());
            scene.extend([value, 0, 0]); // No Bezier or interpolation override.
        }
        scene.extend([0; 2]); // No track edges.
        scene.extend([0i32, 41].into_iter().flat_map(i32::to_le_bytes));
        scene.extend([1, 1]); // Channel and actor enabled.
        scene.extend([0; 4]); // Empty scene ramp.
        scene.push(1); // Ignore phonemes.
        scene
    }

    #[test]
    fn v17_flex_scene_projects_timed_track_and_rejects_bad_strings_and_truncation() {
        let data = flex_scene();
        let strings = ["actor", "face", "expression", "", "smile"];
        let row = read(&data, &strings, &mut Budget::default()).unwrap();
        let typed = crate::face::Scene::read(&Value::Object(row)).unwrap();
        assert_eq!(typed.events.len(), 1);
        let track = &typed.events[0].tracks[0];
        assert_eq!(track.name, "smile");
        assert_eq!(track.samples, [(0.0, 0.0), (0.75, 128.0 / 255.0)]);
        assert!(read(&data, &strings[..4], &mut Budget::default()).is_err());
        for end in 0..data.len() {
            assert!(
                read(&data[..end], &strings, &mut Budget::default()).is_err(),
                "offset {end}"
            );
        }
    }

    #[test]
    fn v19_scene_reads_preferred_name_on_events() {
        let mut scene = b"bvcd\x13\x01\x02\x03\x04".to_vec();
        scene.extend([0, 1]); // 0 global events, 1 actor
        scene.extend(0u32.to_le_bytes()); // actor name
        scene.push(1); // 1 channel
        scene.extend(1u32.to_le_bytes()); // channel name
        scene.extend([1, 5]); // 1 event, tag 5 ("speak")
        scene.extend(2u32.to_le_bytes()); // event name
        scene.extend(3u32.to_le_bytes()); // preferred_name (new in v19)
        scene.extend(0.0f32.to_le_bytes()); // start_time
        scene.extend(2.5f32.to_le_bytes()); // end_time
        scene.extend([2u32, 3, 3].into_iter().flat_map(u32::to_le_bytes)); // param, param2, param3
        scene.extend([0; 4]); // empty event ramp + 2 edge flags
        scene.push(12); // flags
        scene.extend(0.0f32.to_le_bytes()); // distancetotarget
        scene.extend([0; 6]); // 4 tag lists + relative tag + flexanimations
        scene.push(0); // speak_flags
        scene.extend(0.0f32.to_le_bytes()); // startdelay
        scene.extend([0i32, 1].into_iter().flat_map(i32::to_le_bytes)); // constrainedEventID, eventID
        scene.extend([1, 1]); // channel active, actor active
        scene.extend([0; 4]); // empty scene ramp + 2 edge flags
        scene.push(0); // ignore phonemes
        let strings = ["hero_astro", "Audio", "line_01", "pref_01"];
        let row = Value::Object(read(&scene, &strings, &mut Budget::default()).unwrap());
        assert_eq!(row.get("version").and_then(Value::as_u64), Some(19));
        let event = &row.array("actors")[0].array("channels")[0].array("events")[0];
        assert_eq!(event.str_field("name"), Some("line_01"));
        assert_eq!(event.str_field("preferred_name"), Some("pref_01"));
    }
}
