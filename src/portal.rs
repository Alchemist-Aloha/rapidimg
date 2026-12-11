//! Desktop settings from the XDG settings portal, read on a dedicated thread: the color
//! scheme (system dark mode, as GPUI's window appearance), the accent color (GNOME scheme),
//! the GNOME UI font and the animation preference. Color, accent and reduced motion are
//! followed live; the font is read once.

use futures::{StreamExt, stream::SelectAll};
use rapidimg_core::palette::Rgba;

const GNOME: &str = "org.gnome.desktop.interface";
const ANIMATIONS: &str = "enable-animations";

/// One portal value, sent to the viewer.
#[derive(Debug)]
pub enum Portal {
    /// `color-scheme` is `prefer-dark`.
    Dark(bool),
    /// The accent color; `None` when unset.
    Accent(Option<Rgba>),
    /// `org.gnome.desktop.interface font-name`.
    Font(String),
    /// `enable-animations == false`.
    ReducedMotion(bool),
}

/// Start the listener; `send` returns false once the viewer is gone.
pub fn spawn(send: impl Fn(Portal) -> bool + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("rapidimg-portal".into())
        .spawn(move || futures::executor::block_on(run(send)));
    if let Err(e) = spawned {
        log::warn!("no settings portal thread: {e}");
    }
}

fn accent(c: ashpd::desktop::Color) -> Option<Rgba> {
    let rgb = [c.red(), c.green(), c.blue()];
    // Out-of-range components mean "no accent set".
    rgb.iter().all(|v| (0.0..=1.0).contains(v)).then(|| Rgba {
        r: rgb[0] as f32,
        g: rgb[1] as f32,
        b: rgb[2] as f32,
        a: 1.,
    })
}

fn dark(s: ashpd::desktop::settings::ColorScheme) -> bool {
    matches!(s, ashpd::desktop::settings::ColorScheme::PreferDark)
}

async fn run(send: impl Fn(Portal) -> bool) {
    use ashpd::desktop::settings::{ReducedMotion, Settings};
    let settings = match Settings::new().await {
        Ok(s) => s,
        Err(e) => return log::debug!("no settings portal: {e}"),
    };
    match settings.color_scheme().await {
        Ok(s) if !send(Portal::Dark(dark(s))) => return,
        Ok(_) => {}
        Err(e) => log::debug!("no portal color scheme: {e}"),
    }
    match settings.accent_color().await {
        Ok(c) if !send(Portal::Accent(accent(c))) => return,
        Ok(_) => {}
        Err(e) => log::debug!("no portal accent color: {e}"),
    }
    // shortcut: read once; a GNOME font change applies on the next start.
    match settings.read::<String>(GNOME, "font-name").await {
        Ok(f) => {
            if !send(Portal::Font(f)) {
                return;
            }
        }
        Err(e) => log::debug!("no portal GNOME font: {e}"),
    }
    let mut changes = SelectAll::new();
    match settings.receive_color_scheme_changed().await {
        Ok(s) => changes.push(s.map(|s| Portal::Dark(dark(s))).boxed()),
        Err(e) => log::debug!("portal scheme changes unavailable: {e}"),
    }
    match settings.receive_accent_color_changed().await {
        Ok(s) => changes.push(s.map(|c| Portal::Accent(accent(c))).boxed()),
        Err(e) => log::debug!("portal accent changes unavailable: {e}"),
    }
    let motion = |m| Portal::ReducedMotion(m == ReducedMotion::ReducedMotion);
    let standard = settings.receive_reduced_motion_changed().await;
    match settings.reduced_motion().await {
        Ok(initial) => {
            if !send(motion(initial)) {
                return;
            }
            match standard {
                Ok(s) => changes.push(s.map(motion).boxed()),
                Err(e) => log::debug!("portal motion changes unavailable: {e}"),
            }
        }
        Err(e) => {
            log::debug!("no standard portal motion preference: {e}");
            let legacy = settings
                .receive_setting_changed_with_args::<bool>(GNOME, ANIMATIONS)
                .await;
            match settings.read::<bool>(GNOME, ANIMATIONS).await {
                Ok(enable) if !send(Portal::ReducedMotion(!enable)) => return,
                Ok(_) => {}
                Err(e) => log::debug!("no GNOME animation preference: {e}"),
            }
            match legacy {
                Ok(s) => changes.push(
                    s.filter_map(|result| async move {
                        match result {
                            Ok(enable) => Some(Portal::ReducedMotion(!enable)),
                            Err(e) => {
                                log::warn!("invalid portal animation preference: {e}");
                                None
                            }
                        }
                    })
                    .boxed(),
                ),
                Err(e) => log::debug!("GNOME animation changes unavailable: {e}"),
            }
        }
    }
    while let Some(p) = changes.next().await {
        if !send(p) {
            break;
        }
    }
}
