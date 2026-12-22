//! Naming and making a new playlist, in a dialog over the window.
//!
//! Opened from the sidebar when there are no playlists yet, and from the
//! Playlists page. The playlist is private and empty; the workspace opens it
//! once Spotify has made it, so songs can go in straight away.

use super::playback_help::{
    actions, badge, body, buttons, dialog_card, primary_button, quiet_link, title,
};
use super::*;
use crate::backend::BackendCommand;
use gpui_kit::TestSupportExt as _;

/// Spotify's own limit on a playlist's name.
const NAME_LIMIT: usize = 100;

pub(super) enum CreatePlaylistEvent {
    /// Spotify made it; the workspace takes it from here.
    Created(model::Playlist),
    Cancel,
}

pub(super) struct CreatePlaylistDialog {
    /// What an empty field makes, as Spotify does: "My playlist #3".
    default_name: SharedString,
    /// Made on the first draw, which is the first time there is a window to
    /// make it in.
    input: Option<Entity<InputState>>,
    focused: bool,
    busy: bool,
    error: Option<SharedString>,
    request: Option<gpui_kit::Task<()>>,
    _subscription: Option<Subscription>,
}

impl EventEmitter<CreatePlaylistEvent> for CreatePlaylistDialog {}

/// "My playlist #N", where N is one more than the playlists there already are.
fn default_name(existing: usize) -> SharedString {
    format!("My playlist #{}", existing + 1).into()
}

/// What to call the playlist: what was typed, or the default when it is empty.
fn chosen_name(typed: &str, default: &str) -> String {
    let typed = typed.trim();
    let name = if typed.is_empty() { default } else { typed };
    name.chars().take(NAME_LIMIT).collect()
}

impl CreatePlaylistDialog {
    pub(super) fn new(existing_playlists: usize) -> Self {
        Self {
            default_name: default_name(existing_playlists),
            input: None,
            focused: false,
            busy: false,
            error: None,
            request: None,
            _subscription: None,
        }
    }

    /// Closing while Spotify is still making it would lose the answer.
    pub(super) fn busy(&self) -> bool {
        self.busy
    }

    fn input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(input) = &self.input {
            return input.clone();
        }
        let placeholder = self.default_name.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        self._subscription = Some(cx.subscribe(
            &input,
            |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(cx),
                _ => {}
            },
        ));
        self.input = Some(input.clone());
        input
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let typed = self
            .input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        let name = chosen_name(&typed, &self.default_name);
        self.busy = true;
        self.error = None;
        let backend = services::AppServices::backend(cx);
        let reply = catalog::request(&backend, |respond| BackendCommand::CreatePlaylist {
            name,
            respond,
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.request = None;
                match result {
                    Ok(playlist) => cx.emit(CreatePlaylistEvent::Created(playlist)),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for CreatePlaylistDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = appearance::Appearance::palette(cx);
        let input = self.input(window, cx);
        if !self.focused {
            self.focused = true;
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let busy = self.busy;
        dialog_card(palette, "create-playlist-card")
            .test_support()
            .child(badge(palette, CadenceIcon::Playlist))
            .child(title(palette, "New playlist"))
            .child(body(
                palette,
                "Give it a name. You can add songs right after.",
            ))
            .child(
                div()
                    .mt_4()
                    .child(Input::new(&input).id("create-playlist-name").w_full()),
            )
            .when_some(self.error.clone(), |card, error| {
                card.child(
                    div()
                        .id("create-playlist-error")
                        .mt_3()
                        .px_3()
                        .py_2p5()
                        .rounded(tokens::CONTROL_RADIUS)
                        .bg(rgb(palette.surface_raised))
                        .map(|field| components::well_material(field, palette))
                        .text_size(tokens::CAPTION_TEXT)
                        .line_height(relative(1.45))
                        .text_color(rgb(palette.text))
                        .child(error)
                        .test_support(),
                )
            })
            .child(
                actions()
                    .child(
                        quiet_link(palette, "create-playlist-cancel", "Cancel", window).on_click(
                            cx.listener(|this, _, _, cx| {
                                if !this.busy {
                                    cx.emit(CreatePlaylistEvent::Cancel);
                                }
                            }),
                        ),
                    )
                    .child(buttons().child({
                        let button = primary_button(
                            palette,
                            "create-playlist-submit",
                            if busy { "Creating…" } else { "Create" },
                        )
                        .test_support();
                        if busy {
                            button.opacity(0.45).cursor_default()
                        } else {
                            button.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                        }
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_name_makes_the_default() {
        assert_eq!(default_name(0), "My playlist #1");
        assert_eq!(default_name(4), "My playlist #5");
        assert_eq!(chosen_name("   ", "My playlist #3"), "My playlist #3");
        assert_eq!(chosen_name("  Road trip ", "My playlist #3"), "Road trip");
    }

    #[test]
    fn a_long_name_is_cut_to_spotifys_limit() {
        let long = "x".repeat(250);
        assert_eq!(chosen_name(&long, "d").chars().count(), NAME_LIMIT);
    }
}
