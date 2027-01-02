//! Where a clip's picture sits in the frame, when pictures are layered: moved, scaled, slanted,
//! turned and seen through; and how that changes over the clip, each of those numbers from
//! keyframe to keyframe of its own.

use std::fmt;
use std::marker::PhantomData;

use serde_json::{Value, json};

use crate::Grade;
use crate::style::Drawn;

/// A clip's picture in the frame. The picture is first fitted inside the frame, keeping its
/// shape, centred; then it is slanted, scaled and turned about its centre, and moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    /// How far the centre moves right, as a share of the frame's width.
    pub x: f32,
    /// How far the centre moves down, as a share of the frame's height.
    pub y: f32,
    /// How wide: 1 as fitted; 0.5 half as wide.
    pub scale_x: f32,
    /// How high: 1 as fitted; 0.5 half as high.
    pub scale_y: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    /// Degrees the picture's sides lean: its top goes right of its bottom.
    pub skew_x: f32,
    /// Degrees its top and bottom lean: its right side goes up from its left.
    pub skew_y: f32,
    /// 1 covers what is under it; 0 cannot be seen.
    pub opacity: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// Fitted, centred, and covering.
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        rotation: 0.0,
        skew_x: 0.0,
        skew_y: 0.0,
        opacity: 1.0,
    };
    /// The smallest scale kept, so that a picture never vanishes into a point.
    pub const LEAST_SCALE: f32 = 0.01;
    /// The most a picture leans, either way: past it, it would lie flat.
    pub const MOST_SKEW: f32 = 75.0;

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// Whether every number is one a picture can be drawn with.
    pub fn is_valid(&self) -> bool {
        Property::ALL
            .iter()
            .all(|property| property.of(self).is_finite())
            && self.scale_x >= Self::LEAST_SCALE
            && self.scale_y >= Self::LEAST_SCALE
            && self.skew_x.abs() <= Self::MOST_SKEW
            && self.skew_y.abs() <= Self::MOST_SKEW
            && (0.0..=1.0).contains(&self.opacity)
    }

    /// The way from `self` to `other`, `share` of it along (0 to 1).
    pub fn toward(&self, other: &Transform, share: f32) -> Transform {
        let mut mixed = *self;
        for property in Property::ALL {
            let (from, to) = (property.of(self), property.of(other));
            property.set(&mut mixed, from + (to - from) * share);
        }
        mixed
    }

    /// Where a picture of `picture` pixels goes in a frame of `frame` pixels, fitted inside and
    /// then placed by this transform (see [`Affine`]). The viewer and the film both place
    /// pictures by it, so they agree.
    pub fn corners(&self, frame: (u32, u32), picture: (u32, u32)) -> Affine {
        let frame_aspect = frame.0 as f32 / frame.1.max(1) as f32;
        let picture_aspect = picture.0 as f32 / picture.1.max(1) as f32;
        // The picture fitted inside the frame, as shares of the frame's half sides.
        let fitted = if picture_aspect > frame_aspect {
            [1.0, frame_aspect / picture_aspect]
        } else {
            [picture_aspect / frame_aspect, 1.0]
        };
        // Slanting and turning are done where a step right is as long as a step up: in frame
        // heights. The half sides of the picture there:
        let half_width = fitted[0] * self.scale_x * frame_aspect;
        let half_height = fitted[1] * self.scale_y;
        let lean_x = self.skew_x.to_radians().tan();
        let lean_y = self.skew_y.to_radians().tan();
        // Clockwise on the screen, where y goes up here.
        let (sin, cos) = (-self.rotation.to_radians()).sin_cos();
        let turn = |[x, y]: [f32; 2]| [cos * x - sin * y, sin * x + cos * y];
        let across = turn([half_width, half_width * lean_y]);
        let up = turn([half_height * lean_x, half_height]);
        // The offsets are shares of the frame's sides, which run -1 to 1: two halves.
        Affine([
            across[0] / frame_aspect,
            across[1],
            up[0] / frame_aspect,
            up[1],
            2.0 * self.x,
            -2.0 * self.y,
        ])
    }

    pub fn value(&self) -> Value {
        Value::Object(
            Property::ALL
                .iter()
                .map(|property| (property.name().to_string(), json!(property.of(self))))
                .collect(),
        )
    }

    /// A transform as kept in a file; what is missing is as it starts, and one that cannot be
    /// drawn is ignored.
    pub fn from_value(value: &Value) -> Self {
        let number = |name: &str, default: f32| {
            value
                .get(name)
                .and_then(Value::as_f64)
                .map_or(default, |number| number as f32)
        };
        // Before width and height were apart, one scale did for both.
        let scale = number("scale", 1.0);
        let mut transform = Self {
            scale_x: scale,
            scale_y: scale,
            ..Self::IDENTITY
        };
        for property in Property::ALL {
            let value = number(property.name(), property.of(&transform));
            property.set(&mut transform, value);
        }
        if transform.is_valid() {
            transform
        } else {
            Self::IDENTITY
        }
    }
}

/// A placement in the frame: a 2x2 matrix, column by column, and an offset, taking a point
/// from -1 to 1 across a picture to -1 to 1 across the frame, both with y up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f32; 6]);

impl Affine {
    /// Leaves everything where it is.
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn apply(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }

    /// What takes every point back; None when it leaves no area.
    pub fn inverse(&self) -> Option<Affine> {
        let [a, b, c, d, e, f] = self.0;
        let determinant = a * d - b * c;
        if determinant.abs() < 1e-9 {
            return None;
        }
        let [ia, ib, ic, id] = [d / determinant, -b / determinant, -c / determinant, a / determinant];
        Some(Affine([ia, ib, ic, id, -(ia * e + ic * f), -(ib * e + id * f)]))
    }

    /// `inner` first, then this.
    pub fn after(&self, inner: &Affine) -> Affine {
        let [a, b, c, d, _, _] = self.0;
        let [ia, ib, ic, id, ie, if_] = inner.0;
        let linear = |x: f32, y: f32| [a * x + c * y, b * x + d * y];
        let [ca, cb] = linear(ia, ib);
        let [cc, cd] = linear(ic, id);
        let [ce, cf] = self.apply([ie, if_]);
        Affine([ca, cb, cc, cd, ce, cf])
    }
}

/// Where a picture sits: the transforms of the clips it is seen through, the outermost first
/// and its own clip's last. Each nested project's whole frame is placed in the frame around it
/// as a picture is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Framing(pub Vec<Transform>, pub Grade, pub Drawn);

impl Framing {
    /// Where a picture of `picture` pixels goes in a frame of `frame` pixels. Nested projects
    /// are taken to have the frame's shape.
    pub fn corners(&self, frame: (u32, u32), picture: (u32, u32)) -> Affine {
        let mut transforms = self.0.iter().rev();
        let Some(own) = transforms.next() else {
            return Transform::IDENTITY.corners(frame, picture);
        };
        transforms.fold(own.corners(frame, picture), |placed, outer| {
            outer.corners(frame, frame).after(&placed)
        })
    }

    /// How many times as large as fitted the picture is shown, across or up, whichever is more.
    pub fn enlarged(&self) -> f32 {
        self.0.iter().map(|transform| transform.scale_x.max(transform.scale_y)).product()
    }

    /// How much of the picture is seen: what all its clips let through.
    pub fn opacity(&self) -> f32 {
        self.0.iter().map(|transform| transform.opacity).product()
    }

    pub fn is_identity(&self) -> bool {
        self.0.iter().all(Transform::is_identity) && self.1.is_neutral() && !self.2.style.is_on() && self.2.steadied().is_none()
    }

    /// The picture's own clip's transform.
    pub fn own(&self) -> Transform {
        self.0.last().copied().unwrap_or(Transform::IDENTITY)
    }
}

/// One of the numbers of a [`Transform`], each of which has keyframes of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    X,
    Y,
    ScaleX,
    ScaleY,
    Rotation,
    SkewX,
    SkewY,
    Opacity,
}

impl Property {
    pub const ALL: [Self; 8] = [
        Self::X,
        Self::Y,
        Self::ScaleX,
        Self::ScaleY,
        Self::Rotation,
        Self::SkewX,
        Self::SkewY,
        Self::Opacity,
    ];

    pub fn of(self, transform: &Transform) -> f32 {
        match self {
            Self::X => transform.x,
            Self::Y => transform.y,
            Self::ScaleX => transform.scale_x,
            Self::ScaleY => transform.scale_y,
            Self::Rotation => transform.rotation,
            Self::SkewX => transform.skew_x,
            Self::SkewY => transform.skew_y,
            Self::Opacity => transform.opacity,
        }
    }

    pub fn set(self, transform: &mut Transform, value: f32) {
        let number = match self {
            Self::X => &mut transform.x,
            Self::Y => &mut transform.y,
            Self::ScaleX => &mut transform.scale_x,
            Self::ScaleY => &mut transform.scale_y,
            Self::Rotation => &mut transform.rotation,
            Self::SkewX => &mut transform.skew_x,
            Self::SkewY => &mut transform.skew_y,
            Self::Opacity => &mut transform.opacity,
        };
        *number = value;
    }

    /// Its name in a project file.
    pub fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::ScaleX => "scale_x",
            Self::ScaleY => "scale_y",
            Self::Rotation => "rotation",
            Self::SkewX => "skew_x",
            Self::SkewY => "skew_y",
            Self::Opacity => "opacity",
        }
    }

    /// Whether a picture can be drawn with it at `value`.
    pub fn allows(self, value: f32) -> bool {
        let mut transform = Transform::IDENTITY;
        self.set(&mut transform, value);
        transform.is_valid()
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Numbers that each have keyframes of their own: a transform's ([`Property`]), a style's
/// (`StyleProperty`).
pub trait Keyed: Copy + PartialEq + fmt::Debug + 'static {
    /// Every one, each at its `index`.
    const EVERY: &'static [Self];
    /// Its place in `EVERY`.
    fn place(self) -> usize;
    /// Its name in a project file.
    fn key_name(self) -> &'static str;
    /// Whether a picture can be drawn with it at `value`.
    fn takes(self, value: f32) -> bool;
}

impl Keyed for Property {
    const EVERY: &'static [Self] = &Property::ALL;

    fn place(self) -> usize {
        self.index()
    }

    fn key_name(self) -> &'static str {
        self.name()
    }

    fn takes(self, value: f32) -> bool {
        self.allows(value)
    }
}

/// A value one of a clip's numbers reaches at one of its media's frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// The frame of the clip's media, counted in timeline frames from its first, as
    /// `Clip::source_start` is: trimming or cutting the clip leaves it where it is.
    pub at: i64,
    pub value: f32,
}

/// A clip's keyframes: for each of its numbers (by default its transform's, see [`Property`]),
/// the values it reaches at chosen frames of the media, in order. Between two of them it goes
/// from one to the other; before the first it holds the first, after the last the last. A
/// number with none keeps the clip's own value throughout.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyframes<P: Keyed = Property>(Vec<Vec<Key>>, PhantomData<P>);

impl<P: Keyed> Default for Keyframes<P> {
    fn default() -> Self {
        Self(vec![Vec::new(); P::EVERY.len()], PhantomData)
    }
}

impl<P: Keyed> Keyframes<P> {
    /// The keys of `property`, in order.
    pub fn of(&self, property: P) -> &[Key] {
        &self.0[property.place()]
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Vec::is_empty)
    }

    /// Whether `property` changes over the clip by keyframes.
    pub fn is_keyed(&self, property: P) -> bool {
        !self.of(property).is_empty()
    }

    /// The value `property` has a key for at `at`, if it has one there.
    pub fn key_at(&self, property: P, at: i64) -> Option<f32> {
        let keys = self.of(property);
        keys.binary_search_by_key(&at, |key| key.at)
            .ok()
            .map(|index| keys[index].value)
    }

    /// Puts a key for `property` at `at`, or changes the one there.
    pub fn put(&mut self, property: P, at: i64, value: f32) {
        let keys = &mut self.0[property.place()];
        match keys.binary_search_by_key(&at, |key| key.at) {
            Ok(index) => keys[index].value = value,
            Err(index) => keys.insert(index, Key { at, value }),
        }
    }

    /// Takes away the key for `property` at `at`, giving its value, if there was one.
    pub fn take(&mut self, property: P, at: i64) -> Option<f32> {
        let keys = &mut self.0[property.place()];
        let index = keys.binary_search_by_key(&at, |key| key.at).ok()?;
        Some(keys.remove(index).value)
    }

    /// Moves every key `by` frames later in the media.
    pub fn shift(&mut self, by: i64) {
        self.0.iter_mut().flatten().for_each(|key| key.at += by);
    }

    /// Moves every key to where `to` takes it, which leaves them in order; of several that come
    /// to the same frame the last stays.
    pub(crate) fn remap(&mut self, to: impl Fn(i64) -> i64) {
        for keys in &mut self.0 {
            keys.iter_mut().for_each(|key| key.at = to(key.at));
            let mut kept: Vec<Key> = Vec::with_capacity(keys.len());
            for key in keys.drain(..) {
                if kept.last().is_some_and(|last| last.at == key.at) {
                    kept.pop();
                }
                kept.push(key);
            }
            *keys = kept;
        }
    }

    /// Takes away all of `property`'s keys.
    pub fn clear(&mut self, property: P) {
        self.0[property.place()].clear();
    }

    /// Every frame some property has a key at, in order, each once.
    pub fn times(&self) -> Vec<i64> {
        let mut times: Vec<i64> = self.0.iter().flatten().map(|key| key.at).collect();
        times.sort_unstable();
        times.dedup();
        times
    }

    /// The value the keys give `property` at `at`; None when it has none.
    pub fn value_at(&self, property: P, at: i64) -> Option<f32> {
        let keys = self.of(property);
        let after = keys.partition_point(|key| key.at <= at);
        match (after.checked_sub(1).map(|index| keys[index]), keys.get(after)) {
            (None, None) => None,
            (Some(before), None) => Some(before.value),
            (None, Some(next)) => Some(next.value),
            (Some(before), Some(next)) => {
                let share = (at - before.at) as f32 / (next.at - before.at).max(1) as f32;
                Some(before.value + (next.value - before.value) * share)
            }
        }
    }

    /// Whether every property's keys are in order, none at the same frame, and each value is
    /// one a picture can be drawn with.
    pub fn is_valid(&self) -> bool {
        P::EVERY.iter().all(|&property| {
            let keys = self.of(property);
            keys.windows(2).all(|pair| pair[0].at < pair[1].at)
                && keys.iter().all(|key| property.takes(key.value))
        })
    }

    /// As kept in a file: each keyed property's keys as pairs of frame and value.
    pub fn value(&self) -> Value {
        Value::Object(
            P::EVERY
                .iter()
                .filter(|property| self.is_keyed(**property))
                .map(|&property| {
                    let keys = self.of(property).iter().map(|key| json!([key.at, key.value]));
                    (property.key_name().to_string(), Value::Array(keys.collect()))
                })
                .collect(),
        )
    }

    /// Keyframes as kept in a file, put in order. Keys without a frame, a second key at the
    /// same frame, and values a picture cannot be drawn with are left out.
    pub fn from_value(value: &Value) -> Self {
        let mut keyframes = Self::default();
        for &property in P::EVERY {
            let kept = value.get(property.key_name()).and_then(Value::as_array);
            let keys = &mut keyframes.0[property.place()];
            keys.extend(kept.into_iter().flatten().filter_map(|pair| {
                let at = pair.get(0)?.as_i64()?;
                let value = pair.get(1)?.as_f64()? as f32;
                property.takes(value).then_some(Key { at, value })
            }));
            keys.sort_by_key(|key| key.at);
            keys.dedup_by_key(|key| key.at);
        }
        keyframes
    }
}

impl Keyframes<Property> {
    /// `base` with each keyed property as its keys have it at `at`.
    pub fn apply(&self, base: Transform, at: i64) -> Transform {
        let mut transform = base;
        for property in Property::ALL {
            if let Some(value) = self.value_at(property, at) {
                property.set(&mut transform, value);
            }
        }
        transform
    }

    /// Keyframes as files kept them before each property had its own: whole transforms at
    /// chosen frames, the clip's own transform unused. A property that is the same in all of
    /// them becomes the clip's own; the rest get keys at each of those frames. Gives the clip's
    /// transform and keyframes, which place its picture as before.
    pub(crate) fn from_whole(value: &Value, own: Transform) -> (Transform, Self) {
        let mut whole: Vec<(i64, Transform)> = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|keyframe| {
                let at = keyframe.get("at")?.as_i64()?;
                let transform = keyframe
                    .get("transform")
                    .map_or(Transform::IDENTITY, Transform::from_value);
                Some((at, transform))
            })
            .collect();
        whole.sort_by_key(|(at, _)| *at);
        whole.dedup_by_key(|(at, _)| *at);
        let mut transform = own;
        let mut keyframes = Self::default();
        let Some((_, first)) = whole.first() else {
            return (transform, keyframes);
        };
        for property in Property::ALL {
            let first = property.of(first);
            if whole.iter().all(|(_, keyframe)| property.of(keyframe) == first) {
                property.set(&mut transform, first);
            } else {
                for (at, keyframe) in &whole {
                    keyframes.put(property, *at, property.of(keyframe));
                }
            }
        }
        (transform, keyframes)
    }
}

/// The transform at media frame `at`: `base`, with each property that has keyframes as they
/// have it there.
pub fn transform_at(base: Transform, keyframes: &Keyframes, at: i64) -> Transform {
    keyframes.apply(base, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_near(actual: [f32; 2], expected: [f32; 2]) {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-4, "{actual} is not {expected}");
        }
    }

    #[test]
    fn pictures_are_fitted_scaled_turned_and_moved_in_the_frame() {
        let frame = (1920, 1080);
        // As it comes: corner to corner.
        let plain = Transform::IDENTITY.corners(frame, frame);
        assert_near(plain.apply([1.0, 1.0]), [1.0, 1.0]);
        // A tall picture fits the frame's height, in the middle.
        let tall = Transform::IDENTITY.corners(frame, (1080, 1920));
        assert_near(tall.apply([1.0, 1.0]), [1080.0 / 1920.0 * 1080.0 / 1920.0, 1.0]);
        // Half as big, a quarter of the width to the right, a quarter of the height down.
        let moved = Transform {
            x: 0.25,
            y: 0.25,
            scale_x: 0.5,
            scale_y: 0.5,
            ..Transform::IDENTITY
        };
        let moved = moved.corners(frame, frame);
        assert_near(moved.apply([1.0, 1.0]), [1.0, 0.0]);
        assert_near(moved.apply([-1.0, -1.0]), [0.0, -1.0]);
        // A quarter turn clockwise: the top right corner goes to the bottom right, keeping its
        // distance from the centre in pixels.
        let turned = Transform {
            rotation: 90.0,
            ..Transform::IDENTITY
        };
        let turned = turned.corners(frame, frame);
        let aspect = 1920.0 / 1080.0;
        assert_near(turned.apply([1.0, 1.0]), [1.0 / aspect, -aspect]);
    }

    #[test]
    fn a_slanted_picture_leans_by_its_skew() {
        let frame = (1000, 1000);
        // Its top goes right by as much as half its height, at 45 degrees; its bottom left.
        let leaning = Transform {
            skew_x: 45.0,
            ..Transform::IDENTITY
        };
        let leaning = leaning.corners(frame, frame);
        assert_near(leaning.apply([0.0, 1.0]), [1.0, 1.0]);
        assert_near(leaning.apply([0.0, -1.0]), [-1.0, -1.0]);
        assert_near(leaning.apply([1.0, 0.0]), [1.0, 0.0]);
        // Its right side goes up.
        let rising = Transform {
            skew_y: 45.0,
            ..Transform::IDENTITY
        };
        assert_near(rising.corners(frame, frame).apply([1.0, 0.0]), [1.0, 1.0]);
        assert!(!Transform { skew_x: 80.0, ..Transform::IDENTITY }.is_valid());
    }

    #[test]
    fn placements_nest() {
        let frame = (1920, 1080);
        let outer = Transform {
            x: 0.25,
            scale_x: 0.5,
            scale_y: 0.5,
            opacity: 0.5,
            ..Transform::IDENTITY
        };
        let inner = Transform {
            x: 0.5,
            scale_x: 0.5,
            scale_y: 0.5,
            opacity: 0.8,
            ..Transform::IDENTITY
        };
        let placement = Framing(vec![outer, inner], Grade::NEUTRAL, Drawn::NONE);
        // The inner picture's centre is half a frame right in the nested project; that project
        // is half as big and a quarter of the width right: a half plus a quarter of the width.
        let corners = placement.corners(frame, frame);
        assert_near(corners.apply([0.0, 0.0]), [1.0, 0.0]);
        assert_near(corners.apply([1.0, 1.0]), [1.25, 0.25]);
        assert!((placement.opacity() - 0.4).abs() < 1e-6);
        assert_eq!(placement.own(), inner);
        assert!(Framing(vec![Transform::IDENTITY], Grade::NEUTRAL, Drawn::NONE).is_identity());
    }

    #[test]
    fn each_property_goes_from_its_own_keyframe_to_the_next() {
        let base = Transform {
            rotation: 30.0,
            ..Transform::IDENTITY
        };
        let mut keyframes = Keyframes::default();
        assert_eq!(transform_at(base, &keyframes, 5), base);
        keyframes.put(Property::ScaleX, 10, 0.5);
        keyframes.put(Property::ScaleX, 20, 1.5);
        keyframes.put(Property::Opacity, 30, 0.0);
        keyframes.put(Property::Opacity, 10, 1.0);
        // Put out of order, they are kept in order.
        assert_eq!(keyframes.of(Property::Opacity)[0].at, 10);
        assert_eq!(keyframes.times(), vec![10, 20, 30]);
        // Before the first, the first; after the last, the last; the unkeyed as the base.
        let at = |frame| transform_at(base, &keyframes, frame);
        assert_eq!(at(0).scale_x, 0.5);
        assert_eq!(at(99).scale_x, 1.5);
        assert_eq!(at(99).opacity, 0.0);
        assert_eq!(at(15).rotation, 30.0);
        assert_eq!(at(15).scale_y, 1.0);
        assert!((at(15).scale_x - 1.0).abs() < 1e-6);
        assert!((at(20).opacity - 0.5).abs() < 1e-6);
        // Keys are changed where they are, and taken away.
        keyframes.put(Property::ScaleX, 20, 2.0);
        assert_eq!(keyframes.of(Property::ScaleX).len(), 2);
        assert_eq!(keyframes.key_at(Property::ScaleX, 20), Some(2.0));
        assert_eq!(keyframes.take(Property::ScaleX, 20), Some(2.0));
        assert_eq!(keyframes.take(Property::ScaleX, 20), None);
        assert!(keyframes.is_valid());
        keyframes.put(Property::SkewX, 0, 80.0);
        assert!(!keyframes.is_valid());
        keyframes.clear(Property::SkewX);
        let kept = Keyframes::from_value(&keyframes.value());
        assert_eq!(kept, keyframes);
    }

    #[test]
    fn whole_transform_keyframes_of_older_files_place_pictures_as_before() {
        let small = Transform {
            scale_x: 0.5,
            scale_y: 0.5,
            x: 0.25,
            ..Transform::IDENTITY
        };
        let big = Transform {
            scale_x: 1.5,
            scale_y: 1.5,
            x: 0.25,
            opacity: 0.0,
            ..Transform::IDENTITY
        };
        let old = json!([
            { "at": 20, "transform": big.value() },
            { "at": 10, "transform": small.value() },
        ]);
        // The clip's own transform went unused while it had keyframes.
        let unused = Transform {
            rotation: 45.0,
            ..Transform::IDENTITY
        };
        let (transform, keyframes) = Keyframes::from_whole(&old, unused);
        assert_eq!(transform_at(transform, &keyframes, 0), small);
        assert_eq!(transform_at(transform, &keyframes, 99), big);
        let middle = transform_at(transform, &keyframes, 15);
        assert!((middle.scale_x - 1.0).abs() < 1e-6 && (middle.opacity - 0.5).abs() < 1e-6);
        // What did not change is not keyed.
        assert!(!keyframes.is_keyed(Property::X));
        assert!(!keyframes.is_keyed(Property::Rotation));
        assert!(keyframes.is_keyed(Property::ScaleY));
        assert_eq!(transform.x, 0.25);
    }

    #[test]
    fn a_transform_comes_back_from_its_file_form() {
        let transform = Transform {
            x: -0.1,
            y: 0.2,
            scale_x: 1.5,
            scale_y: 0.75,
            rotation: -30.0,
            skew_x: 10.0,
            skew_y: -5.0,
            opacity: 0.75,
        };
        assert_eq!(Transform::from_value(&transform.value()), transform);
        let broken = json!({ "scale_x": 0.0 });
        assert_eq!(Transform::from_value(&broken), Transform::IDENTITY);
        // One scale, as older files kept it, is the width's and the height's.
        let older = Transform::from_value(&json!({ "scale": 0.5, "x": 0.1 }));
        assert_eq!((older.scale_x, older.scale_y, older.x), (0.5, 0.5, 0.1));
    }

    #[test]
    fn a_picture_stretches_one_way() {
        let frame = (1000, 1000);
        let wide = Transform {
            scale_x: 0.5,
            scale_y: 0.25,
            ..Transform::IDENTITY
        };
        assert_near(wide.corners(frame, frame).apply([1.0, 1.0]), [0.5, 0.25]);
    }
}
