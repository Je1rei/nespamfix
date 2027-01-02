// The audio preferences are inline expanders in the Appearance card.
use crate::sounds::{self, Sound};
#[derive(Default)]
struct AudioPanel {
    open: bool,
    details: bool,
    slider: std::cell::RefCell<crate::glass_switch::Slider>,
    volume: sounds::VolumeGesture,
}
impl AudioPanel {
    fn height(&self) -> f32 {
        if !self.open {
            0.
        } else if !self.details {
            256.
        } else {
            256. + 48. * 14. + 5. + 44.
        }
    }
}
impl Ui {
    fn play(&self, event: Sound) {
        sounds::play(&self.conf, event, false)
    }
    fn preview(&self, event: Sound) {
        sounds::play(&self.conf, event, true)
    }
    fn volume_at(&self, x: f32, w: &Window) -> u8 {
        let start =
            f32::from(w.viewport_size().width).max(880.) - 360. * self.scene.openness() + 198.;
        sounds::track_volume(x - start)
    }
    fn volume_key(&mut self, key: &Keystroke) -> bool {
        if !self.scene.audio.volume.focused
            || !self.scene.audio.open
            || !matches!(self.side, Side::Settings(_))
            || self.scene.audio.volume.active()
            || self.field != Field::None
            || key.modifiers.control
            || key.modifiers.alt
        {
            return false;
        }
        let current = sounds::volume(&self.conf);
        let Some(next) = sounds::volume_step(current, key.key.as_str()) else {
            return false;
        };
        if current != next {
            self.conf["soundVolume"] = json!(next);
            self.save();
        }
        true
    }
    fn cancel_volume(&mut self) {
        self.scene.audio.volume.finish(&mut self.conf, None);
    }
    fn audio_action(&mut self, key: &str) {
        match key {
            "setup" => {
                let open = !self.scene.audio.open;
                self.scene.audio.open = open;
                self.play(if open { Sound::Expand } else { Sound::Collapse })
            }
            "details" => {
                let more = !self.scene.audio.details;
                self.scene.audio.details = more;
                self.play(if more { Sound::Expand } else { Sound::Collapse })
            }
            "reset" => {
                self.conf["soundTheme"] = json!(5);
                self.conf["soundChoices"] = Value::Null;
                self.conf["soundVolume"] = json!(10);
                self.conf["panelsSwoosh"] = json!(false);
                self.save();
                self.play(Sound::Click)
            }
            _ => {
                let Some((id, direction)) = key.split_once(':') else {
                    return;
                };
                let d = match direction {
                    "prev" => -1,
                    "next" => 1,
                    "play" => 0,
                    _ => return,
                };
                let event = if id == "pack" {
                    if d != 0 {
                        sounds::next_pack(&mut self.conf, d)
                    }
                    Sound::Click
                } else {
                    let Some(&(event, _)) =
                        id.parse::<usize>().ok().and_then(|i| sounds::ROWS.get(i))
                    else {
                        return;
                    };
                    if d != 0 {
                        sounds::step(&mut self.conf, event, d)
                    }
                    event
                };
                if d != 0 {
                    self.save()
                }
                self.preview(event)
            }
        }
    }
}
impl Board<'_, '_, '_> {
    fn sound_picker(
        &mut self,
        top: f32,
        title: &'static str,
        value: &'static str,
        key: &str,
        dim: bool,
    ) -> f32 {
        let lines = title.contains('\n');
        let h = if lines { 53. } else { 48. };
        let y = if lines { top + 0.5 } else { top + 6. };
        for (i, line) in title.split('\n').enumerate() {
            self.label(
                65.,
                y + i as f32 * 18.,
                169.,
                line,
                13.5,
                if dim { 0x818181 } else { FG },
                true,
            )
        }
        self.label(
            65.,
            y + if lines { 36. } else { 18.5 },
            169.,
            value,
            12.5,
            if dim { 0x5b5b62 } else { TEXT },
            false,
        );
        for (x, icon, choice) in [
            (243., "ChevronLeft", "prev"),
            (275., "Volume2", "play"),
            (307., "ChevronRight", "next"),
        ] {
            let hit_key = format!("audio:{key}:{choice}");
            self.mark_ink(&hit_key);
            self.glyph(
                x - 7.,
                top + h / 2. - 7.,
                14.,
                icon,
                TEXT,
                if dim { 0.38 } else { 0.8 },
            );
            if !dim {
                self.hit_round(
                    x - 15.,
                    top + h / 2. - 15.,
                    30.,
                    30.,
                    15.,
                    hit_key,
                )
            }
        }
        top + h
    }
    fn sound_setup(&mut self, top: f32) -> f32 {
        let u = self.ui;
        let y = self.sound_picker(
            top,
            "Набор звуков",
            sounds::LABELS[sounds::theme(&u.conf)],
            "pack",
            false,
        );
        let volume = u.scene.audio.volume.displayed(&u.conf);
        self.label(65., y + 6., 119., "Громкость", 13.5, FG, true);
        self.label(
            65.,
            y + 24.5,
            115.,
            format!("{volume} %"),
            12.5,
            TEXT,
            false,
        );
        let thumb = u.scene.audio.slider.borrow_mut().frame(
            volume,
            u.scene.audio.volume.active(),
            u.flag("reduceMotion") || u.flag("lowQuality"),
            self.draw_time,
        );
        self.animate_lens |= thumb.pose.moving;
        let tx = 181.5;
        let x = tx + thumb.centre;
        let cy = y + 24.;
        self.add(
            rect(tx, cy - 4., 143., 8.)
                .rounded(px(4.))
                .bg(rgb(if u.flag("light") { 0xc6c5c9 } else { 0x34353b })),
        );
        if thumb.pose.position > 0. {
            self.add(
                rect(
                    tx,
                    cy - 4.,
                    (thumb.pose.position * 143.).clamp(8., 143.),
                    8.,
                )
                .rounded(px(4.))
                .bg(rgb(0x3291ff)),
            );
        }
        if u.scene.audio.volume.focused {
            self.add(
                rect(tx - 4., cy - 13., 151., 26.)
                    .rounded(px(13.))
                    .border_1()
                    .border_color(self.ink(BLUE, 0.8)),
            );
        }
        self.optical_lens(
            x - thumb.width / 2.,
            cy - thumb.height / 2.,
            thumb.width,
            thumb.height,
            thumb.pose,
            0.5,
            1.,
            "knob",
        );
        self.add(
            rect(174., y + 5., 158., 38.)
                .id("volume-slider")
                .group("glass-rail")
                .child(Self::rail_highlight(
                    tx - 174.,
                    cy - 4. - (y + 5.),
                    143.,
                    8.,
                    u.flag("light"),
                    thumb.pose.press,
                ))
                .on_hover(|_, w, _| w.refresh())
                .block_mouse_except_scroll()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    self.cx.listener(|v, e: &MouseDownEvent, w, cx| {
                        v.field = Field::None;
                        let level = v.volume_at(f32::from(e.position.x), w);
                        v.scene.audio.volume.drag(level);
                        cx.notify()
                    }),
                ),
        );
        let y = y + 48.;
        self.label(65., y + 7., 203., "Панели звучат «вжухом»", 13.5, FG, true);
        self.body(
            65.,
            y + 26.,
            200.,
            57.,
            "Если выключить, панели и окна будут звучать как раскрытие списка",
        );
        self.hit_row(54., y, 275., 88., 210., "flag:panelsSwoosh");
        self.toggle(275., y + 30., u.flag("panelsSwoosh"), "flag:panelsSwoosh");
        let y = y + 88.;
        self.label(65., y + 7., 230., "Звук каждого действия", 13.5, FG, true);
        self.body(
            65.,
            y + 26.,
            231.,
            42.,
            "Наведение, кнопки, тумблеры, панели, ошибки…",
        );
        self.icon(
            304.,
            y + 29.,
            14.,
            if u.scene.audio.details {
                "ChevronUp"
            } else {
                "ChevronDown"
            },
        );
        self.hit(54., y, 275., 72., "audio:details");
        let mut y = y + 72.;
        if u.scene.audio.details {
            for (i, (event, title)) in sounds::ROWS.into_iter().enumerate() {
                let dim = matches!(event, Sound::PanelOpen | Sound::PanelClose)
                    && !u.flag("panelsSwoosh");
                y = self.sound_picker(y, title, sounds::label(&u.conf, event), &i.to_string(), dim);
            }
            self.outline(
                65.,
                y + 6.,
                191.,
                28.,
                "Вернуть стандартные звуки",
                "audio:reset",
            );
            y += 44.;
        }
        debug_assert!((y - top - u.scene.audio.height()).abs() < 0.1);
        y
    }
}
