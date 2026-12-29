//! Ícones próprios (traço de 24x24), embutidos no binário e carregados pelo gpui como SVG.
use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

pub struct Assets;


macro_rules! icons {
    ($($name:literal => $body:literal),* $(,)?) => {
        fn svg(name: &str) -> Option<&'static str> {
            match name { $($name => Some(concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                $body, "</svg>")),)* _ => None }
        }
    };
}

icons! {
    "trim" => r#"<circle cx="6" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M8.1 8.1L20 20M8.1 15.9L20 4"/>"#,
    "crop" => r#"<path d="M6 2v14a2 2 0 0 0 2 2h14M18 22V8a2 2 0 0 0-2-2H2"/>"#,
    "rot_l" => r#"<path d="M3 12a9 9 0 1 0 3-6.7M3 4v5h5"/>"#,
    "rot_r" => r#"<path d="M21 12a9 9 0 1 1-3-6.7M21 4v5h-5"/>"#,
    "flip_h" => r#"<path d="M12 3v18M8 7L3 17h5zM16 7l5 10h-5z"/>"#,
    "flip_v" => r#"<path d="M3 12h18M7 8l5-5 5 5zM7 16l5 5 5-5z"/>"#,
    "res" => r#"<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>"#,
    "vol" => r#"<path d="M11 5L6 9H2v6h4l5 4zM15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/>"#,
    "vol_off" => r#"<path d="M11 5L6 9H2v6h4l5 4zM22 9l-6 6M16 9l6 6"/>"#,
    "speed" => r#"<path d="M3.3 17a9 9 0 1 1 17.4 0M12 14l4-4"/><circle cx="12" cy="14" r="1"/>"#,
    "repeat" => r#"<path d="M17 2l4 4-4 4M3 11V9a3 3 0 0 1 3-3h15M7 22l-4-4 4-4M21 13v2a3 3 0 0 1-3 3H3"/>"#,
    "stab" => r#"<path d="M2 8q2.5-4 5 0t5 0 5 0 5 0M2 16h20"/>"#,
    "image" => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="M21 15l-5-5L5 21"/>"#,
    "text" => r#"<path d="M4 7V4h16v3M9 20h6M12 4v16"/>"#,
    "delogo" => r#"<rect x="3" y="5" width="18" height="14" rx="2" stroke-dasharray="3 3"/><path d="M9 10l6 6M15 10l-6 6"/>"#,
    "play" => r#"<path d="M7 4l13 8-13 8z" fill="white"/>"#,
    "pause" => r#"<path d="M7 4h3v16H7zM14 4h3v16h-3z" fill="white"/>"#,
    "open" => r#"<path d="M3 6a2 2 0 0 1 2-2h4l2 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#,
    "gear" => r#"<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9L7 7M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>"#,
    "save" => r#"<path d="M12 3v12M7 10l5 5 5-5M4 21h16"/>"#,
    "minus" => r#"<path d="M5 12h14"/>"#,
    "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
    "reset" => r#"<path d="M3 2v6h6M3.5 13a9 9 0 1 0 2.6-6.4L3 8"/>"#,
    "music" => r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#,
    "film" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 4v16M17 4v16M3 12h18"/>"#,
    "bold" => r#"<path d="M7 4h6a4 4 0 0 1 0 8H7zM7 12h7a4 4 0 0 1 0 8H7z"/>"#,
    "italic" => r#"<path d="M19 4h-9M14 20H5M15 4L9 20"/>"#,
    "al_l" => r#"<path d="M3 6h18M3 12h12M3 18h16"/>"#,
    "al_c" => r#"<path d="M3 6h18M6 12h12M4 18h16"/>"#,
    "al_r" => r#"<path d="M3 6h18M9 12h12M5 18h16"/>"#,
    "scan" => r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-5-5"/>"#,
    "copy" => r#"<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>"#,
    "prev" => r#"<path d="M15 5l-7 7 7 7"/>"#,
    "next" => r#"<path d="M9 5l7 7-7 7"/>"#,
    "skip_b" => r#"<path d="M18 6l-6 6 6 6M10 6l-6 6 6 6"/>"#,
    "skip_f" => r#"<path d="M6 6l6 6-6 6M14 6l6 6-6 6"/>"#,
    "mark_in" => r#"<path d="M8 4H4v16h4M10 12h11M17 8l4 4-4 4"/>"#,
    "mark_out" => r#"<path d="M16 4h4v16h-4M14 12H3M7 8l-4 4 4 4"/>"#,
    "zoom_in" => r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-5-5M11 8v6M8 11h6"/>"#,
    "zoom_out" => r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-5-5M8 11h6"/>"#,
    "fit" => r#"<path d="M3 9V4h5M21 9V4h-5M3 15v5h5M21 15v5h-5"/>"#,
    "zoom_sel" => r#"<path d="M7 4v16M17 4v16M2 12h5M17 12h5M10 9l-3 3 3 3M14 9l3 3-3 3"/>"#,
    "check" => r#"<path d="M5 12l5 5L20 7"/>"#,
    "trash" => r#"<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>"#,
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg")).unwrap_or(path);
        Ok(svg(name).map(|s| Cow::Borrowed(s.as_bytes())))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> { Ok(vec![]) }
}
