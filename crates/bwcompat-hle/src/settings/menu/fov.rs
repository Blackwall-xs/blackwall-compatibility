//! The HDR & FX page's first-person slider. Preview changes through the
//! camera's live value, saving only on confirmation.

use super::{
    BACK, Band, CONFIRM, DOWN, LABEL_AT, LEFT, RIGHT, Row, State, Tone, UP, VALUE_AT, WHEN_AT,
};
use super::{change, pick, span};
use crate::settings::{Opt, ours};

const START: u16 = VALUE_AT;
const END: u16 = WHEN_AT - 3;
const RESET: &str = "[Reset]";

pub(super) fn row(opt: &Opt, selected: bool, edit: Option<usize>) -> Row {
    let value = edit.map_or(opt.wanted, pick);
    // Like the launcher, the leftmost stop restores the game's own FOV.
    let mark = (super::index(value) * usize::from(u16::MAX) / opt.def.choices.len()) as u16;
    Row {
        band: Band::Slider {
            selected,
            start: START,
            end: END,
            mark,
        },
        spans: vec![
            span(
                LABEL_AT,
                opt.def.label,
                if selected { Tone::Heading } else { Tone::Text },
            ),
            span(21, opt.text(value), Tone::Value),
            span(
                WHEN_AT,
                RESET,
                if value.is_some() {
                    Tone::Text
                } else {
                    Tone::Dim
                },
            ),
            span(WHEN_AT + 10, "now", Tone::Now),
        ],
    }
}

pub(super) struct Slider {
    option: usize,
}

impl Slider {
    pub(super) fn new(option: usize) -> Self {
        Self { option }
    }
}

fn preview(s: &mut State, o: usize, index: usize) {
    let def = s.opts[o].def;
    s.menu.edit = Some(index);
    ours(def.target, pick(index).map(|i| def.choices[i].value));
}

pub(super) fn cancel(s: &mut State) {
    if let Some(slider) = &s.menu.slider
        && s.menu.edit.take().is_some()
    {
        let opt = &s.opts[slider.option];
        ours(opt.def.target, opt.written());
    }
}

pub(super) fn adjust(s: &mut State, o: usize, index: usize, act: u32) {
    if act & BACK != 0 {
        cancel(s);
    } else if act & CONFIRM != 0 {
        s.menu.edit = None;
        change(s, o, pick(index));
    } else if act & DOWN != 0 {
        preview(s, o, 0);
    } else if act & LEFT != 0 {
        preview(s, o, index.saturating_sub(1));
    } else if act & (RIGHT | UP) != 0 {
        preview(s, o, (index + 1).min(s.opts[o].def.choices.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::menu::{CAMERA_WORLD_PAGE, Menu, act_on, close, show};
    use crate::settings::{file, first_person_fov, parse};
    use bwcompat_game::settings::{SETTINGS, Target};

    #[test]
    fn fov_previews_cancel_save_and_reset_without_changing_camera_mode() {
        let def = SETTINGS
            .iter()
            .find(|d| d.target == Target::FirstPersonFov)
            .unwrap();
        let path = std::env::temp_dir().join(format!("bwcompat-fov-menu-{}.ini", std::process::id()));
        let text = "[picture]\nfirst_person = off\n; preserve this\nfirst_person_fov = 91\n";
        let saved = parse(def, "91").unwrap();
        let mut s = State {
            path: path.clone(),
            file: file::File::parse(text),
            opts: vec![Opt {
                def,
                wanted: saved,
                running: saved,
                queued: None,
                title: None,
                env: None,
            }],
            menu: Menu {
                open: true,
                page: CAMERA_WORLD_PAGE,
                ..Menu::default()
            },
            manager: None,
            live: false,
            applied: false,
        };
        ours(def.target, s.opts[0].written());
        assert_eq!(first_person_fov(), Some(91.0));
        show(&mut s);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::write(&path, text).unwrap();
            let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            act_on(&mut s, CONFIRM);
            act_on(&mut s, RIGHT);
            assert_eq!(first_person_fov(), Some(92.0));
            act_on(&mut s, CONFIRM);
            assert!(s.menu.note.as_deref().unwrap().contains("Could not save"));
            assert_eq!(s.opts[0].wanted, saved);
            assert_eq!(s.opts[0].running, saved);
            assert_eq!(first_person_fov(), Some(91.0));
            assert_eq!(s.file.text(), text);
            drop(lock);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            act_on(&mut s, CONFIRM);
            act_on(&mut s, RIGHT);
            act_on(&mut s, CONFIRM);
            assert_eq!(first_person_fov(), Some(92.0));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text.replace("91", "92"));
            act_on(&mut s, CONFIRM);
            act_on(&mut s, LEFT);
            act_on(&mut s, CONFIRM);
            assert_eq!(first_person_fov(), Some(91.0));
        }
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        assert_eq!(first_person_fov(), Some(92.0));
        assert_eq!(s.file.text(), text);
        act_on(&mut s, BACK);
        assert_eq!(first_person_fov(), Some(91.0));
        act_on(&mut s, CONFIRM);
        act_on(&mut s, DOWN);
        assert_eq!(first_person_fov(), None);
        close(&mut s);
        assert_eq!(first_person_fov(), Some(91.0));
        act_on(&mut s, CONFIRM);
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(first_person_fov(), None);
        assert_eq!(s.opts[0].running, None);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            text.replace("91", "default")
        );
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert_eq!(first_person_fov(), Some(70.0));
        act_on(&mut s, CONFIRM);
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(first_person_fov(), None);
        assert_eq!(s.opts[0].running, None);
        close(&mut s);
        std::fs::remove_file(path).unwrap();
    }
}
