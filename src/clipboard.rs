//! Wayland text clipboard for egui. Clipboard transfers run off the UI thread, and only
//! the focused search editor interprets Ctrl+C/X/V as clipboard keys.

use eframe::egui::{self, Event, Key};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::sync::{Arc, mpsc};

struct Paste {
    session: u64,
    text: Option<String>,
}

enum Request {
    Paste(u64),
    Copy(String),
}

type Display = Arc<dyn HasDisplayHandle + Send + Sync>;

/// Lazily attach the clipboard to the viewer's own Wayland connection.
#[derive(Default)]
pub(crate) struct Clipboard {
    display: Option<Display>,
    worker: Option<(mpsc::Sender<Request>, mpsc::Receiver<Paste>)>,
    pending: bool,
}

impl Clipboard {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            // Keep the window (and its display) alive for the lifetime of the worker.
            display: cc.winit_window().cloned().map(|window| window as Display),
            ..Self::default()
        }
    }

    fn send(&mut self, ctx: &egui::Context, request: Request) -> bool {
        if let Some(display) = self.display.take() {
            let (request_tx, requests) = mpsc::channel();
            let (replies, reply_rx) = mpsc::channel();
            let ctx = ctx.clone();
            match std::thread::Builder::new()
                .name("rapidimg-clipboard".into())
                .spawn(move || {
                    let Ok(handle) = display.display_handle() else {
                        log::warn!("clipboard unavailable: no Wayland display handle");
                        return;
                    };
                    let RawDisplayHandle::Wayland(handle) = handle.as_raw() else {
                        log::warn!("clipboard unavailable: not a Wayland display");
                        return;
                    };
                    // SAFETY: `display` owns the window's display handle and is dropped after
                    // `clipboard`. The connection stays live while smithay owns its event queue.
                    let clipboard =
                        unsafe { smithay_clipboard::Clipboard::new(handle.display.as_ptr()) };
                    for request in requests {
                        match request {
                            Request::Copy(text) => clipboard.store(text),
                            Request::Paste(session) => {
                                let text = clipboard
                                    .load()
                                    .inspect_err(|e| log::debug!("clipboard text unavailable: {e}"))
                                    .ok();
                                if replies.send(Paste { session, text }).is_err() {
                                    break;
                                }
                                ctx.request_repaint();
                            }
                        }
                    }
                }) {
                Ok(_) => self.worker = Some((request_tx, reply_rx)),
                Err(e) => log::warn!("no clipboard thread: {e}"),
            }
        }
        self.worker
            .as_ref()
            .is_some_and(|(tx, _)| tx.send(request).is_ok())
    }

    pub(crate) fn input(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
        session: Option<u64>,
    ) {
        if let Some((_, rx)) = &self.worker {
            match rx.try_recv() {
                Ok(paste) => {
                    self.pending = false;
                    if session == Some(paste.session)
                        && let Some(text) = paste.text
                    {
                        raw.events.push(Event::Paste(text));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.pending = false;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(session) = session else { return };
        raw.events.retain_mut(|event| {
            if let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
                && modifiers.ctrl
                && !modifiers.shift
                && !modifiers.alt
                && !modifiers.mac_cmd
            {
                match key {
                    Key::C => *event = Event::Copy,
                    Key::X => *event = Event::Cut,
                    Key::V => {
                        if !self.pending {
                            self.pending = self.send(ctx, Request::Paste(session));
                        }
                        return false;
                    }
                    _ => {}
                }
            }
            true
        });
    }

    pub(crate) fn output(&mut self, ctx: &egui::Context) {
        ctx.output_mut(|o| {
            o.commands.retain_mut(|command| {
                if let egui::OutputCommand::CopyText(text) = command {
                    self.send(ctx, Request::Copy(std::mem::take(text)));
                    false
                } else {
                    true
                }
            })
        });
    }
}
