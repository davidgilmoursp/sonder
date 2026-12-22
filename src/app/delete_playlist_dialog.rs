//! Asking before a playlist is deleted, in a dialog over the window.
//!
//! Opened from a playlist's right-click menu in the sidebar. Deleting cannot be
//! undone from Sonder, so nothing happens until the listener says so here.

use super::playback_help::{
    actions, badge, body, buttons, dialog_card, primary_button, quiet_link, title,
};
use super::*;
use crate::backend::BackendCommand;
use gpui_kit::TestSupportExt as _;

pub(super) enum DeletePlaylistEvent {
    /// Spotify took it out of the library; the workspace takes it from here.
    Deleted(model::Playlist),
    Cancel,
}

pub(super) struct DeletePlaylistDialog {
    playlist: model::Playlist,
    /// The listener made it, so it is deleted rather than just removed from
    /// their library.
    own: bool,
    busy: bool,
    error: Option<SharedString>,
    request: Option<gpui_kit::Task<()>>,
}

impl EventEmitter<DeletePlaylistEvent> for DeletePlaylistDialog {}

impl DeletePlaylistDialog {
    pub(super) fn new(playlist: model::Playlist, own: bool) -> Self {
        Self {
            playlist,
            own,
            busy: false,
            error: None,
            request: None,
        }
    }

    /// Closing while Spotify is still answering would lose the answer.
    pub(super) fn busy(&self) -> bool {
        self.busy
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let playlist = self.playlist.clone();
        let backend = services::AppServices::backend(cx);
        let playlist_id = playlist.source_id.clone();
        let reply = catalog::request(&backend, |respond| BackendCommand::DeletePlaylist {
            playlist_id,
            respond,
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.request = None;
                match result {
                    Ok(()) => cx.emit(DeletePlaylistEvent::Deleted(playlist)),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for DeletePlaylistDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = appearance::Appearance::palette(cx);
        let busy = self.busy;
        let (heading, detail, action, working) = if self.own {
            (
                "Delete playlist?",
                format!(
                    "“{}” will be deleted from your Spotify account. This can’t be undone here.",
                    self.playlist.name
                ),
                "Delete",
                "Deleting…",
            )
        } else {
            (
                "Remove playlist?",
                format!(
                    "“{}” will be removed from your library. You can follow it again from Spotify.",
                    self.playlist.name
                ),
                "Remove",
                "Removing…",
            )
        };
        dialog_card(palette, "delete-playlist-card")
            .test_support()
            .child(badge(palette, CadenceIcon::Trash))
            .child(title(palette, heading))
            .child(body(palette, detail))
            .when_some(self.error.clone(), |card, error| {
                card.child(
                    div()
                        .id("delete-playlist-error")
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
                        quiet_link(palette, "delete-playlist-cancel", "Cancel", window).on_click(
                            cx.listener(|this, _, _, cx| {
                                if !this.busy {
                                    cx.emit(DeletePlaylistEvent::Cancel);
                                }
                            }),
                        ),
                    )
                    .child(buttons().child({
                        let button = primary_button(
                            palette,
                            "delete-playlist-confirm",
                            if busy { working } else { action },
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
