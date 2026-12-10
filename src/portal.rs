//! Desktop settings from the XDG settings portal, read on a dedicated thread: the color
//! scheme (system dark mode, as GPUI's window appearance), the accent color (GNOME scheme),
//! the GNOME UI font and the animation preference. Changes to the color scheme and accent
//! are followed; the font and animation preference are read once, as in the GPUI frontend.

use futures::StreamExt;
use rapidimg_core::palette::Rgba;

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
    use ashpd::desktop::settings::Settings;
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
    match settings
        .read::<String>("org.gnome.desktop.interface", "font-name")
        .await
    {
        Ok(f) => {
            if !send(Portal::Font(f)) {
                return;
            }
        }
        Err(e) => log::debug!("no portal GNOME font: {e}"),
    }
    match settings
        .read::<bool>("org.gnome.desktop.interface", "enable-animations")
        .await
    {
        Ok(enable) if !send(Portal::ReducedMotion(!enable)) => return,
        Ok(_) => {}
        Err(e) => log::debug!("no portal animation preference: {e}"),
    }
    let schemes = settings.receive_color_scheme_changed().await;
    let accents = settings.receive_accent_color_changed().await;
    let schemes = schemes.map(|s| s.map(|s| Portal::Dark(dark(s))).boxed());
    let accents = accents.map(|s| s.map(|c| Portal::Accent(accent(c))).boxed());
    let mut changes = match (schemes, accents) {
        (Ok(a), Ok(b)) => futures::stream::select(a, b).boxed(),
        (Ok(a), Err(e)) | (Err(e), Ok(a)) => {
            log::debug!("portal change stream unavailable: {e}");
            a
        }
        (Err(e), Err(_)) => return log::debug!("portal change streams unavailable: {e}"),
    };
    while let Some(p) = changes.next().await {
        if !send(p) {
            break;
        }
    }
}
