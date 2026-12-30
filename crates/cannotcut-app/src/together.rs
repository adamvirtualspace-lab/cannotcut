//! Several clips changed at once: Details shows the first of those selected, and what is changed
//! there is changed on the others too, while all else of each stays its own.
//!
//! Each `with_*` takes a set of values as the first clip had them, as they were made, and as
//! another clip has them, and gives that clip's with just the changes.

use cannotcut_timeline::{
    Clip, ClipId, Edit, Timeline,
    GRADE_PROPERTIES, Grade, Line, Plate, Property, Shadow, Slot, Style, StyleProperty, TEXT_PROPERTIES,
    TextAnimation, Transform,
};

/// The edits `make` makes for each of the clips `selected`, told how far into it the playhead is
/// (or the end of it nearer to that), as one called `label`; None when it makes none.
pub fn each(
    timeline: &Timeline,
    selected: &[ClipId],
    playhead: i64,
    label: &'static str,
    make: impl Fn(&Clip, i64) -> Option<Edit>,
) -> Option<Edit> {
    let mut edits: Vec<Edit> = (selected.iter())
        .filter_map(|id| {
            let (_, clip, start) = timeline.clip(*id)?;
            make(clip, (playhead - start).clamp(0, (clip.duration - 1).max(0)))
        })
        .collect();
    match edits.len() {
        0 | 1 => edits.pop(),
        _ => Some(Edit::Many { label, edits }),
    }
}

/// `edit` without those of its edits that `timeline` cannot take, as long as it can take one.
pub fn able(timeline: &Timeline, edit: Edit) -> Edit {
    let Edit::Many { label, edits } = &edit else {
        return edit;
    };
    let mut tried = timeline.clone();
    let able: Vec<Edit> = edits.iter().filter(|edit| tried.apply(edit).is_ok()).cloned().collect();
    if able.is_empty() { edit } else { Edit::Many { label, edits: able } }
}

/// `made` where that is a change from `was`, else `own`.
fn changed<T: PartialEq>(was: T, made: T, own: T) -> T {
    if made == was { own } else { made }
}

pub fn with_transform(was: &Transform, made: &Transform, own: Transform) -> Transform {
    let mut own = own;
    for property in Property::ALL {
        let value = changed(property.of(was), property.of(made), property.of(&own));
        property.set(&mut own, value);
    }
    own
}

pub fn with_style(was: &Style, made: &Style, own: Style) -> Style {
    let mut own = own;
    for property in StyleProperty::ALL {
        let value = changed(property.of(was), property.of(made), property.of(&own));
        property.set(&mut own, value);
    }
    let shadow = |was: &Shadow, made: &Shadow, own: &mut Shadow| {
        own.on = changed(was.on, made.on, own.on);
        own.color = changed(was.color, made.color, own.color);
        own.aim = changed(was.aim, made.aim, own.aim);
    };
    let line = |was: &Line, made: &Line, own: &mut Line| {
        own.on = changed(was.on, made.on, own.on);
        own.color = changed(was.color, made.color, own.color);
    };
    shadow(&was.shadow, &made.shadow, &mut own.shadow);
    shadow(&was.inner_shadow, &made.inner_shadow, &mut own.inner_shadow);
    line(&was.outline, &made.outline, &mut own.outline);
    line(&was.inner_line, &made.inner_line, &mut own.inner_line);
    own.backdrop.on = changed(was.backdrop.on, made.backdrop.on, own.backdrop.on);
    own.backdrop.color = changed(was.backdrop.color, made.backdrop.color, own.backdrop.color);
    own
}

pub fn with_animation(was: &TextAnimation, made: &TextAnimation, own: TextAnimation) -> TextAnimation {
    let mut result = own;
    for slot in Slot::ALL {
        if was.get(slot) == made.get(slot) {
            continue;
        }
        let (Some(before), Some(after), Some(mut kept)) = (was.get(slot), made.get(slot), own.get(slot)) else {
            // Put in or taken away; or changed where the other has none to change.
            result.set(slot, made.get(slot));
            continue;
        };
        kept.unit = changed(before.unit, after.unit, kept.unit);
        kept.order = changed(before.order, after.order, kept.order);
        kept.curve = changed(before.curve, after.curve, kept.curve);
        for property in TEXT_PROPERTIES.iter().filter(|property| property.slot == slot) {
            let field = property.field;
            let value = changed(field.of(&before), field.of(&after), field.of(&kept));
            field.set(&mut kept, value);
        }
        result.set(slot, Some(kept));
    }
    result
}

pub fn with_grade(was: &Grade, made: &Grade, own: Grade) -> Grade {
    let mut own = own;
    for property in GRADE_PROPERTIES {
        let setting = property.setting();
        let value = changed(setting.get(was), setting.get(made), setting.get(&own));
        own = setting.set(&own, value);
    }
    for (index, wheel) in own.wheels.iter_mut().enumerate() {
        let (was, made) = (was.wheels[index], made.wheels[index]);
        // Its two sides are one place on the wheel.
        (wheel.x, wheel.y) = changed((was.x, was.y), (made.x, made.y), (wheel.x, wheel.y));
    }
    for (index, curve) in own.curves.iter_mut().enumerate() {
        *curve = changed(was.curves[index], made.curves[index], *curve);
    }
    own
}

pub fn with_plate(was: &Plate, made: &Plate, own: Plate) -> Plate {
    Plate {
        width: changed(was.width, made.width, own.width),
        height: changed(was.height, made.height, own.height),
        round: std::array::from_fn(|corner| changed(was.round[corner], made.round[corner], own.round[corner])),
        hides: if made.hides == was.hides { own.hides } else { made.hides },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::Arc;

    use cannotcut_timeline::{Animator, Curve, History, Media, NewClip, Placement, Rate, Title, Wheel};

    const RATE: Rate = Rate::new(30, 1);

    fn placed(timeline: &mut Timeline, at: i64, clip: NewClip) -> ClipId {
        let place = Edit::Place { track: 0, at, clip, mode: Placement::Overwrite };
        timeline.apply(&place).unwrap().unwrap()
    }

    #[test]
    fn captions_change_together_and_are_undone_together() {
        let mut timeline = Timeline::new("t", RATE);
        let ids: Vec<ClipId> = (0..3)
            .map(|at| {
                let title = Title { size: 0.05 * (at + 1) as f32, ..Title::new(format!("words {at}")) };
                placed(&mut timeline, at * 60, NewClip::title(title, 60, RATE))
            })
            .collect();
        let own = Transform { x: -0.4, ..Transform::IDENTITY };
        timeline.apply(&Edit::SetTransform { clip: ids[2], transform: own }).unwrap();
        // With the playhead on the first, all of them down a quarter and yellow.
        let (was, made) = (Transform::IDENTITY, Transform { y: 0.25, ..Transform::IDENTITY });
        let mut history = History::new(timeline);
        let before = history.timeline().clone();
        let down = each(history.timeline(), &ids, 10, "Transform", |clip, offset| {
            crate::transform_edit_on(clip, offset, with_transform(&was, &made, clip.transform_at(offset)))
        });
        history.apply(&down.unwrap()).unwrap();
        let yellow = each(history.timeline(), &ids, 10, "Text", |clip, _| {
            let title = Title { color: [255, 214, 0, 255], ..clip.media.title.clone()? };
            Some(Edit::SetMedia { clip: clip.id, media: Arc::new(clip.media.with_title(title)) })
        });
        history.apply(&yellow.unwrap()).unwrap();
        for (at, id) in ids.iter().enumerate() {
            let (_, clip, _) = history.timeline().clip(*id).unwrap();
            let title = clip.media.title.as_ref().unwrap();
            // Each keeps its words, size and place across.
            assert_eq!((title.text.clone(), title.color), (format!("words {at}"), [255, 214, 0, 255]));
            assert_eq!(title.size, 0.05 * (at + 1) as f32);
            assert_eq!((clip.transform.x, clip.transform.y), (if at == 2 { -0.4 } else { 0.0 }, 0.25));
        }
        history.undo();
        history.undo();
        assert_eq!(*history.timeline(), before);
    }

    #[test]
    fn a_speed_goes_to_the_clips_with_room_for_it() {
        let media = Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, 1000));
        let clip = || NewClip { name: "a".into(), media: media.clone(), source_start: 0, duration: 60 };
        let mut timeline = Timeline::new("t", RATE);
        timeline.apply(&Edit::SetMagnetic { track: 0, magnetic: false }).unwrap();
        // The first is hard against the second, which has room after it.
        let ids = [placed(&mut timeline, 0, clip()), placed(&mut timeline, 60, clip())];
        let slow = |timeline: &Timeline| {
            each(timeline, &ids, 0, "Speed", |clip, _| Some(Edit::SetSpeed { clip: clip.id, speed: 0.5 })).unwrap()
        };
        let edit = slow(&timeline);
        assert!(timeline.clone().apply(&edit).is_err());
        timeline.apply(&able(&timeline, edit)).unwrap();
        assert_eq!(ids.map(|id| timeline.clip(id).unwrap().1.speed), [1.0, 0.5]);
    }

    #[test]
    fn only_what_changed_goes_to_the_others() {
        let was = Transform { x: 0.1, scale_x: 2.0, ..Transform::IDENTITY };
        let made = Transform { x: 0.3, ..was };
        let own = Transform { x: -0.2, y: 0.4, rotation: 30.0, ..Transform::IDENTITY };
        assert_eq!(with_transform(&was, &made, own), Transform { x: 0.3, ..own });
        // The first clip itself ends up as it was made.
        assert_eq!(with_transform(&was, &made, was), made);
    }

    #[test]
    fn a_style_switched_on_keeps_the_others_colours() {
        let was = Style::default();
        let mut made = was;
        made.outline.on = true;
        made.outline.width = 0.02;
        made.backdrop.on = true;
        let mut own = was;
        own.outline.color = [1, 2, 3];
        own.shadow.on = true;
        own.backdrop.color = [4, 5, 6];
        let result = with_style(&was, &made, own);
        assert!(result.outline.on && result.shadow.on && result.backdrop.on);
        assert_eq!(result.backdrop.color, [4, 5, 6]);
        assert_eq!((result.outline.color, result.outline.width), ([1, 2, 3], 0.02));
        assert_eq!(with_style(&was, &made, was), made);
    }

    #[test]
    fn an_animator_is_put_in_changed_and_taken_away_on_all() {
        let mut one = TextAnimation::NONE;
        one.set(Slot::In, Some(Animator { opacity: 0.0, ..Animator::STILL }));
        assert_eq!(with_animation(&TextAnimation::NONE, &one, TextAnimation::NONE), one);
        let mut slower = one;
        slower.set(Slot::In, Some(Animator { opacity: 0.0, duration: 3.0, ..Animator::STILL }));
        let mut own = TextAnimation::NONE;
        own.set(Slot::In, Some(Animator { scale: 2.0, curve: Curve::Linear, ..Animator::STILL }));
        own.set(Slot::Out, Some(Animator::STILL));
        let result = with_animation(&one, &slower, own);
        let expected = Animator { scale: 2.0, curve: Curve::Linear, duration: 3.0, ..Animator::STILL };
        assert_eq!((result.get(Slot::In), result.get(Slot::Out)), (Some(expected), Some(Animator::STILL)));
        assert_eq!(with_animation(&one, &TextAnimation::NONE, own).get(Slot::In), None);
    }

    #[test]
    fn colour_and_corners_go_one_by_one() {
        let was = Grade::NEUTRAL;
        let mut made = was;
        made.exposure = 1.0;
        made.wheels[1] = Wheel { x: 0.5, ..made.wheels[1] };
        let own = Grade { saturation: 0.0, ..Grade::NEUTRAL };
        let result = with_grade(&was, &made, own);
        assert_eq!((result.exposure, result.saturation, result.wheels[1].x), (1.0, 0.0, 0.5));
        let plate = |width, round| Plate { width, height: 0.3, round, hides: None };
        let result = with_plate(&plate(0.5, [0.0; 4]), &plate(0.5, [0.0, 1.0, 0.0, 0.0]), plate(0.2, [0.4; 4]));
        assert_eq!(result, plate(0.2, [0.4, 1.0, 0.4, 0.4]));
    }
}
