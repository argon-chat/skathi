//! The badge as the Dock tile's label; a flag is a dot, as Chromium shows it. The progress bar is
//! drawn over the app's icon as the tile's content view, under the label.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSBezierPath, NSColor, NSImage, NSImageView};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use super::{label, Progress};

/// The Dock tile is the app's, so no window is needed.
pub fn set(_owner: Option<isize>, contents: i64) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let text = label(contents).map(|t| NSString::from_str(if t.is_empty() { "•" } else { &t }));
    NSApplication::sharedApplication(mtm)
        .dockTile()
        .setBadgeLabel(text.as_deref());
    true
}

pub fn set_progress(_owner: Option<isize>, _app_id: Option<&str>, progress: Progress) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let tile = app.dockTile();
    let Some(fraction) = progress.fraction() else {
        tile.setContentView(None);
        tile.display();
        return true;
    };
    let size = tile.size();
    let Some(image) = draw(&app, size, fraction, color(progress)) else {
        return false;
    };
    let view = NSImageView::imageViewWithImage(&image, mtm);
    tile.setContentView(Some(&view));
    tile.display();
    true
}

fn color(progress: Progress) -> Retained<NSColor> {
    match progress {
        Progress::Paused(_) => NSColor::systemYellowColor(),
        Progress::Error(_) => NSColor::systemRedColor(),
        Progress::Indeterminate => NSColor::systemGrayColor(),
        _ => NSColor::controlAccentColor(),
    }
}

fn draw(
    app: &NSApplication,
    size: NSSize,
    fraction: f64,
    fill: Retained<NSColor>,
) -> Option<Retained<NSImage>> {
    let icon = app.applicationIconImage()?;
    let paint = RcBlock::new(move |bounds: NSRect| {
        let (w, h) = (bounds.size.width, bounds.size.height);
        let track = NSRect::new(
            NSPoint::new(w * 0.1, h * 0.08),
            NSSize::new(w * 0.8, h * 0.1),
        );
        let radius = track.size.height / 2.0;
        icon.drawInRect(bounds);
        NSColor::colorWithWhite_alpha(0.0, 0.55).set();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track, radius, radius).fill();
        let inner = NSRect::new(
            NSPoint::new(track.origin.x + 2.0, track.origin.y + 2.0),
            NSSize::new(
                ((track.size.width - 4.0) * fraction).max(0.0),
                track.size.height - 4.0,
            ),
        );
        if inner.size.width > 0.0 {
            let r = inner.size.height / 2.0;
            fill.set();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inner, r, r).fill();
        }
        Bool::YES
    });
    Some(NSImage::imageWithSize_flipped_drawingHandler(
        size, false, &paint,
    ))
}
