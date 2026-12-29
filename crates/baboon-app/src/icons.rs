//! The window's glyphs: small line drawings on a 24-point grid, drawn here rather than taken
//! from the system so they are the same wherever the app runs. Each is tinted by the text
//! colour of whatever it sits in.

use gpui::{svg, AssetSource, SharedString, Styled, Svg};
use std::borrow::Cow;

/// The drawing of a glyph, as the inside of an SVG.
fn drawing(name: &str) -> Option<&'static str> {
    Some(match name {
        "menu" => r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#,
        "window-maximize" => r#"<rect x="5" y="5" width="14" height="14" rx="1.500"/>"#,
        "window-restore" => {
            r#"<rect x="4" y="8" width="12" height="12" rx="1.500"/><path d="M8 8V5.500A1.500 1.500 0 0 1 9.500 4h9A1.500 1.500 0 0 1 20 5.500v9a1.500 1.500 0 0 1-1.500 1.500H16"/>"#
        }
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "bold" => r#"<path d="M7 5h6a3.500 3.500 0 0 1 0 7H7zM7 12h7a3.500 3.500 0 0 1 0 7H7z"/>"#,
        "italic" => r#"<path d="M19 4h-9M14 20H5M15 4L9 20"/>"#,
        "strikethrough" => r#"<path d="M16 4H9a3 3 0 0 0-2.800 4M14 12a4 4 0 0 1 0 8H6M4 12h16"/>"#,
        "list-number" => r#"<path d="M10 6h11M10 12h11M10 18h11M4 6h1v4M4 10h2M6 18H4c0-1 2-2 2-3s-1-1.500-2-1"/>"#,
        "list-bullet" => r#"<path d="M9 6h12M9 12h12M9 18h12M4 6h.010M4 12h.010M4 18h.010"/>"#,
        "quote" => r#"<path d="M4 5v14M9 7h11M9 12h11M9 17h7"/>"#,
        "sparkles" => {
            r#"<path d="M11 3l1.900 5.100L18 10l-5.100 1.900L11 17l-1.900-5.100L4 10l5.100-1.900zM18.500 15l.900 2.100 2.100.900-2.100.900-.900 2.100-.900-2.100-2.100-.900 2.100-.900z"/>"#
        }
        "hash" => r#"<path d="M5 9h14M5 15h14M10 4L8 20M16 4l-2 16"/>"#,
        "code-block" => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M10 9l-3 3 3 3M14 9l3 3-3 3"/>"#,
        "textformat" => r#"<path d="M3 18l5-12 5 12M5 14h6M21 18v-7M21 14.500a3 3 0 1 1-6 0 3 3 0 0 1 6 0z"/>"#,
        "bubble" => r#"<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/>"#,
        "globe" => r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>"#,
        "graph" => {
            r#"<circle cx="6" cy="5" r="2"/><circle cx="6" cy="19" r="2"/><circle cx="18" cy="12" r="2"/><path d="M6 7v10M6 12h6a4 4 0 0 0 4-0"/>"#
        }
        "split-right" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M12 4v16"/>"#,
        "split-down" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 12h18"/>"#,
        "minus" => r#"<path d="M5 12h14"/>"#,
        "person" => r#"<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>"#,
        "photo" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="9" cy="9" r="2"/><path d="M21 15l-3.1-3.1a2 2 0 0 0-2.8 0L6 21"/>"#
        }
        "file-text" => {
            r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4M8 13h8M8 17h6"/>"#
        }
        "x" => r#"<path d="M18 6L6 18M6 6l12 12"/>"#,
        "check" => r#"<path d="M20 6L9 17l-5-5"/>"#,
        "chevron-down" => r#"<path d="M6 9l6 6 6-6"/>"#,
        "chevron-right" => r#"<path d="M9 6l6 6-6 6"/>"#,
        "chevron-up" => r#"<path d="M18 15l-6-6-6 6"/>"#,
        "chevron-updown" => r#"<path d="M7 15l5 5 5-5M7 9l5-5 5 5"/>"#,
        "search" => r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>"#,
        "zoom-in" => r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3M11 8v6M8 11h6"/>"#,
        "zoom-out" => r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3M8 11h6"/>"#,
        "branch" => r#"<path d="M6 3v12"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#,
        "folder" => {
            r#"<path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z"/>"#
        }
        "folder-plus" => {
            r#"<path d="M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2zM12 10v6M9 13h6"/>"#
        }
        "file" => r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#,
        "terminal" => r#"<path d="M4 17l6-6-6-6M12 19h8"/>"#,
        "code" => r#"<path d="M16 18l6-6-6-6M8 6l-6 6 6 6"/>"#,
        "command" => r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#,
        "brush" => {
            r#"<path d="M18.4 2.6a2.1 2.1 0 0 1 3 3L12 15l-3.5.5L9 12z"/><path d="M7.5 15.5C5 15.5 4 17.5 4 19c0 1-1 1.5-2 2 2 .5 6.5.5 7.5-3"/>"#
        }
        "gear" => {
            r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#
        }
        "pin" => {
            r#"<path d="M12 17v5M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9A2 2 0 0 1 15 10.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#
        }
        "grid" => r#"<path d="M3 3h7v7H3zM14 3h7v7h-7zM14 14h7v7h-7zM3 14h7v7H3z"/>"#,
        "more" => r#"<circle cx="12" cy="12" r="10"/><path d="M8 12h.01M12 12h.01M16 12h.01"/>"#,
        "refresh" => r#"<path d="M3 12a9 9 0 0 1 15-6.7L21 8M21 3v5h-5M21 12a9 9 0 0 1-15 6.7L3 16M3 21v-5h5"/>"#,
        "warning" => r#"<path d="M10.3 3.9L1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0zM12 9v4M12 17h.01"/>"#,
        "bell" => r#"<path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/>"#,
        "box" => {
            r#"<path d="M21 8a2 2 0 0 0-1-1.7l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.7l7 4a2 2 0 0 0 2 0l7-4a2 2 0 0 0 1-1.7z"/><path d="M3.3 7L12 12l8.7-5M12 22V12"/>"#
        }
        "home" => r#"<path d="M3 11l9-8 9 8"/><path d="M5 10v10h14V10"/>"#,
        "power" => r#"<path d="M12 3v9"/><path d="M6.300 6.300a8 8 0 1 0 11.400 0"/>"#,
        "window" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18"/>"#,
        "expand" => r#"<path d="M14 4h6v6M20 4l-7 7M10 20H4v-6M4 20l7-7"/>"#,
        "trash" => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>"#,
        "merge" => r#"<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M6 21V9a9 9 0 0 0 9 9"/>"#,
        "link" => {
            r#"<path d="M10 13a5 5 0 0 0 7.500.500l3-3a5 5 0 0 0-7.100-7.100l-1.700 1.700"/><path d="M14 11a5 5 0 0 0-7.500-.500l-3 3a5 5 0 0 0 7.100 7.100l1.700-1.700"/>"#
        }
        "tab" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18"/>"#,
        "lock" => r#"<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#,
        "arrow-up" => r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#,
        "arrow-right" => r#"<path d="M5 12h14M12 5l7 7-7 7"/>"#,
        "star" => r#"<path d="M12 3l2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3l-5.6 2.9 1.1-6.2L3 9.6l6.2-.9z"/>"#,
        "arrow-down" => r#"<path d="M12 5v14M19 12l-7 7-7-7"/>"#,
        "collapse" => r#"<path d="M4 14h6v6M20 10h-6V4M14 10l7-7M3 21l7-7"/>"#,
        "fold-rows" => r#"<path d="M12 22v-6M12 8V2M4 12h16M15 19l-3-3-3 3M15 5l-3 3-3-3"/>"#,
        "list-indent" => r#"<path d="M3 6h.01M8 6h13M7 12h.01M12 12h9M7 18h.01M12 18h9"/>"#,
        "file-plus" => {
            r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4M9 15h6M12 12v6"/>"#
        }
        "copy" => r#"<rect x="8" y="8" width="14" height="14" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#,
        "undo" => r#"<path d="M9 14L4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#,
        "sparkle-search" => {
            r#"<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3M11 8l.9 2.1L14 11l-2.1.9L11 14l-.9-2.1L8 11l2.1-.9z"/>"#
        }
        "mouse" => r#"<rect x="6" y="2" width="12" height="20" rx="6"/><path d="M12 6v4"/>"#,
        "paw" => {
            r#"<circle cx="11" cy="4" r="2"/><circle cx="18" cy="8" r="2"/><circle cx="20" cy="16" r="2"/><path d="M9 10a5 5 0 0 1 5 5v3.5a3.5 3.5 0 0 1-6.840 1.045Q6.520 17.480 4.460 16.840A3.5 3.5 0 0 1 5.500 10Z"/>"#
        }
        "speaker" => r#"<path d="M11 5L6 9H2v6h4l5 4z"/><path d="M15.500 8.500a5 5 0 0 1 0 7M19 5a10 10 0 0 1 0 14"/>"#,
        "speaker-off" => r#"<path d="M11 5L6 9H2v6h4l5 4z"/><path d="M22 9l-6 6M16 9l6 6"/>"#,
        "megaphone" => r#"<path d="M3 11l18-5v12L3 14z"/><path d="M11.600 16.800a3 3 0 1 1-5.800-1.600"/>"#,
        "cookie" => {
            r#"<path d="M12 2a10 10 0 1 0 10 10 4 4 0 0 1-5-5 4 4 0 0 1-5-5"/><path d="M8.500 8.500v.01M16 15.500v.01M12 12v.01M11 17v.01M7 14v.01"/>"#
        }
        "moon" => r#"<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9z"/>"#,
        "keyboard" => r#"<rect x="2" y="6" width="20" height="12" rx="2"/><path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10"/>"#,
        "headphones" => {
            r#"<path d="M3 14v-2a9 9 0 0 1 18 0v2"/><rect x="3" y="14" width="4" height="7" rx="1.500"/><rect x="17" y="14" width="4" height="7" rx="1.500"/>"#
        }
        "gamepad" => r#"<rect x="2" y="7" width="20" height="10" rx="5"/><path d="M7 10v4M5 12h4M15.500 12h.01M18 12h.01"/>"#,
        "waves" => {
            r#"<circle cx="12" cy="12" r="2"/><path d="M7.800 7.800a6 6 0 0 0 0 8.400M16.200 7.800a6 6 0 0 1 0 8.400M4.900 4.900a10 10 0 0 0 0 14.200M19.100 4.900a10 10 0 0 1 0 14.200"/>"#
        }
        "cpu" => {
            r#"<rect x="6" y="6" width="12" height="12" rx="2"/><rect x="10" y="10" width="4" height="4"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>"#
        }
        "memory" => {
            r#"<rect x="2" y="7" width="20" height="10" rx="2"/><path d="M6 17v3M10 17v3M14 17v3M18 17v3M7 11v2M12 11v2M17 11v2"/>"#
        }
        "drive" => r#"<rect x="3" y="13" width="18" height="7" rx="2"/><path d="M5.500 13L8 5h8l2.500 8M7 16.500h.01M11 16.500h6"/>"#,
        "thermometer" => r#"<path d="M14 14.800V5a2 2 0 0 0-4 0v9.800a4 4 0 1 0 4 0z"/><path d="M12 9v8"/>"#,
        "layers" => r#"<path d="M12 3l9 5-9 5-9-5zM3 12.500l9 5 9-5M3 17l9 5 9-5"/>"#,
        "battery" => r#"<rect x="2" y="8" width="17" height="9" rx="2"/><path d="M22 11v3M5.500 11v3M9 11v3M12.500 11v3"/>"#,
        "clock" => r#"<circle cx="12" cy="12" r="10"/><path d="M12 6v6l4 2"/>"#,
        // A cup on its saucer: empty, and full to the brim.
        "cup" => r#"<path d="M5 8h11v5a5 5 0 0 1-5 5h-1a5 5 0 0 1-5-5zM16 9.500h1.500a2.500 2.500 0 0 1 0 5H15.600M3.500 21h14"/>"#,
        "cup-full" => {
            r#"<path d="M5 8h11v5a5 5 0 0 1-5 5h-1a5 5 0 0 1-5-5z" fill="black"/><path d="M16 9.500h1.500a2.500 2.500 0 0 1 0 5H15.600M3.500 21h14M8 2.500v2.500M12.500 2.500v2.500"/>"#
        }
        "play" => r#"<path d="M6 3l14 9-14 9z"/>"#,
        "pull-request" => r#"<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M13 6h3a2 2 0 0 1 2 2v7M6 9v12"/>"#,
        "flame" => {
            r#"<path d="M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.4-.5-2-1-3-1.1-2.1-.2-4 2-6 .5 2.5 2 4.9 4 6.500 2 1.600 3 3.500 3 5.500a7 7 0 1 1-14 0c0-1.150.430-2.290 1-3a2.500 2.500 0 0 0 2.500 2.500z"/>"#
        }
        "pulse" => r#"<path d="M22 12h-4l-3 9L9 3l-3 9H2"/>"#,
        "cave" => r#"<path d="M3 20c0-9 4-15 9-15s9 6 9 15zM9 20c0-4 1.300-6 3-6s3 2 3 6"/>"#,
        "dock" => r#"<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M6 16h.01M10 16h.01M14 16h.01"/>"#,
        "sidebar" => r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M9 3v18"/>"#,
        "circle" => r#"<circle cx="12" cy="12" r="9"/>"#,
        "dot" => r#"<circle cx="12" cy="12" r="4" fill="black"/>"#,
        "sun" => {
            r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.900 4.900l1.400 1.400M17.700 17.700l1.400 1.400M2 12h2M20 12h2M6.300 17.700l-1.400 1.400M19.100 4.900l-1.400 1.400"/>"#
        }
        "pie" => r#"<path d="M21 12a9 9 0 1 1-9-9v9z"/><path d="M15.500 3.600A9 9 0 0 1 20.400 8.500L15.500 8.500z"/>"#,
        "crown" => r#"<path d="M3 18h18M4 15L3 7l5 4 4-6 4 6 5-4-1 8z"/>"#,
        "coin" => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M15 9.500c-.500-1-1.600-1.500-3-1.500-1.700 0-3 .800-3 2s1.300 1.700 3 2 3 .800 3 2-1.300 2-3 2c-1.400 0-2.500-.500-3-1.500M12 6v2M12 16v2"/>"#
        }
        "clipboard" => {
            r#"<rect x="8" y="2" width="8" height="4" rx="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/>"#
        }
        "send" => r#"<path d="M22 2L11 13M22 2l-7 20-4-9-9-4z"/>"#,
        "inbox" => {
            r#"<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.500 5.100L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.500-6.900A2 2 0 0 0 16.800 4H7.200a2 2 0 0 0-1.700 1.100z"/>"#
        }
        "compact" => r#"<path d="M4 20l6-6M10 19v-5H5M20 4l-6 6M14 5v5h5"/>"#,
        "ring-track" => r#"<circle cx="12" cy="12" r="9"/>"#,
        "info" => r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4M12 8h.01"/>"#,
        "fan" => {
            r#"<path d="M12 12c0-3 1.500-4.500 1-7-.400-2-3.600-2-4 0-.300 1.500.500 3 3 7zM12 12c2.600-1.500 4.650-.950 6.560-2.630 1.530-1.350-.070-4.120-2-3.470-1.450.490-2.350 1.930-4.560 6.100zM12 12c2.600 1.500 3.150 3.550 5.560 4.370 1.930.650 3.530-2.120 2-3.470-1.150-1.010-2.850-1.070-7.560-.900zM12 12c0 3-1.500 4.500-1 7 .400 2 3.600 2 4 0 .300-1.500-.500-3-3-7zM12 12c-2.600 1.500-4.650.950-6.560 2.630-1.530 1.350.070 4.120 2 3.470 1.450-.490 2.350-1.930 4.560-6.100zM12 12c-2.600-1.500-3.150-3.550-5.560-4.370-1.930-.650-3.530 2.120-2 3.470 1.150 1.010 2.850 1.070 7.560.900z"/>"#
        }
        "wind" => r#"<path d="M3 8h9.500a2.500 2.500 0 1 0-2.500-2.500M3 12h15a3 3 0 1 1-3 3M3 16h7.500a2.500 2.500 0 1 1-2.500 2.500"/>"#,
        "sliders" => {
            r#"<path d="M4 6h8M16 6h4M4 12h3M11 12h9M4 18h10M18 18h2"/><circle cx="14" cy="6" r="2"/><circle cx="9" cy="12" r="2"/><circle cx="16" cy="18" r="2"/>"#
        }
        "sunrise" => {
            r#"<path d="M12 3v5M9.500 5.500L12 3l2.500 2.500M5 12.500l1.400 1.400M19 12.500l-1.400 1.400M2 18h2M20 18h2M17 18a5 5 0 0 0-10 0M3 22h18"/>"#
        }
        "sunset" => {
            r#"<path d="M12 8V3M9.500 5.500L12 8l2.500-2.500M5 12.500l1.400 1.400M19 12.500l-1.400 1.400M2 18h2M20 18h2M17 18a5 5 0 0 0-10 0M3 22h18"/>"#
        }
        "cloud" => r#"<path d="M7 18a4.500 4.500 0 0 1-.500-9A6 6 0 0 1 18 10.500a3.800 3.800 0 0 1-.500 7.500z"/>"#,
        "cloud-sun" => {
            r#"<path d="M12 2v2M4.900 4.900l1.400 1.400M2 12h2M19.100 4.900l-1.400 1.400M8 9a4 4 0 0 1 7.500-1.500"/><path d="M9 20a3.500 3.500 0 0 1-.300-7A4.800 4.800 0 0 1 18 14a3 3 0 0 1-.500 6z"/>"#
        }
        "cloud-rain" => {
            r#"<path d="M7 15a4.500 4.500 0 0 1-.500-9A6 6 0 0 1 18 7.500a3.800 3.800 0 0 1-.500 7.500z"/><path d="M8 18.500l-1 2.500M12 18.500l-1 2.500M16 18.500l-1 2.500"/>"#
        }
        "cloud-snow" => {
            r#"<path d="M7 15a4.500 4.500 0 0 1-.500-9A6 6 0 0 1 18 7.500a3.800 3.800 0 0 1-.500 7.500z"/><path d="M8 18.500v.01M12 18.500v.01M16 18.500v.01M10 21.500v.01M14 21.500v.01"/>"#
        }
        "cloud-bolt" => {
            r#"<path d="M7 15a4.500 4.500 0 0 1-.500-9A6 6 0 0 1 18 7.500a3.800 3.800 0 0 1-.500 7.500"/><path d="M13 13l-3 4.500h4L11 22"/>"#
        }
        "cloud-fog" => {
            r#"<path d="M7 14a4.500 4.500 0 0 1-.500-9A6 6 0 0 1 18 6.500a3.800 3.800 0 0 1-.500 7.500z"/><path d="M5 18h14M7 21.500h10"/>"#
        }
        "snowflake" => {
            r#"<path d="M12 2v20M3.300 7l17.400 10M20.700 7L3.300 17M9.500 3.500L12 6l2.500-2.500M9.500 20.500L12 18l2.500 2.500"/>"#
        }
        "location" => r#"<path d="M21 3L3 10.500l7.500 3L13.500 21z"/>"#,
        "pencil" => r#"<path d="M17 3a2.800 2.800 0 1 1 4 4L7.500 20.500 2 22l1.500-5.500zM15 5l4 4"/>"#,
        "check-circle" => r#"<circle cx="12" cy="12" r="9"/><path d="M8.500 12.200l2.400 2.400 4.600-5"/>"#,
        "x-circle" => r#"<circle cx="12" cy="12" r="9"/><path d="M15 9l-6 6M9 9l6 6"/>"#,
        "minus-circle" => r#"<circle cx="12" cy="12" r="9"/><path d="M8 12h8"/>"#,
        "plus-circle" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/>"#,
        "unlock" => r#"<rect x="3" y="11" width="18" height="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 9.900-1"/>"#,
        "pin-fill" => {
            r#"<path fill="black" d="M9 10.800a2 2 0 0 1-1.100 1.800l-1.800.900A2 2 0 0 0 5 15.200V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.800a2 2 0 0 0-1.100-1.800l-1.800-.900A2 2 0 0 1 15 10.800V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/><path d="M12 17v5"/>"#
        }
        "pin-off" => {
            r#"<path d="M2 2l20 20M12 17v5M9 9v1.800a2 2 0 0 1-1.100 1.800l-1.800.900A2 2 0 0 0 5 15.200V16a1 1 0 0 0 1 1h11M15 9.300V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.900"/>"#
        }
        "star-fill" => {
            r#"<path fill="black" d="M12 3l2.800 5.700 6.200.900-4.500 4.400 1.100 6.200L12 17.300l-5.600 2.900 1.100-6.200L3 9.600l6.200-.900z"/>"#
        }
        "gauge" => r#"<path d="M4.200 18a9.500 9.500 0 1 1 15.600 0M12 14l4-5"/><circle cx="12" cy="14" r="1.200"/>"#,
        "ticket" => {
            r#"<path d="M3 9V7a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v2a3 3 0 0 0 0 6v2a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-2a3 3 0 0 0 0-6zM14 5v3M14 11v2M14 16v3"/>"#
        }
        "diff" => r#"<path d="M12 3v12M6 9h12M6 21h12"/>"#,
        "hand" => {
            r#"<path d="M18 11V6a2 2 0 0 0-4 0M14 10V4a2 2 0 0 0-4 0v2M10 10.500V6a2 2 0 0 0-4 0v8M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.800 0-4.500-.900-6-2.300l-3.600-3.600a2 2 0 0 1 2.800-2.800L7 15"/>"#
        }
        "brain" => {
            r#"<path d="M12 5a3 3 0 0 0-6-.200A4 4 0 0 0 3.500 10a4 4 0 0 0 .500 6.500A4 4 0 0 0 12 18zM12 5a3 3 0 0 1 6-.200A4 4 0 0 1 20.500 10a4 4 0 0 1-.500 6.500A4 4 0 0 1 12 18zM9 13a4 4 0 0 0 3-4M15 13a4 4 0 0 1-3-4"/>"#
        }
        "stop" => r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="black"/>"#,
        "bolt" => r#"<path d="M13 2L4 14h7l-1 8 9-12h-7z"/>"#,
        "bookmark" => r#"<path d="M19 21l-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/>"#,
        "swap" => r#"<path d="M8 3L4 7l4 4M4 7h16M16 21l4-4-4-4M20 17H4"/>"#,
        "open-out" => r#"<path d="M7 17L17 7M8 7h9v9"/>"#,
        _ => return None,
    })
}

/// The glyphs there are, for a test and a render of all of them.
pub const NAMES: [&str; 134] = [
    "open-out",
    "pencil",
    "check-circle",
    "x-circle",
    "minus-circle",
    "plus-circle",
    "unlock",
    "pin-fill",
    "pin-off",
    "star-fill",
    "diff",
    "hand",
    "brain",
    "stop",
    "bolt",
    "bookmark",
    "swap",
    "info",
    "fan",
    "wind",
    "sliders",
    "sunrise",
    "sunset",
    "cloud",
    "cloud-sun",
    "cloud-rain",
    "cloud-snow",
    "cloud-bolt",
    "cloud-fog",
    "snowflake",
    "location",
    "sparkles",
    "hash",
    "bold",
    "italic",
    "strikethrough",
    "list-number",
    "list-bullet",
    "quote",
    "code-block",
    "textformat",
    "cup",
    "cup-full",
    "plus",
    "bubble",
    "globe",
    "graph",
    "split-right",
    "split-down",
    "minus",
    "person",
    "photo",
    "file-text",
    "x",
    "check",
    "chevron-down",
    "chevron-right",
    "chevron-up",
    "chevron-updown",
    "search",
    "zoom-in",
    "zoom-out",
    "branch",
    "folder",
    "folder-plus",
    "file",
    "terminal",
    "code",
    "command",
    "brush",
    "gear",
    "pin",
    "grid",
    "more",
    "refresh",
    "warning",
    "bell",
    "box",
    "home",
    "power",
    "window",
    "expand",
    "trash",
    "merge",
    "link",
    "tab",
    "lock",
    "arrow-up",
    "arrow-down",
    "undo",
    "collapse",
    "fold-rows",
    "list-indent",
    "file-plus",
    "copy",
    "sparkle-search",
    "mouse",
    "keyboard",
    "paw",
    "speaker",
    "speaker-off",
    "megaphone",
    "cookie",
    "moon",
    "headphones",
    "gamepad",
    "waves",
    "cpu",
    "memory",
    "drive",
    "thermometer",
    "layers",
    "battery",
    "clock",
    "play",
    "pull-request",
    "flame",
    "pulse",
    "cave",
    "dock",
    "sidebar",
    "circle",
    "dot",
    "sun",
    "pie",
    "crown",
    "coin",
    "clipboard",
    "send",
    "inbox",
    "compact",
    "ring-track",
    "gauge",
    "ticket",
];

/// How many steps a ring's arc is drawn in: its share of the circle, in twentieths.
pub const RING_STEPS: i64 = 20;

/// The arc of a ring `step` twentieths full, from twelve o'clock clockwise.
fn ring(step: i64) -> String {
    let step = step.clamp(1, RING_STEPS);
    if step == RING_STEPS {
        return r#"<circle cx="12" cy="12" r="9"/>"#.to_string();
    }
    let angle = std::f64::consts::TAU * step as f64 / RING_STEPS as f64;
    let (x, y) = (12.0 + 9.0 * angle.sin(), 12.0 - 9.0 * angle.cos());
    format!(r#"<path d="M12 3A9 9 0 {} 1 {x:.3} {y:.3}"/>"#, if step * 2 > RING_STEPS { 1 } else { 0 })
}

pub fn document(name: &str) -> Option<String> {
    // A ring is drawn thicker than a glyph, and to its share.
    if let Some(step) = name.strip_prefix("ring-").and_then(|step| step.parse::<i64>().ok()) {
        return Some(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="3.6" stroke-linecap="round">{}</svg>"#,
            ring(step)
        ));
    }
    if name == "ring-track" {
        return Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="3.6"><circle cx="12" cy="12" r="9"/></svg>"#
                .to_string(),
        );
    }
    let drawing = drawing(name)?;
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{drawing}</svg>"#
    ))
}

/// What the app's `svg()` elements are loaded from: `icons/<name>.svg`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|rest| rest.strip_suffix(".svg"));
        Ok(name.and_then(document).map(|text| Cow::Owned(text.into_bytes())))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(NAMES.iter().map(|name| SharedString::from(format!("icons/{name}.svg"))).collect())
    }
}

/// A glyph, to be sized and coloured where it is used.
pub fn icon(name: &str) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).flex_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_glyph_has_a_drawing_and_an_unknown_one_has_none() {
        for name in NAMES {
            let text = document(name).unwrap_or_else(|| panic!("{name} has no drawing"));
            assert!(text.starts_with("<svg") && text.ends_with("</svg>"));
            assert!(Assets.load(&format!("icons/{name}.svg")).unwrap().is_some());
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert!(Assets.load("elsewhere/plus.svg").unwrap().is_none());
    }
}
