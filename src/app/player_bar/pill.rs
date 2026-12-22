//! The player in Y2K: a floating pearl pill with the cover rising out of it and
//! a round time dial. It is built from the bar's own controls, so only the
//! arrangement and the materials differ from Classic.

use super::*;

/// The pill's room from the sheet's sides.
const SIDE: f32 = 1.3125;
const HEIGHT: Rems = Rems(5.75);
/// How far in the cover sits, so the pill's round end shows whole beside it.
const COVER_INSET: Rems = Rems(1.75);
/// The same for the stacked pill, whose corner is tighter.
const STACKED_INSET: Rems = Rems(1.25);
/// The cover in the one-row pill, taller than the pill itself.
const COVER: Rems = Rems(7.375);
/// The cover when the pill is stacked in three rows.
const STACKED_COVER: Rems = Rems(4.5);
/// How far the cover sits above the pill's bottom edge.
const COVER_LIFT: Rems = Rems(0.8125);
const DIAL: Rems = Rems(4.25);
const STACKED_DIAL: Rems = Rems(3.5);
const BUTTON: Rems = Rems(2.25);
const STACKED_BUTTON: Rems = Rems(2.);
const PLAY: Rems = Rems(4.25);
const STACKED_PLAY: Rems = Rems(2.75);
const VOLUME_WIDTH: Rems = Rems(6.);

/// Everything in the one-row pill that never shrinks or leaves: padding, the
/// transport, the dial, three buttons and the gaps between those groups.
const FIXED: f32 = 29.;
/// The least room for the cover, the song's name and its heart.
const META_MIN: f32 = 16.5;
/// The shortest groove worth seeking on, with its gap.
const GROOVE_MIN: f32 = 6.;

/// What fits in a pill of a given width, in rems.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PillLayout {
    /// Too narrow for one row: the groove and the buttons take rows of their
    /// own.
    stacked: bool,
    meta: f32,
    groove: f32,
    mini: bool,
    slider: bool,
}

/// Spare room goes to the groove first, then the mini player button, then the
/// volume slider, so they leave in the opposite order.
fn pill_layout(width: f32) -> PillLayout {
    if width < FIXED + META_MIN {
        return PillLayout {
            stacked: true,
            meta: width - STACKED_DIAL.0 - STACKED_INSET.0 * 2. - 0.5,
            groove: width - STACKED_INSET.0 * 2. - 1.,
            mini: false,
            slider: false,
        };
    }
    let mut spare = width - FIXED - META_MIN;
    let mut take = |wanted: f32, offered: bool| {
        let taken = offered && spare >= wanted;
        if taken {
            spare -= wanted;
        }
        taken
    };
    let groove = take(GROOVE_MIN, true);
    let mini = take(2.375, groove);
    let slider = take(VOLUME_WIDTH.0 + 0.125, mini);
    let grown = if groove {
        (spare * 0.35).min(6.)
    } else {
        spare
    };
    PillLayout {
        stacked: false,
        meta: META_MIN + grown,
        groove: if groove {
            GROOVE_MIN - 0.5 + spare - grown
        } else {
            0.
        },
        mini,
        slider,
    }
}

impl PlayerBar {
    pub(super) fn pill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = appearance::Appearance::palette(cx);
        let rem_size = window.rem_size();
        let width = window.viewport_size().width / rem_size
            - self.sidebar_width.get().0
            - y2k::SHEET_MARGIN.0
            - SIDE * 2.;
        let layout = pill_layout(width);

        let player = self.player.read(cx);
        let now_playing = player.shared_now_playing();
        let playing = player.playing();
        let shuffle = player.shuffle();
        let repeat = player.repeat();
        let position_ms = player.position_ms(cx.background_executor().now());
        let volume = player.volume();
        let volume_dragging = player.volume_dragging();
        let skip_target = self.skip_hover.map(|skip| match skip {
            Skip::Previous => player.previous_track().map(|track| (**track).clone()),
            Skip::Next => player.next_track().cloned(),
        });
        let duration_ms = now_playing.as_deref().map_or(0, |track| track.duration_ms);
        let volume_icon = if volume == 0. {
            CadenceIcon::SpeakerMuted
        } else {
            CadenceIcon::Speaker
        };

        let cover = if layout.stacked { STACKED_COVER } else { COVER };
        self.sync_metadata(now_playing, Some(cover), cx);
        let metadata =
            div()
                .flex_none()
                .w(Rems(layout.meta))
                .h(cover)
                .child(self.metadata.clone().cached(gpui_kit::StyleRefinement {
                    size: gpui_kit::SizeRefinement {
                        width: Some(gpui_kit::relative(1.).into()),
                        height: Some(cover.into()),
                    },
                    ..Default::default()
                }));

        let (button, play) = if layout.stacked {
            (STACKED_BUTTON, STACKED_PLAY)
        } else {
            (BUTTON, PLAY)
        };
        let transport = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Rems(0.125))
            .child(self.shuffle_control(palette, shuffle, button, cx))
            .child(self.skip_control(Skip::Previous, palette, &skip_target, button, cx))
            .child(self.play_control(palette, playing, play, tokens::PLAYBACK_ICON, cx))
            .child(self.skip_control(Skip::Next, palette, &skip_target, button, cx))
            .child(self.repeat_control(palette, repeat, button, cx));
        let tools = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Rems(0.125))
            .child(self.lyrics_button(palette, window, cx).size(button))
            .child(self.queue_button(palette, window, cx).size(button))
            .when(layout.mini, |tools| {
                tools.child(Self::mini_player_control(palette).size(button))
            })
            .child(self.volume_button(palette, volume_icon, cx).size(button))
            .when(layout.slider, |tools| {
                tools.child(self.volume_slider(palette, volume, volume_dragging, VOLUME_WIDTH, cx))
            });
        let groove = (layout.groove > 0.).then(|| {
            self.seek_bar(
                palette,
                position_ms,
                duration_ms,
                Rems(layout.groove),
                window,
                cx,
            )
            .into_any_element()
        });
        let dial = self.time_dial(
            palette,
            position_ms,
            duration_ms,
            if layout.stacked { STACKED_DIAL } else { DIAL },
            cx,
        );

        // The pearl is a layer of its own: gpui paints an element's border over
        // its children, which would rule a line across the rising cover.
        let pill = div().relative().w_full().flex();
        let pearl = y2k::pearl(div(), palette).absolute().inset_0();
        let pill = if layout.stacked {
            pill.child(pearl.rounded(Rems(2.)))
                .flex_col()
                .gap_2()
                .px(STACKED_INSET)
                .pb_2()
                .child(
                    div()
                        .flex()
                        .items_end()
                        .justify_between()
                        // The cover still rises out of the top.
                        .mt(Rems(-1.))
                        .child(metadata)
                        .child(dial),
                )
                .children(groove.map(|groove| div().flex().justify_center().child(groove)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(transport)
                        .child(tools),
                )
        } else {
            pill.h(HEIGHT)
                .child(pearl.rounded_full())
                .items_center()
                .justify_between()
                .gap_2()
                .pl(COVER_INSET)
                .pr_3()
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .flex()
                        .flex_col()
                        .justify_end()
                        .pb(COVER_LIFT)
                        .child(metadata),
                )
                .child(transport)
                .children(groove)
                .child(dial)
                .child(tools)
        };

        div()
            .flex_none()
            .w_full()
            .px(Rems(SIDE))
            .pt_4()
            .pb(Rems(1.125))
            .child(pill)
            .into_any_element()
    }

    /// The time left, inside an arc that fills as the song plays. Pressing it
    /// shows the time played instead.
    fn time_dial(
        &self,
        palette: CadencePalette,
        position_ms: u32,
        duration_ms: u32,
        size: Rems,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shown = self.scrubber.displayed_ms(position_ms, duration_ms);
        let fraction = if duration_ms > 0 {
            (shown as f32 / duration_ms as f32).clamp(0., 1.)
        } else {
            0.
        };
        let played = self.dial_shows_played;
        let time = dial_time(shown, duration_ms, played);
        let label = if played { "Time played" } else { "Time left" };
        y2k::button(
            components::filled_button(palette, "time-dial"),
            palette,
            false,
        )
        .test_support()
        .aria_label(format!("{label} {time}"))
        .relative()
        .flex_none()
        .size(size)
        .rounded_full()
        .child(y2k::dial_arc(palette, fraction))
        .child(
            div()
                .font_family(y2k::FONT_NARROW)
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                // "-1:02:33" has to fit inside the arc.
                .text_size(if time.len() > 6 {
                    Rems(0.6875)
                } else {
                    Rems(0.8125)
                })
                .text_color(rgb(palette.text_primary))
                .child(time),
        )
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx)
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.dial_shows_played = !this.dial_shows_played;
            cx.notify();
        }))
    }
}

/// What the dial reads: the time left, or the time played, with hours once
/// there are any. With no song there is nothing to count down, so no minus.
fn dial_time(shown_ms: u32, duration_ms: u32, played: bool) -> String {
    let ms = if played {
        shown_ms
    } else {
        duration_ms.saturating_sub(shown_ms)
    };
    let sign = if played || duration_ms == 0 { "" } else { "-" };
    let seconds = ms / 1000;
    if seconds < 3600 {
        format!("{sign}{}", format_duration(ms))
    } else {
        format!(
            "{sign}{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The width a layout asks for, which must never exceed the pill's.
    fn used(layout: PillLayout) -> f32 {
        FIXED
            + layout.meta
            + if layout.groove > 0. {
                layout.groove + 0.5
            } else {
                0.
            }
            + if layout.mini { 2.375 } else { 0. }
            + if layout.slider {
                VOLUME_WIDTH.0 + 0.125
            } else {
                0.
            }
    }

    #[test]
    fn the_dial_counts_hours_and_shows_no_minus_without_a_song() {
        assert_eq!(dial_time(0, 3_753_000, false), "-1:02:33");
        assert_eq!(dial_time(3_600_000, 3_753_000, true), "1:00:00");
        assert_eq!(dial_time(60_000, 240_000, false), "-3:00");
        assert_eq!(dial_time(0, 0, false), "0:00");
    }

    #[test]
    fn controls_leave_one_at_a_time_and_never_overflow() {
        for tenth in ((FIXED + META_MIN) * 10.).ceil() as u32..900 {
            let width = tenth as f32 / 10.;
            let layout = pill_layout(width);
            assert!(!layout.stacked);
            assert!(used(layout) <= width + 0.01, "{width}: {layout:?}");
            assert!(!layout.slider || layout.mini);
            assert!(!layout.mini || layout.groove > 0.);
        }
        assert!(pill_layout(80.).slider);
        assert!(!pill_layout(58.).slider && pill_layout(58.).mini);
        assert!(!pill_layout(46.).mini && pill_layout(46.).groove == 0.);
        assert!(pill_layout(30.).stacked);
    }
}
